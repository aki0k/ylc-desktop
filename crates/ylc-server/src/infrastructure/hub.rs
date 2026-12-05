use std::{collections::{HashMap, VecDeque}, sync::{Arc, Mutex, atomic::{AtomicU64, AtomicUsize, Ordering}}, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};

use serde_json::json;
use tokio::sync::broadcast;
use ylc_core::{CaptureIssue, ChatEvent, EventSink, MembershipKind, MessageId, MessagePart, ModerationAction, ModerationVerdict, PaidTier, SessionState, TextSpan};

use crate::{application::{ChatStore, SessionScopedSink, StreamSubscription}, domain::{ApiError, DensityBucket, HighlightKind, HighlightMarker, HistoryBounds, HistoryCursor, HistoryPage, HistoryQuery, HubMetrics, ResyncPayload, RetentionLimits, RevealResponse, SequencedEvent, SessionId, SessionSnapshot, StreamTopic, SubscribeOptions, TtsCue}};

/// Monotonic and wall-clock time provider for capture timestamps and age-based eviction.
pub trait HubClock: Send + Sync + 'static {
	/// Returns the current monotonic instant used for replay expiry.
	fn now_instant(&self) -> Instant;

	/// Returns the current Unix timestamp in milliseconds attached to captured envelopes.
	fn now_epoch_ms(&self) -> i64;
}

/// Default production clock backed by [`Instant::now`] and [`SystemTime::now`].
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl HubClock for SystemClock {
	fn now_instant(&self) -> Instant { Instant::now() }

	fn now_epoch_ms(&self) -> i64 {
		let millis = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0_u128, |d| d.as_millis());
		i64::try_from(millis).unwrap_or(i64::MAX)
	}
}

struct ManualClockState {
	instant:  Instant,
	epoch_ms: i64,
}

/// Deterministic, manually advanceable [`HubClock`] for fast age-eviction and timeline tests.
pub struct ManualClock {
	state: Mutex<ManualClockState>,
}

impl ManualClock {
	/// Creates a manual clock anchored at `start_epoch_ms`.
	#[must_use]
	pub fn new(start_epoch_ms: i64) -> Self {
		Self {
			state: Mutex::new(ManualClockState { instant: Instant::now(), epoch_ms: start_epoch_ms }),
		}
	}

	/// Advances both the monotonic instant and Unix epoch timestamp by `delta`.
	pub fn advance(&self, delta: Duration) {
		let mut guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		guard.instant += delta;
		let delta_ms = i64::try_from(delta.as_millis()).unwrap_or(i64::MAX);
		guard.epoch_ms = guard.epoch_ms.saturating_add(delta_ms);
	}
}

impl HubClock for ManualClock {
	fn now_instant(&self) -> Instant {
		self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).instant
	}

	fn now_epoch_ms(&self) -> i64 {
		self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).epoch_ms
	}
}

#[derive(Clone)]
struct HighlightMeta {
	kind:   HighlightKind,
	amount: Option<String>,
	tier:   Option<PaidTier>,
	author: String,
}

struct RetainedEntry {
	envelope:    SequencedEvent,
	captured_at: Instant,
	message_id:  Option<MessageId>,
	event:       ChatEvent,
	hidden_text: Option<String>,
	highlight:   Option<HighlightMeta>,
}

struct HubState {
	session:             SessionId,
	session_state:       SessionState,
	stopping:            bool,
	frozen_at:           Option<Instant>,
	next_seq:            u64,
	high_water_seq:      u64,
	evicted_through_seq: u64,
	ring:                VecDeque<RetainedEntry>,
	index:               HashMap<MessageId, u64>,
	retained_bytes:      usize,
	captured:            u64,
	evicted_age:         u64,
	evicted_count:       u64,
	evicted_bytes:       u64,
	rejected_events:     u64,
	upstream_errors:     u64,
	capture_gaps:        u64,
}

impl HubState {
	fn new(session: SessionId) -> Self {
		Self {
			session,
			session_state: SessionState::Idle,
			stopping: false,
			frozen_at: None,
			next_seq: 1,
			high_water_seq: 0,
			evicted_through_seq: 0,
			ring: VecDeque::new(),
			index: HashMap::new(),
			retained_bytes: 0,
			captured: 0,
			evicted_age: 0,
			evicted_count: 0,
			evicted_bytes: 0,
			rejected_events: 0,
			upstream_errors: 0,
			capture_gaps: 0,
		}
	}

	fn effective_now(&self, clock: &dyn HubClock) -> Instant {
		self.frozen_at.unwrap_or_else(|| clock.now_instant())
	}

	fn pop_front_evicted(&mut self) -> bool {
		let Some(entry) = self.ring.pop_front() else {
			return false;
		};
		self.retained_bytes = self.retained_bytes.saturating_sub(entry.envelope.payload_bytes());
		self.evicted_through_seq = self.evicted_through_seq.max(entry.envelope.seq);
		if let Some(id) = &entry.message_id
			&& self.index.get(id).copied() == Some(entry.envelope.seq)
		{
			self.index.remove(id);
		}
		true
	}

	fn trim_expired(&mut self, now: Instant, limits: &RetentionLimits) {
		while let Some(front) = self.ring.front() {
			if now.saturating_duration_since(front.captured_at) >= limits.max_age {
				self.pop_front_evicted();
				self.evicted_age = self.evicted_age.saturating_add(1);
			} else {
				break;
			}
		}
	}

	fn enforce_count_and_bytes(&mut self, limits: &RetentionLimits) {
		while self.ring.len() > limits.max_entries {
			if self.pop_front_evicted() {
				self.evicted_count = self.evicted_count.saturating_add(1);
			} else {
				break;
			}
		}
		while self.retained_bytes > limits.max_bytes {
			if self.pop_front_evicted() {
				self.evicted_bytes = self.evicted_bytes.saturating_add(1);
			} else {
				break;
			}
		}
	}

	fn remove_by_message_id(&mut self, id: &MessageId) -> bool {
		let Some(seq) = self.index.remove(id) else {
			return false;
		};
		if let Ok(pos) = self.ring.binary_search_by_key(&seq, |entry| entry.envelope.seq)
			&& let Some(removed) = self.ring.remove(pos)
		{
			self.retained_bytes = self.retained_bytes.saturating_sub(removed.envelope.payload_bytes());
			return true;
		}
		false
	}

	fn clear_replay(&mut self) {
		self.ring.clear();
		self.index.clear();
		self.retained_bytes = 0;
		self.frozen_at = None;
		self.next_seq = 1;
		self.high_water_seq = 0;
		self.evicted_through_seq = 0;
	}

	fn current_bounds_params(&self) -> serde_json::Value {
		let oldest = self.ring.front().map(|e| &e.envelope);
		let newest = self.ring.back().map(|e| &e.envelope);
		json!({
			"session": self.session,
			"oldest_t": oldest.map(|e| e.t),
			"newest_t": newest.map(|e| e.t),
			"oldest_seq": oldest.map(|e| e.seq),
			"newest_seq": newest.map(|e| e.seq),
			"high_water_seq": self.high_water_seq,
		})
	}

	fn resync_payload(&self) -> ResyncPayload {
		let oldest = self.ring.front().map(|e| &e.envelope);
		let newest = self.ring.back().map(|e| &e.envelope);
		ResyncPayload {
			session:        self.session.clone(),
			oldest_t:       oldest.map(|e| e.t),
			newest_t:       newest.map(|e| e.t),
			oldest_seq:     oldest.map(|e| e.seq),
			newest_seq:     newest.map(|e| e.seq),
			high_water_seq: self.high_water_seq,
		}
	}
}

/// In-memory session-scoped replay ring and live fan-out hub implementing [`EventSink`] and [`ChatStore`].
pub struct ChatHub {
	limits:          RetentionLimits,
	clock:           Arc<dyn HubClock>,
	state:           Mutex<HubState>,
	chat_tx:         broadcast::Sender<SequencedEvent>,
	status_tx:       broadcast::Sender<SessionSnapshot>,
	tts_tx:          broadcast::Sender<TtsCue>,
	subscriber_lags: AtomicU64,
	active_sse:      AtomicUsize,
	active_history:  AtomicUsize,
}

impl ChatHub {
	/// Fixed broadcast channel capacity for live sequenced chat events (`256`).
	pub const BROADCAST_CAPACITY: usize = 2_048;
	/// Fixed broadcast channel capacity for ephemeral status and TTS notifications (`64`).
	pub const EPHEMERAL_CAPACITY: usize = 64;

	/// Creates a hub backed by [`SystemClock`] with the given retention limits.
	#[must_use]
	pub fn new(limits: RetentionLimits) -> Self { Self::with_clock(limits, Arc::new(SystemClock)) }

	/// Creates a hub with an explicit [`HubClock`] implementation (useful for deterministic tests).
	#[must_use]
	pub fn with_clock(limits: RetentionLimits, clock: Arc<dyn HubClock>) -> Self {
		let (chat_tx, _) = broadcast::channel(Self::BROADCAST_CAPACITY);
		let (status_tx, _) = broadcast::channel(Self::EPHEMERAL_CAPACITY);
		let (tts_tx, _) = broadcast::channel(Self::EPHEMERAL_CAPACITY);
		Self {
			limits,
			clock,
			state: Mutex::new(HubState::new(SessionId::generate())),
			chat_tx,
			status_tx,
			tts_tx,
			subscriber_lags: AtomicU64::new(0),
			active_sse: AtomicUsize::new(0),
			active_history: AtomicUsize::new(0),
		}
	}

	/// Returns the configured retention limits.
	#[must_use]
	pub const fn limits(&self) -> RetentionLimits { self.limits }

	/// Returns the current session identifier.
	#[must_use]
	pub fn session_id(&self) -> SessionId { self.lock_state().session.clone() }

	/// Returns a session-scoped [`EventSink`] handle bound to the hub's current session.
	#[must_use]
	pub fn scoped_sink(self: &Arc<Self>) -> SessionScopedSink<Self> {
		SessionScopedSink::new(Arc::clone(self), self.session_id())
	}

	/// Publishes an ephemeral TTS playback cue for the current active session, bypassing replay.
	pub fn publish_tts(&self, cue: TtsCue) {
		let session = self.session_id();
		self.publish_tts_for_session(&session, cue);
	}

	fn lock_state(&self) -> std::sync::MutexGuard<'_, HubState> {
		self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	fn build_metrics(&self, state: &HubState) -> HubMetrics {
		HubMetrics {
			captured:         state.captured,
			evicted_age:      state.evicted_age,
			evicted_count:    state.evicted_count,
			evicted_bytes:    state.evicted_bytes,
			rejected_events:  state.rejected_events,
			upstream_errors:  state.upstream_errors,
			capture_gaps:     state.capture_gaps,
			subscriber_lags:  self.subscriber_lags.load(Ordering::Relaxed),
			retained_entries: state.ring.len(),
			retained_bytes:   state.retained_bytes,
			active_sse:       self.active_sse.load(Ordering::Relaxed),
			active_history:   self.active_history.load(Ordering::Relaxed),
		}
	}

	fn build_snapshot(&self, state: &HubState) -> SessionSnapshot {
		SessionSnapshot::new(
			state.session.clone(),
			state.session_state.clone(),
			state.stopping,
			self.build_metrics(state),
		)
	}

	fn publish_inner(&self, required_session: Option<&SessionId>, event: ChatEvent) {
		let mut state = self.lock_state();
		if let Some(expected) = required_session
			&& &state.session != expected
		{
			return;
		}
		if state.stopping {
			return;
		}

		let now = state.effective_now(self.clock.as_ref());
		state.trim_expired(now, &self.limits);

		// Send synchronously under the state lock so `chat_tx` and `status_tx` strictly preserve
		// sequence and session-transition order under concurrent publishers.
		match event {
			ChatEvent::Status(new_state) => {
				let terminal = matches!(new_state, SessionState::Ended | SessionState::Failed { .. });
				if terminal && state.frozen_at.is_none() {
					let freeze_instant = self.clock.now_instant();
					state.trim_expired(freeze_instant, &self.limits);
					state.frozen_at = Some(freeze_instant);
				}
				state.session_state = new_state;
				let snapshot = self.build_snapshot(&state);
				let _ = self.status_tx.send(snapshot);
			}
			ChatEvent::Removed { id } => {
				if let Some(envelope) = self.publish_removed(&mut state, &id) {
					let _ = self.chat_tx.send(envelope);
				}
			}
			ChatEvent::Moderated { id, verdict } => {
				if let Some(envelope) = self.publish_moderated(&mut state, &id, &verdict) {
					let _ = self.chat_tx.send(envelope);
				}
			}
			content_event => {
				if let Some(envelope) = self.publish_content(&mut state, now, content_event) {
					let _ = self.chat_tx.send(envelope);
				}
			}
		}
	}

	fn publish_removed(&self, state: &mut HubState, id: &MessageId) -> Option<SequencedEvent> {
		let seq = state.next_seq;
		let t = self.clock.now_epoch_ms();
		let removed_event = ChatEvent::Removed { id: id.clone() };
		let Ok(envelope) = SequencedEvent::encode(state.session.clone(), seq, t, &removed_event) else {
			state.rejected_events = state.rejected_events.saturating_add(1);
			return None;
		};
		if envelope.payload_bytes() > self.limits.max_event_bytes {
			state.rejected_events = state.rejected_events.saturating_add(1);
			return None;
		}
		state.next_seq = seq.saturating_add(1);
		state.high_water_seq = seq;
		state.remove_by_message_id(id);
		Some(envelope)
	}

	fn publish_moderated(
		&self,
		state: &mut HubState,
		id: &MessageId,
		verdict: &ModerationVerdict,
	) -> Option<SequencedEvent> {
		let seq = state.next_seq;
		let t = self.clock.now_epoch_ms();
		let moderated_event = ChatEvent::Moderated { id: id.clone(), verdict: verdict.clone() };
		let Ok(envelope) = SequencedEvent::encode(state.session.clone(), seq, t, &moderated_event)
		else {
			state.rejected_events = state.rejected_events.saturating_add(1);
			return None;
		};
		if envelope.payload_bytes() > self.limits.max_event_bytes {
			state.rejected_events = state.rejected_events.saturating_add(1);
			return None;
		}
		state.next_seq = seq.saturating_add(1);
		state.high_water_seq = seq;
		self.apply_moderation_to_projection(state, id, verdict);
		Some(envelope)
	}

	fn publish_content(
		&self,
		state: &mut HubState,
		now: Instant,
		mut content_event: ChatEvent,
	) -> Option<SequencedEvent> {
		let mut hidden_text = None;
		if let Some(verdict) = content_event.moderation().cloned() {
			hidden_text = Self::apply_verdict_to_event(&mut content_event, &verdict);
		}

		let seq = state.next_seq;
		let t = self.clock.now_epoch_ms();
		let Ok(envelope) = SequencedEvent::encode(state.session.clone(), seq, t, &content_event) else {
			state.rejected_events = state.rejected_events.saturating_add(1);
			return None;
		};
		let payload_len = envelope.payload_bytes();
		if payload_len > self.limits.max_event_bytes || payload_len > self.limits.max_bytes {
			state.rejected_events = state.rejected_events.saturating_add(1);
			return None;
		}

		let message_id = content_event.message_id().cloned();
		if let Some(id) = &message_id {
			state.remove_by_message_id(id);
		}

		let highlight = Self::extract_highlight(&content_event);
		state.next_seq = seq.saturating_add(1);
		state.high_water_seq = seq;
		state.captured = state.captured.saturating_add(1);
		state.retained_bytes = state.retained_bytes.saturating_add(payload_len);

		if let Some(id) = message_id.clone() {
			state.index.insert(id, seq);
		}
		state.ring.push_back(RetainedEntry {
			envelope: envelope.clone(),
			captured_at: now,
			message_id,
			event: content_event,
			hidden_text,
			highlight,
		});
		state.enforce_count_and_bytes(&self.limits);
		Some(envelope)
	}

	fn apply_moderation_to_projection(
		&self,
		state: &mut HubState,
		id: &MessageId,
		verdict: &ModerationVerdict,
	) {
		let Some(&entry_seq) = state.index.get(id) else {
			return;
		};
		let Ok(pos) = state.ring.binary_search_by_key(&entry_seq, |entry| entry.envelope.seq) else {
			return;
		};

		let old_bytes = state.ring[pos].envelope.payload_bytes();
		let orig_session = state.ring[pos].envelope.session.clone();
		let orig_t = state.ring[pos].envelope.t;

		let mut updated_event = state.ring[pos].event.clone();
		let newly_hidden = Self::apply_verdict_to_event(&mut updated_event, verdict);

		let Ok(reencoded) = SequencedEvent::encode(orig_session, entry_seq, orig_t, &updated_event)
		else {
			return;
		};
		let new_bytes = reencoded.payload_bytes();
		if new_bytes > self.limits.max_event_bytes || new_bytes > self.limits.max_bytes {
			return;
		}

		let entry = &mut state.ring[pos];
		if entry.hidden_text.is_none() {
			entry.hidden_text = newly_hidden;
		}
		entry.event = updated_event;
		entry.envelope = reencoded;

		state.retained_bytes = state.retained_bytes.saturating_sub(old_bytes).saturating_add(new_bytes);
		state.enforce_count_and_bytes(&self.limits);
	}

	fn apply_verdict_to_event(event: &mut ChatEvent, verdict: &ModerationVerdict) -> Option<String> {
		let is_paid = event.is_paid();
		match verdict.action {
			ModerationAction::Hide if !is_paid => {
				let original = event.plain_text();
				Self::redact_parts(event);
				event.set_moderation(verdict.clone());
				original
			}
			ModerationAction::Mask | ModerationAction::Hide => {
				let mut effective = verdict.clone();
				if is_paid && effective.action == ModerationAction::Hide {
					effective.action = ModerationAction::Mask;
				}
				Self::mask_event_parts(event, &effective.spans);
				event.set_moderation(effective);
				None
			}
			ModerationAction::Allow | ModerationAction::Flag => {
				event.set_moderation(verdict.clone());
				None
			}
		}
	}

	fn redact_parts(event: &mut ChatEvent) {
		match event {
			ChatEvent::Message(msg) => msg.parts.clear(),
			ChatEvent::Membership(membership) => {
				if let MembershipKind::Milestone { parts, .. } = &mut membership.membership {
					parts.clear();
				}
			}
			_ => {}
		}
	}

	fn mask_event_parts(event: &mut ChatEvent, spans: &[TextSpan]) {
		match event {
			ChatEvent::Message(msg) => Self::mask_parts(&mut msg.parts, spans),
			ChatEvent::SuperChat(paid) => Self::mask_parts(&mut paid.inner.parts, spans),
			ChatEvent::Membership(membership) => {
				if let MembershipKind::Milestone { parts, .. } = &mut membership.membership {
					Self::mask_parts(parts, spans);
				}
			}
			_ => {}
		}
	}

	fn mask_parts(parts: &mut [MessagePart], spans: &[TextSpan]) {
		if spans.is_empty() {
			for part in parts.iter_mut() {
				if let MessagePart::Text { text } = part
					&& !text.trim().is_empty()
				{
					"***".clone_into(text);
				}
			}
			return;
		}

		let mut offset = 0_usize;
		let mut masked_any = false;
		for part in parts.iter_mut() {
			match part {
				MessagePart::Text { text } => {
					let part_len = text.len();
					let part_start = offset;
					let part_end = part_start.saturating_add(part_len);
					offset = part_end;

					let overlaps = spans
						.iter()
						.any(|span| span.start < span.end && span.start < part_end && span.end > part_start);
					if !overlaps {
						continue;
					}

					let mut rebuilt = String::with_capacity(part_len);
					for (local_idx, ch) in text.char_indices() {
						let global_start = part_start.saturating_add(local_idx);
						let global_end = global_start.saturating_add(ch.len_utf8());
						let hit = spans.iter().any(|span| {
							span.start < span.end && span.start < global_end && span.end > global_start
						});
						if hit {
							rebuilt.push('*');
							masked_any = true;
						} else {
							rebuilt.push(ch);
						}
					}
					*text = rebuilt;
				}
				MessagePart::Emoji { emoji } => {
					offset = offset.saturating_add(emoji.len());
				}
				MessagePart::CustomEmoji { .. } => {}
			}
		}

		if !masked_any {
			for part in parts.iter_mut() {
				if let MessagePart::Text { text } = part
					&& !text.trim().is_empty()
				{
					"***".clone_into(text);
				}
			}
		}
	}

	fn extract_highlight(event: &ChatEvent) -> Option<HighlightMeta> {
		match event {
			ChatEvent::SuperChat(paid) => Some(HighlightMeta {
				kind:   HighlightKind::SuperChat,
				amount: Some(paid.amount.clone()),
				tier:   paid.tier,
				author: paid.inner.author.name.clone(),
			}),
			ChatEvent::SuperSticker(paid) => Some(HighlightMeta {
				kind:   HighlightKind::SuperSticker,
				amount: Some(paid.amount.clone()),
				tier:   paid.tier,
				author: paid.inner.author.name.clone(),
			}),
			ChatEvent::Membership(membership) => Some(HighlightMeta {
				kind:   HighlightKind::Membership,
				amount: None,
				tier:   None,
				author: membership.author.name.clone(),
			}),
			_ => None,
		}
	}

	fn build_density_buckets(&self, state: &HubState) -> Vec<DensityBucket> {
		let (Some(front), Some(back)) = (state.ring.front(), state.ring.back()) else {
			return Vec::new();
		};
		let bucket_ms = self.limits.density_bucket_ms;
		let oldest_bucket = front.envelope.t.div_euclid(bucket_ms).saturating_mul(bucket_ms);
		let newest_bucket = back.envelope.t.div_euclid(bucket_ms).saturating_mul(bucket_ms);

		let max_buckets_i64 = i64::try_from(self.limits.density_buckets).unwrap_or(120);
		let min_window_start =
			newest_bucket.saturating_sub(bucket_ms.saturating_mul(max_buckets_i64.saturating_sub(1)));
		let start_t = oldest_bucket.max(min_window_start);
		let bucket_count_i64 =
			newest_bucket.saturating_sub(start_t).div_euclid(bucket_ms).saturating_add(1);
		let bucket_count = usize::try_from(bucket_count_i64)
			.unwrap_or(self.limits.density_buckets)
			.min(self.limits.density_buckets);

		let mut buckets = Vec::with_capacity(bucket_count);
		for i in 0..bucket_count {
			let idx_i64 = i64::try_from(i).unwrap_or(0);
			let b_start = start_t.saturating_add(idx_i64.saturating_mul(bucket_ms));
			buckets.push(DensityBucket {
				start_t: b_start,
				end_t:   b_start.saturating_add(bucket_ms),
				count:   0,
			});
		}

		for entry in &state.ring {
			if entry.envelope.t < start_t {
				continue;
			}
			let idx_i64 = entry.envelope.t.saturating_sub(start_t).div_euclid(bucket_ms);
			if let Ok(idx) = usize::try_from(idx_i64)
				&& let Some(bucket) = buckets.get_mut(idx)
			{
				bucket.count = bucket.count.saturating_add(1);
			}
		}

		buckets
	}

	fn build_highlight_markers(&self, state: &HubState) -> Vec<HighlightMarker> {
		let mut markers = Vec::with_capacity(self.limits.highlight_markers.min(state.ring.len()));
		for entry in state.ring.iter().rev() {
			if markers.len() >= self.limits.highlight_markers {
				break;
			}
			if let (Some(highlight), Some(id)) = (&entry.highlight, &entry.message_id) {
				markers.push(HighlightMarker {
					seq:    entry.envelope.seq,
					t:      entry.envelope.t,
					id:     id.clone(),
					kind:   highlight.kind,
					amount: highlight.amount.clone(),
					tier:   highlight.tier,
					author: highlight.author.clone(),
				});
			}
		}
		markers.reverse();
		markers
	}
}

impl EventSink for ChatHub {
	fn publish(&self, event: ChatEvent) { self.publish_inner(None, event); }

	fn capture_issue(&self, issue: CaptureIssue) {
		let mut state = self.lock_state();
		match issue {
			CaptureIssue::UpstreamError { possible_gap } => {
				state.upstream_errors = state.upstream_errors.saturating_add(1);
				if possible_gap {
					state.capture_gaps = state.capture_gaps.saturating_add(1);
				}
			}
			CaptureIssue::RejectedEvent => {
				state.rejected_events = state.rejected_events.saturating_add(1);
			}
		}
	}
}

impl ChatStore for ChatHub {
	fn snapshot(&self) -> SessionSnapshot {
		let mut state = self.lock_state();
		let now = state.effective_now(self.clock.as_ref());
		state.trim_expired(now, &self.limits);
		self.build_snapshot(&state)
	}

	fn start_session(&self, session: SessionId) {
		let mut state = self.lock_state();
		state.clear_replay();
		state.session = session;
		state.stopping = false;
		state.session_state = SessionState::Connecting;
		let snapshot = self.build_snapshot(&state);
		let _ = self.status_tx.send(snapshot);
	}

	fn begin_stop(&self, session: &SessionId) {
		let mut state = self.lock_state();
		if &state.session != session {
			return;
		}
		state.stopping = true;
		let snapshot = self.build_snapshot(&state);
		let _ = self.status_tx.send(snapshot);
	}

	fn complete_stop(&self, session: &SessionId) {
		let mut state = self.lock_state();
		if &state.session != session {
			return;
		}
		state.clear_replay();
		state.session = SessionId::generate();
		state.stopping = false;
		state.session_state = SessionState::Idle;
		let snapshot = self.build_snapshot(&state);
		let _ = self.status_tx.send(snapshot);
	}

	fn freeze_session(&self, session: &SessionId, final_state: SessionState) {
		let mut state = self.lock_state();
		if &state.session != session || state.stopping {
			return;
		}
		if state.frozen_at.is_none() {
			let now = self.clock.now_instant();
			state.trim_expired(now, &self.limits);
			state.frozen_at = Some(now);
		}
		state.session_state = final_state;
		let snapshot = self.build_snapshot(&state);
		let _ = self.status_tx.send(snapshot);
	}

	fn publish_for_session(&self, session: &SessionId, event: ChatEvent) {
		self.publish_inner(Some(session), event);
	}

	fn capture_issue_for_session(&self, session: &SessionId, issue: CaptureIssue) {
		let mut state = self.lock_state();
		if &state.session != session || state.stopping {
			return;
		}
		match issue {
			CaptureIssue::UpstreamError { possible_gap } => {
				state.upstream_errors = state.upstream_errors.saturating_add(1);
				if possible_gap {
					state.capture_gaps = state.capture_gaps.saturating_add(1);
				}
			}
			CaptureIssue::RejectedEvent => {
				state.rejected_events = state.rejected_events.saturating_add(1);
			}
		}
	}

	fn publish_tts_for_session(&self, session: &SessionId, cue: TtsCue) {
		let state = self.lock_state();
		if &state.session == session && !state.stopping && cue.session == *session {
			let _ = self.tts_tx.send(cue);
		}
	}

	fn history(&self, query: &HistoryQuery) -> Result<HistoryPage, ApiError> {
		let mut state = self.lock_state();
		let now = state.effective_now(self.clock.as_ref());
		state.trim_expired(now, &self.limits);

		let (since, until, high_water_seq, start_seq, limit) = if let Some(raw_cursor) = &query.cursor {
			let cursor = HistoryCursor::decode(raw_cursor)?;
			if query.session.as_ref().is_some_and(|s| s != &cursor.session) {
				return Err(ApiError::bad_request("history.invalid_cursor", json!({})));
			}
			if cursor.session != state.session {
				return Err(ApiError::conflict("history.stale_session", state.current_bounds_params()));
			}
			if cursor.next_seq <= state.evicted_through_seq {
				return Err(ApiError::gone("history.cursor_expired", state.current_bounds_params()));
			}
			(
				cursor.since,
				cursor.until,
				cursor.high_water_seq,
				cursor.next_seq,
				cursor.limit.min(self.limits.history_page_entries),
			)
		} else {
			if query.session.as_ref().is_some_and(|s| s != &state.session) {
				return Err(ApiError::conflict("history.stale_session", state.current_bounds_params()));
			}
			if let (Some(s), Some(u)) = (query.since, query.until)
				&& s > u
			{
				return Err(ApiError::bad_request(
					"history.invalid_range",
					json!({ "since": s, "until": u }),
				));
			}
			let requested = query.limit.unwrap_or(self.limits.history_page_entries);
			let limit = requested.clamp(1, self.limits.history_page_entries);
			(query.since, query.until, state.high_water_seq, 1, limit)
		};

		let start_idx = state.ring.partition_point(|entry| entry.envelope.seq < start_seq);
		let mut items = Vec::with_capacity(limit.min(state.ring.len().saturating_sub(start_idx)));
		let mut page_bytes = 0_usize;
		let mut next_matching_seq = None;

		for entry in state.ring.range(start_idx..) {
			if entry.envelope.seq > high_water_seq {
				break;
			}
			if since.is_some_and(|s| entry.envelope.t < s) {
				continue;
			}
			if until.is_some_and(|u| entry.envelope.t > u) {
				continue;
			}

			let entry_bytes = entry.envelope.payload_bytes();
			let fits_count = items.len() < limit;
			let fits_bytes = items.is_empty()
				|| page_bytes.saturating_add(entry_bytes) <= self.limits.history_page_bytes;

			if fits_count && fits_bytes {
				page_bytes = page_bytes.saturating_add(entry_bytes);
				items.push(entry.envelope.clone());
			} else {
				next_matching_seq = Some(entry.envelope.seq);
				break;
			}
		}

		let next_cursor = next_matching_seq.map(|next_seq| {
			HistoryCursor {
				session: state.session.clone(),
				since,
				until,
				high_water_seq,
				next_seq,
				limit,
			}
			.encode()
		});

		let oldest = state.ring.front().map(|e| &e.envelope);
		let newest = state.ring.back().map(|e| &e.envelope);

		Ok(HistoryPage {
			session: state.session.clone(),
			items,
			oldest_t: oldest.map(|e| e.t),
			newest_t: newest.map(|e| e.t),
			oldest_seq: oldest.map(|e| e.seq),
			newest_seq: newest.map(|e| e.seq),
			high_water_seq,
			next_cursor,
		})
	}

	fn bounds(&self) -> HistoryBounds {
		let mut state = self.lock_state();
		let now = state.effective_now(self.clock.as_ref());
		state.trim_expired(now, &self.limits);

		let oldest = state.ring.front().map(|e| &e.envelope);
		let newest = state.ring.back().map(|e| &e.envelope);

		HistoryBounds {
			session:        state.session.clone(),
			frozen:         state.frozen_at.is_some(),
			oldest_t:       oldest.map(|e| e.t),
			newest_t:       newest.map(|e| e.t),
			oldest_seq:     oldest.map(|e| e.seq),
			newest_seq:     newest.map(|e| e.seq),
			high_water_seq: state.high_water_seq,
			buckets:        self.build_density_buckets(&state),
			markers:        self.build_highlight_markers(&state),
		}
	}

	fn reveal(&self, id: &MessageId) -> Result<RevealResponse, ApiError> {
		let mut state = self.lock_state();
		let now = state.effective_now(self.clock.as_ref());
		state.trim_expired(now, &self.limits);

		let Some(&seq) = state.index.get(id) else {
			return Err(ApiError::not_found("history.not_found", json!({ "id": id })));
		};
		let Ok(pos) = state.ring.binary_search_by_key(&seq, |entry| entry.envelope.seq) else {
			return Err(ApiError::not_found("history.not_found", json!({ "id": id })));
		};
		let Some(text) = state.ring[pos].hidden_text.clone() else {
			return Err(ApiError::not_found("history.not_hidden", json!({ "id": id })));
		};

		Ok(RevealResponse { session: state.session.clone(), id: id.clone(), text })
	}

	fn subscribe(&self) -> StreamSubscription { self.subscribe_with(&SubscribeOptions::default()) }

	fn subscribe_with(&self, opts: &SubscribeOptions) -> StreamSubscription {
		let mut state = self.lock_state();
		let chat_rx = self.chat_tx.subscribe();
		let status_rx = self.status_tx.subscribe();
		let tts_rx = self.tts_tx.subscribe();
		let now = state.effective_now(self.clock.as_ref());
		state.trim_expired(now, &self.limits);

		let resume = opts.since_seq.filter(|seq| {
			opts.topics.contains(&StreamTopic::Chat)
				&& opts.session.as_ref() == Some(&state.session)
				&& *seq >= state.evicted_through_seq
				&& *seq <= state.high_water_seq
		});
		let skip = if let Some(seq) = resume {
			state.ring.partition_point(|entry| entry.envelope.seq <= seq)
		} else if opts.include_snapshot && opts.topics.contains(&StreamTopic::Chat) {
			state.ring.len().saturating_sub(self.limits.overlay_snapshot_entries)
		} else {
			state.ring.len()
		};
		let snapshot_events = state.ring.range(skip..).map(|entry| entry.envelope.clone()).collect();
		let status = self.build_snapshot(&state);
		let session = state.session.clone();
		let high_water_seq = state.high_water_seq;

		StreamSubscription {
			resumed: resume.is_some(),
			session,
			high_water_seq,
			status,
			snapshot_events,
			chat_rx,
			status_rx,
			tts_rx,
		}
	}

	fn resync_payload(&self) -> ResyncPayload {
		let mut state = self.lock_state();
		let now = state.effective_now(self.clock.as_ref());
		state.trim_expired(now, &self.limits);
		state.resync_payload()
	}

	fn record_subscriber_lag(&self, skipped: u64) {
		self.subscriber_lags.fetch_add(skipped, Ordering::Relaxed);
	}

	fn adjust_active_sse(&self, delta: isize) { Self::adjust_atomic(&self.active_sse, delta); }

	fn adjust_active_history(&self, delta: isize) {
		Self::adjust_atomic(&self.active_history, delta);
	}
}

impl ChatHub {
	fn adjust_atomic(counter: &AtomicUsize, delta: isize) {
		if delta >= 0 {
			counter.fetch_add(delta.unsigned_abs(), Ordering::Relaxed);
		} else {
			let dec = delta.unsigned_abs();
			let _ = counter
				.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |curr| Some(curr.saturating_sub(dec)));
		}
	}
}
