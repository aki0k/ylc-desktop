use std::{collections::{HashMap, HashSet, VecDeque}, marker::PhantomData, sync::{Arc, Mutex}, time::Duration};

use serde::{Deserialize, Serialize};
use tokio::{sync::{Notify, mpsc, oneshot}, task::JoinHandle};
use tokio_util::sync::CancellationToken;

use crate::{Audio, TtsError, TtsProvider, Utterance};

/// Event published to the overlay when an audio clip is ready for playback.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct TtsNotification {
	/// Unique clip identifier used for `/api/tts/<id>.mp3` and playback acknowledgement.
	pub id:         String,
	/// Source chat event identifier (or synthetic test identifier).
	pub event_id:   String,
	/// Session identifier that owns this playback request.
	pub session_id: String,
	/// Relative URL where the overlay fetches the audio bytes.
	pub url:        String,
}

/// Stored audio clip metadata returned for replay or inspection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredClip {
	/// Clip identifier in the store.
	pub id:       String,
	/// Source event identifier associated with the clip.
	pub event_id: String,
	/// Encoded audio payload.
	pub audio:    Audio,
}

struct BlobEntry {
	audio:     Audio,
	ref_count: usize,
}

struct ClipRecord {
	blob_hash: u64,
	event_id:  String,
	seq:       u64,
}

struct AudioStoreInner {
	budget_bytes: usize,
	used_bytes:   usize,
	next_seq:     u64,
	blobs:        HashMap<u64, BlobEntry>,
	clips:        HashMap<String, ClipRecord>,
	order:        VecDeque<(String, u64)>,
	active_id:    Option<String>,
	last_id:      Option<String>,
}

impl AudioStoreInner {
	fn new(budget_bytes: usize) -> Self {
		Self {
			budget_bytes,
			used_bytes: 0,
			next_seq: 0,
			blobs: HashMap::new(),
			clips: HashMap::new(),
			order: VecDeque::new(),
			active_id: None,
			last_id: None,
		}
	}

	fn hash_bytes(bytes: &[u8]) -> u64 {
		let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
		for byte in bytes {
			hash ^= u64::from(*byte);
			hash = hash.wrapping_mul(0x0100_0000_01b3);
		}
		hash
	}

	fn insert(
		&mut self,
		id: String,
		event_id: String,
		audio: Audio,
		make_active: bool,
	) -> Result<(), TtsError> {
		let clip_len = audio.len();
		if clip_len > Audio::MAX_CLIP_BYTES {
			return Err(TtsError::ClipTooLarge { limit: Audio::MAX_CLIP_BYTES });
		}
		if clip_len > self.budget_bytes {
			return Err(TtsError::BudgetExceeded { budget: self.budget_bytes });
		}

		// If replacing an existing ID, release its old blob reference first.
		self.remove_clip(&id);

		let blob_hash = Self::hash_bytes(audio.bytes().as_ref());
		let already_present =
			self.blobs.get(&blob_hash).is_some_and(|entry| entry.audio.bytes() == audio.bytes());
		let added_bytes = if already_present { 0 } else { clip_len };

		// Evict oldest non-active clips (prefer keeping `last_id`, then evict `last_id` if needed).
		while self.used_bytes.saturating_add(added_bytes) > self.budget_bytes {
			if !self.evict_one(true) && !self.evict_one(false) {
				break;
			}
		}

		if self.used_bytes.saturating_add(added_bytes) > self.budget_bytes {
			return Err(TtsError::BudgetExceeded { budget: self.budget_bytes });
		}

		if already_present {
			if let Some(entry) = self.blobs.get_mut(&blob_hash) {
				entry.ref_count += 1;
			}
			self.finish_insert(id, event_id, blob_hash, make_active);
		} else {
			let hash = self.unique_blob_hash(blob_hash, &audio);
			self.used_bytes = self.used_bytes.saturating_add(clip_len);
			self.blobs.insert(hash, BlobEntry { audio, ref_count: 1 });
			self.finish_insert(id, event_id, hash, make_active);
		}

		Ok(())
	}

	fn finish_insert(&mut self, id: String, event_id: String, blob_hash: u64, make_active: bool) {
		self.next_seq = self.next_seq.wrapping_add(1);
		let seq = self.next_seq;
		self.clips.insert(id.clone(), ClipRecord { blob_hash, event_id, seq });
		self.order.push_back((id.clone(), seq));
		self.last_id = Some(id.clone());
		if make_active {
			self.active_id = Some(id);
		}
		self.compact_order();
	}

	fn unique_blob_hash(&self, mut hash: u64, audio: &Audio) -> u64 {
		while let Some(existing) = self.blobs.get(&hash) {
			if existing.audio.bytes() == audio.bytes() {
				break;
			}
			hash = hash.wrapping_add(1);
		}
		hash
	}

	fn evict_one(&mut self, protect_last: bool) -> bool {
		let len = self.order.len();
		for _ in 0..len {
			let Some((id, seq)) = self.order.pop_front() else {
				break;
			};
			let is_live = self.clips.get(&id).is_some_and(|rec| rec.seq == seq);
			if !is_live {
				continue;
			}
			let is_active = self.active_id.as_deref() == Some(id.as_str());
			let is_last = protect_last && self.last_id.as_deref() == Some(id.as_str());
			if is_active || is_last {
				self.order.push_back((id, seq));
				continue;
			}
			self.remove_clip(&id);
			return true;
		}
		false
	}

	fn remove_clip(&mut self, id: &str) {
		if let Some(record) = self.clips.remove(id) {
			if self.active_id.as_deref() == Some(id) {
				self.active_id = None;
			}
			if self.last_id.as_deref() == Some(id) {
				self.last_id = None;
			}
			let remove_blob = if let Some(blob) = self.blobs.get_mut(&record.blob_hash) {
				blob.ref_count = blob.ref_count.saturating_sub(1);
				blob.ref_count == 0
			} else {
				false
			};
			if remove_blob && let Some(blob) = self.blobs.remove(&record.blob_hash) {
				self.used_bytes = self.used_bytes.saturating_sub(blob.audio.len());
			}
		}
	}

	fn compact_order(&mut self) {
		if self.order.len() > self.clips.len().saturating_mul(4).saturating_add(32) {
			let clips = &self.clips;
			self.order.retain(|(id, seq)| clips.get(id).is_some_and(|rec| rec.seq == *seq));
		}
	}

	fn clear(&mut self) {
		self.blobs.clear();
		self.clips.clear();
		self.order.clear();
		self.active_id = None;
		self.last_id = None;
		self.used_bytes = 0;
	}
}

/// Bounded in-memory audio storage shared between active playback and replay-last cache.
///
/// Enforces a single byte budget (default 8 MiB) across all stored payloads and a 1 MiB
/// cap per clip. Identical audio payloads (such as replayed clips) share storage without
/// double-counting memory.
#[derive(Clone)]
pub struct AudioStore {
	inner: Arc<Mutex<AudioStoreInner>>,
}

impl AudioStore {
	/// Default shared byte budget across cached and active clips (8 MiB).
	pub const DEFAULT_BUDGET_BYTES: usize = 8 * 1024 * 1024;

	/// Creates a store with [`Self::DEFAULT_BUDGET_BYTES`] (8 MiB).
	#[must_use]
	pub fn new() -> Self { Self::with_budget(Self::DEFAULT_BUDGET_BYTES) }

	/// Creates a store with a custom total byte budget.
	#[must_use]
	pub fn with_budget(budget_bytes: usize) -> Self {
		Self { inner: Arc::new(Mutex::new(AudioStoreInner::new(budget_bytes))) }
	}

	/// Returns the configured byte budget.
	#[must_use]
	pub fn budget_bytes(&self) -> usize {
		self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner).budget_bytes
	}

	/// Returns the current total audio bytes held in memory.
	#[must_use]
	pub fn used_bytes(&self) -> usize {
		self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner).used_bytes
	}

	/// Returns the number of indexed clip IDs currently held in the store.
	#[must_use]
	pub fn len(&self) -> usize {
		self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clips.len()
	}

	/// Returns `true` when the store holds no clips.
	#[must_use]
	pub fn is_empty(&self) -> bool { self.len() == 0 }

	/// Inserts a clip and marks it as the currently playing active clip.
	///
	/// # Errors
	///
	/// Returns [`TtsError::ClipTooLarge`] if the clip exceeds [`Audio::MAX_CLIP_BYTES`], or
	/// [`TtsError::BudgetExceeded`] if it cannot fit within the store budget even after
	/// evicting non-active clips.
	pub fn insert_active(&self, id: String, event_id: String, audio: Audio) -> Result<(), TtsError> {
		self
			.inner
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.insert(id, event_id, audio, true)
	}

	/// Inserts a non-active clip into the store.
	///
	/// # Errors
	///
	/// Returns [`TtsError::ClipTooLarge`] or [`TtsError::BudgetExceeded`] when limits are exceeded.
	pub fn insert(&self, id: String, event_id: String, audio: Audio) -> Result<(), TtsError> {
		self
			.inner
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.insert(id, event_id, audio, false)
	}

	/// Looks up audio bytes by clip identifier for HTTP serving.
	#[must_use]
	pub fn get(&self, id: &str) -> Option<Audio> {
		let guard = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		let record = guard.clips.get(id)?;
		guard.blobs.get(&record.blob_hash).map(|blob| blob.audio.clone())
	}

	/// Clears the active marker for `id`, leaving its bytes cached for replay within budget.
	pub fn mark_finished(&self, id: &str) {
		let mut guard = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		if guard.active_id.as_deref() == Some(id) {
			guard.active_id = None;
		}
	}

	/// Returns the most recently stored clip for "replay last", if still cached.
	#[must_use]
	pub fn last_clip(&self) -> Option<StoredClip> {
		let guard = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		let last_id = guard.last_id.as_ref()?;
		let record = guard.clips.get(last_id)?;
		let audio = guard.blobs.get(&record.blob_hash)?.audio.clone();
		Some(StoredClip { id: last_id.clone(), event_id: record.event_id.clone(), audio })
	}

	/// Clears all cached clips, active state, and replay history (used on session close).
	pub fn clear(&self) {
		self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
	}
}

impl Default for AudioStore {
	fn default() -> Self { Self::new() }
}

/// Configuration for a session-scoped [`TtsQueue`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TtsQueueConfig {
	/// Maximum queued utterances waiting behind the active playback (default: 20).
	pub backlog_limit:     usize,
	/// Number of recent event IDs tracked for deduplication (default: 256).
	pub dedup_capacity:    usize,
	/// Maximum duration allowed for a single provider synthesis call (default: 15s).
	pub synthesis_timeout: Duration,
	/// Maximum duration to wait for overlay playback acknowledgement (default: 45s).
	pub playback_timeout:  Duration,
	/// Shared memory budget for [`AudioStore`] (default: 8 MiB).
	pub budget_bytes:      usize,
	/// URL prefix used when building [`TtsNotification::url`] (default: `"/api/tts"`).
	pub url_prefix:        String,
}

impl TtsQueueConfig {
	/// Default maximum queued backlog items.
	pub const DEFAULT_BACKLOG_LIMIT: usize = 20;
	/// Default per-session deduplication window.
	pub const DEFAULT_DEDUP_CAPACITY: usize = 256;
	/// Default overlay playback acknowledgement timeout.
	pub const DEFAULT_PLAYBACK_TIMEOUT: Duration = Duration::from_secs(45);
	/// Default provider synthesis timeout.
	pub const DEFAULT_SYNTHESIS_TIMEOUT: Duration = Duration::from_secs(15);
	/// Default URL path prefix for clip delivery.
	pub const DEFAULT_URL_PREFIX: &'static str = "/api/tts";
}

impl Default for TtsQueueConfig {
	fn default() -> Self {
		Self {
			backlog_limit:     Self::DEFAULT_BACKLOG_LIMIT,
			dedup_capacity:    Self::DEFAULT_DEDUP_CAPACITY,
			synthesis_timeout: Self::DEFAULT_SYNTHESIS_TIMEOUT,
			playback_timeout:  Self::DEFAULT_PLAYBACK_TIMEOUT,
			budget_bytes:      AudioStore::DEFAULT_BUDGET_BYTES,
			url_prefix:        Self::DEFAULT_URL_PREFIX.to_owned(),
		}
	}
}

enum QueueItem {
	Synthesize(Utterance),
	Replay { event_id: String, audio: Audio },
}

impl QueueItem {
	fn event_id(&self) -> &str {
		match self {
			Self::Synthesize(utterance) => &utterance.event_id,
			Self::Replay { event_id, .. } => event_id,
		}
	}
}

struct QueueState {
	backlog:        VecDeque<QueueItem>,
	dedup_set:      HashSet<String>,
	dedup_order:    VecDeque<String>,
	backlog_limit:  usize,
	dedup_capacity: usize,
	active_clip_id: Option<String>,
	active_ack:     Option<oneshot::Sender<()>>,
	last_error:     Option<String>,
}

impl QueueState {
	fn new(backlog_limit: usize, dedup_capacity: usize) -> Self {
		Self {
			backlog: VecDeque::new(),
			dedup_set: HashSet::new(),
			dedup_order: VecDeque::new(),
			backlog_limit,
			dedup_capacity,
			active_clip_id: None,
			active_ack: None,
			last_error: None,
		}
	}

	fn record_event_id(&mut self, event_id: &str) -> bool {
		if self.dedup_capacity == 0 {
			return true;
		}
		if self.dedup_set.contains(event_id) {
			return false;
		}
		while self.dedup_order.len() >= self.dedup_capacity {
			if let Some(oldest) = self.dedup_order.pop_front() {
				self.dedup_set.remove(&oldest);
			}
		}
		self.dedup_set.insert(event_id.to_owned());
		self.dedup_order.push_back(event_id.to_owned());
		true
	}

	fn push_backlog(&mut self, session_id: &str, item: QueueItem) -> bool {
		if self.backlog_limit == 0 {
			tracing::warn!(
				session_id,
				dropped_event_id = item.event_id(),
				"TTS queue backlog limit is zero; dropping utterance"
			);
			return false;
		}
		while self.backlog.len() >= self.backlog_limit {
			if let Some(dropped) = self.backlog.pop_front() {
				tracing::warn!(
					session_id,
					dropped_event_id = dropped.event_id(),
					"TTS queue backlog full; dropping oldest utterance"
				);
			}
		}
		self.backlog.push_back(item);
		true
	}
}

/// Type-erased, clonable handle to a running [`TtsQueue`].
#[derive(Clone)]
pub struct TtsQueueHandle {
	session_id: Arc<str>,
	store:      AudioStore,
	state:      Arc<Mutex<QueueState>>,
	notify:     Arc<Notify>,
	cancel:     CancellationToken,
}

impl TtsQueueHandle {
	/// Returns the session identifier bound to this queue.
	#[must_use]
	pub fn session_id(&self) -> &str { &self.session_id }

	/// Returns the bounded [`AudioStore`] backing this queue.
	#[must_use]
	pub const fn store(&self) -> &AudioStore { &self.store }

	/// Enqueues an utterance subject to per-session deduplication and backlog bounds.
	///
	/// Returns `false` if the session is cancelled, the event ID was already seen within
	/// the dedup window, or `backlog_limit` is zero.
	#[must_use]
	pub fn enqueue(&self, utterance: Utterance) -> bool {
		if self.cancel.is_cancelled() {
			return false;
		}
		let mut guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		if !guard.record_event_id(&utterance.event_id) {
			return false;
		}
		let pushed = guard.push_backlog(&self.session_id, QueueItem::Synthesize(utterance));
		drop(guard);
		if pushed {
			self.notify.notify_one();
		}
		pushed
	}

	/// Enqueues a synthetic test utterance, bypassing event-ID deduplication.
	#[must_use]
	pub fn enqueue_test(&self, utterance: Utterance) -> bool {
		if self.cancel.is_cancelled() {
			return false;
		}
		let mut guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		let pushed = guard.push_backlog(&self.session_id, QueueItem::Synthesize(utterance));
		drop(guard);
		if pushed {
			self.notify.notify_one();
		}
		pushed
	}

	/// Replays the most recently synthesized clip using its cached audio bytes.
	///
	/// Returns `false` if the session is cancelled or no clip is cached.
	#[must_use]
	pub fn replay_last(&self) -> bool {
		if self.cancel.is_cancelled() {
			return false;
		}
		let Some(clip) = self.store.last_clip() else {
			return false;
		};
		let mut guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		let pushed = guard.push_backlog(&self.session_id, QueueItem::Replay {
			event_id: clip.event_id,
			audio:    clip.audio,
		});
		drop(guard);
		if pushed {
			self.notify.notify_one();
		}
		pushed
	}

	/// Acknowledges completion of the currently playing clip so the queue advances.
	///
	/// Ignores stale acknowledgements from other session IDs or non-active clip IDs,
	/// returning `false` in those cases.
	#[must_use]
	pub fn ack_done(&self, session_id: &str, clip_id: &str) -> bool {
		if session_id != self.session_id.as_ref() {
			return false;
		}
		let mut guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		if guard.active_clip_id.as_deref() != Some(clip_id) {
			return false;
		}
		guard.active_clip_id = None;
		let ack = guard.active_ack.take();
		drop(guard);
		ack.is_some_and(|tx| tx.send(()).is_ok())
	}

	/// Returns the machine-readable code of the most recent synthesis or storage error.
	#[must_use]
	pub fn last_error(&self) -> Option<String> {
		self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).last_error.clone()
	}

	/// Clears the recorded last error.
	pub fn clear_last_error(&self) {
		self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).last_error = None;
	}

	/// Returns the number of utterances currently waiting in the backlog.
	#[must_use]
	pub fn pending_len(&self) -> usize {
		self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).backlog.len()
	}

	/// Returns the clip identifier currently awaiting playback completion, if any.
	#[must_use]
	pub fn active_clip_id(&self) -> Option<String> {
		self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).active_clip_id.clone()
	}

	/// Cancels active playback, drops queued items, and clears the audio store.
	pub fn cancel(&self) {
		self.cancel.cancel();
		{
			let mut guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
			guard.backlog.clear();
			guard.active_clip_id = None;
			guard.active_ack = None;
		}
		self.store.clear();
		self.notify.notify_waiters();
	}
}

/// Session-scoped sequential TTS queue that synthesizes utterances and paces playback.
pub struct TtsQueue<P: TtsProvider> {
	handle:    TtsQueueHandle,
	worker:    Option<JoinHandle<()>>,
	_provider: PhantomData<P>,
}

impl<P: TtsProvider> TtsQueue<P> {
	/// Spawns a sequential playback worker and returns the queue controller plus the
	/// notification channel for overlay delivery.
	#[must_use]
	pub fn spawn(
		session_id: impl Into<String>,
		provider: P,
		config: TtsQueueConfig,
	) -> (Self, mpsc::Receiver<TtsNotification>) {
		Self::spawn_with_token(session_id, provider, config, CancellationToken::new())
	}

	/// Spawns a sequential playback worker bound to an external [`CancellationToken`].
	#[must_use]
	pub fn spawn_with_token(
		session_id: impl Into<String>,
		provider: P,
		config: TtsQueueConfig,
		cancel: CancellationToken,
	) -> (Self, mpsc::Receiver<TtsNotification>) {
		let session_id: Arc<str> = Arc::from(session_id.into());
		let store = AudioStore::with_budget(config.budget_bytes);
		let state = Arc::new(Mutex::new(QueueState::new(config.backlog_limit, config.dedup_capacity)));
		let notify = Arc::new(Notify::new());
		let (tx, rx) = mpsc::channel(16);

		let handle = TtsQueueHandle {
			session_id: Arc::clone(&session_id),
			store:      store.clone(),
			state:      Arc::clone(&state),
			notify:     Arc::clone(&notify),
			cancel:     cancel.clone(),
		};

		let worker = tokio::spawn(Self::run_worker(
			session_id, provider, config, store, state, notify, cancel, tx,
		));

		(Self { handle, worker: Some(worker), _provider: PhantomData }, rx)
	}

	/// Returns a type-erased clonable handle to this queue.
	#[must_use]
	pub fn handle(&self) -> TtsQueueHandle { self.handle.clone() }

	/// Returns the session identifier bound to this queue.
	#[must_use]
	pub fn session_id(&self) -> &str { self.handle.session_id() }

	/// Returns the bounded [`AudioStore`] backing this queue.
	#[must_use]
	pub const fn store(&self) -> &AudioStore { self.handle.store() }

	/// Enqueues an utterance subject to per-session deduplication and backlog bounds.
	#[must_use]
	pub fn enqueue(&self, utterance: Utterance) -> bool { self.handle.enqueue(utterance) }

	/// Enqueues a synthetic test utterance, bypassing event-ID deduplication.
	#[must_use]
	pub fn enqueue_test(&self, utterance: Utterance) -> bool { self.handle.enqueue_test(utterance) }

	/// Replays the most recently synthesized clip using cached audio bytes.
	#[must_use]
	pub fn replay_last(&self) -> bool { self.handle.replay_last() }

	/// Acknowledges completion of the currently playing clip so the queue advances.
	#[must_use]
	pub fn ack_done(&self, session_id: &str, clip_id: &str) -> bool {
		self.handle.ack_done(session_id, clip_id)
	}

	/// Returns the machine-readable error code from the latest synthesis or storage failure.
	#[must_use]
	pub fn last_error(&self) -> Option<String> { self.handle.last_error() }

	/// Clears the recorded last error.
	pub fn clear_last_error(&self) { self.handle.clear_last_error(); }

	/// Returns the number of queued utterances waiting behind the active clip.
	#[must_use]
	pub fn pending_len(&self) -> usize { self.handle.pending_len() }

	/// Returns the clip identifier currently awaiting playback completion, if any.
	#[must_use]
	pub fn active_clip_id(&self) -> Option<String> { self.handle.active_clip_id() }

	/// Cancels active playback, drops queued items, and clears the audio store.
	pub fn cancel(&self) { self.handle.cancel(); }

	/// Cancels the session queue and waits for the background worker to exit cleanly.
	pub async fn shutdown(mut self) {
		self.handle.cancel();
		if let Some(worker) = self.worker.take() {
			let _ = worker.await;
		}
	}

	#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
	async fn run_worker(
		session_id: Arc<str>,
		provider: P,
		config: TtsQueueConfig,
		store: AudioStore,
		state: Arc<Mutex<QueueState>>,
		notify: Arc<Notify>,
		cancel: CancellationToken,
		tx: mpsc::Sender<TtsNotification>,
	) {
		let mut clip_seq: u64 = 1;
		let url_prefix = config.url_prefix.trim_end_matches('/').to_owned();

		loop {
			let Some(item) = Self::next_item(&state, &notify, &cancel).await else {
				store.clear();
				return;
			};

			let Some((event_id, audio)) =
				Self::resolve_audio(&session_id, &provider, &config, &state, &cancel, item).await
			else {
				if cancel.is_cancelled() {
					store.clear();
					return;
				}
				continue;
			};

			let clip_id = format!("tts-{clip_seq}");
			clip_seq = clip_seq.wrapping_add(1);

			if let Err(err) = store.insert_active(clip_id.clone(), event_id.clone(), audio) {
				let code = err.code();
				tracing::warn!(
					session_id = %session_id,
					event_id = %event_id,
					error_code = code,
					error = %err,
					"failed to store TTS clip"
				);
				state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).last_error =
					Some(code.to_owned());
				continue;
			}

			let (ack_tx, ack_rx) = oneshot::channel();
			{
				let mut guard = state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
				guard.active_clip_id = Some(clip_id.clone());
				guard.active_ack = Some(ack_tx);
			}

			let notification = TtsNotification {
				url: format!("{url_prefix}/{clip_id}.mp3"),
				id: clip_id.clone(),
				event_id,
				session_id: session_id.to_string(),
			};

			let sent = tokio::select! {
				biased;
				() = cancel.cancelled() => {
					Self::finish_clip(&state, &store, &clip_id);
					store.clear();
					return;
				}
				res = tx.send(notification) => res,
			};
			if sent.is_err() {
				Self::finish_clip(&state, &store, &clip_id);
				store.clear();
				return;
			}

			tokio::select! {
				biased;
				() = cancel.cancelled() => {
					Self::finish_clip(&state, &store, &clip_id);
					store.clear();
					return;
				}
				res = tokio::time::timeout(config.playback_timeout, ack_rx) => {
					if res.is_err() {
						tracing::warn!(
							session_id = %session_id,
							clip_id = %clip_id,
							"TTS playback acknowledgement timed out"
						);
					}
				}
			}

			Self::finish_clip(&state, &store, &clip_id);
		}
	}

	async fn next_item(
		state: &Mutex<QueueState>,
		notify: &Notify,
		cancel: &CancellationToken,
	) -> Option<QueueItem> {
		loop {
			if cancel.is_cancelled() {
				return None;
			}
			if let Some(item) =
				state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).backlog.pop_front()
			{
				return Some(item);
			}
			tokio::select! {
				biased;
				() = cancel.cancelled() => return None,
				() = notify.notified() => {}
			}
		}
	}

	async fn resolve_audio(
		session_id: &str,
		provider: &P,
		config: &TtsQueueConfig,
		state: &Mutex<QueueState>,
		cancel: &CancellationToken,
		item: QueueItem,
	) -> Option<(String, Audio)> {
		match item {
			QueueItem::Replay { event_id, audio } => Some((event_id, audio)),
			QueueItem::Synthesize(utterance) => {
				let synth = provider.synthesize(&utterance.text);
				let outcome = tokio::select! {
					biased;
					() = cancel.cancelled() => return None,
					res = tokio::time::timeout(config.synthesis_timeout, synth) => res,
				};
				match outcome {
					Ok(Ok(audio)) => {
						state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).last_error = None;
						Some((utterance.event_id, audio))
					}
					Ok(Err(err)) => {
						let code = provider.error_code(&err);
						tracing::warn!(
							session_id,
							event_id = %utterance.event_id,
							error_code = code,
							error = %err,
							"TTS synthesis failed"
						);
						state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).last_error =
							Some(code.to_owned());
						None
					}
					Err(_elapsed) => {
						let code = TtsError::Timeout.code();
						tracing::warn!(
							session_id,
							event_id = %utterance.event_id,
							error_code = code,
							"TTS synthesis timed out"
						);
						state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).last_error =
							Some(code.to_owned());
						None
					}
				}
			}
		}
	}

	fn finish_clip(state: &Mutex<QueueState>, store: &AudioStore, clip_id: &str) {
		{
			let mut guard = state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
			if guard.active_clip_id.as_deref() == Some(clip_id) {
				guard.active_clip_id = None;
				guard.active_ack = None;
			}
		}
		store.mark_finished(clip_id);
	}
}

impl<P: TtsProvider> Drop for TtsQueue<P> {
	fn drop(&mut self) { self.handle.cancel(); }
}
