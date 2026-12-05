//! Moderation pipeline, asynchronous batched toxicity worker, and hot-reload support.

use std::{convert::Infallible, marker::PhantomData, sync::{Arc, Mutex, PoisonError, RwLock, atomic::{AtomicU64, Ordering}}, time::Duration};

use tokio::{sync::mpsc::{self, error::TrySendError}, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use ylc_core::{Author, ChannelId, ChatEvent, MessageId, ModerationAction, ModerationReason, ModerationVerdict, Roles, ToxicityScore};

use crate::{keyword::KeywordFilter, normalize::NormalizedText, policy::{ModerationConfig, Policy}, rule::{ModerationLists, RuleParseError}, spam::SpamFilter, topic::TopicFilter, users::BlockedUsers, verdict::{CommentFilter, Findings}};

/// Batched ML toxicity scoring backend.
pub trait ToxicityScorer: Send + Sync + 'static {
	/// Backend error type.
	type Error: std::error::Error + Send + Sync + 'static;

	/// Scores a slice of raw comment texts and returns one probability in `[0.0, 1.0]` per input.
	///
	/// # Errors
	/// Returns an error if tokenization or inference fails.
	fn score_batch(&self, texts: &[&str]) -> Result<Vec<f32>, Self::Error>;
}

/// Inert [`ToxicityScorer`] used when ML toxicity scoring is disabled or unavailable.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopScorer;

impl ToxicityScorer for NoopScorer {
	type Error = Infallible;

	fn score_batch(&self, texts: &[&str]) -> Result<Vec<f32>, Self::Error> {
		Ok(vec![0.0; texts.len()])
	}
}

/// Detailed result returned by [`ModerationPipeline::test_text`] for Settings preview UIs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModerationTestResult {
	/// Final verdict produced by the policy, or `None` when the comment is allowed.
	pub verdict:             Option<ModerationVerdict>,
	/// Raw findings gathered across all filter stages.
	pub findings:            Findings,
	/// `exact` normalized form of the tested text.
	pub normalized_exact:    String,
	/// `folded` normalized form of the tested text.
	pub normalized_folded:   String,
	/// `squashed` normalized form of the tested text.
	pub normalized_squashed: String,
}

struct ScoringJob {
	message_id:     MessageId,
	author:         Author,
	text:           String,
	is_paid:        bool,
	sync_findings:  Findings,
	sync_verdict:   Option<ModerationVerdict>,
	custom_pattern: Option<String>,
}

/// Original chat content associated with an enforced moderation decision.
pub struct ModerationAudit<'a> {
	/// Source message identifier.
	pub message_id:     &'a MessageId,
	/// Original author.
	pub author:         &'a Author,
	/// Original message text before masking or redaction.
	pub text:           &'a str,
	/// Enforced moderation verdict.
	pub verdict:        &'a ModerationVerdict,
	/// Whether this decision triggered a new session auto-block.
	pub auto_blocked:   bool,
	/// Custom rule pattern when a denylist entry produced the decision.
	pub custom_pattern: Option<&'a str>,
}

type AuditObserver = Arc<dyn Fn(ModerationAudit<'_>) + Send + Sync>;

struct CompiledState {
	config:         ModerationConfig,
	lists:          ModerationLists,
	keyword_filter: KeywordFilter,
	topic_filter:   TopicFilter,
	spam_filter:    SpamFilter,
	policy:         Policy,
	extra_filters:  Vec<Box<dyn CommentFilter>>,
	audit:          Option<AuditObserver>,
}

impl CompiledState {
	fn build(
		config: ModerationConfig,
		lists: ModerationLists,
		extra_filters: Vec<Box<dyn CommentFilter>>,
	) -> Result<Self, RuleParseError> {
		let keyword_filter = KeywordFilter::from_lists_with_toggles(
			&lists,
			config.enable_vi_profanity,
			config.enable_en_profanity,
			config.enable_allowlist,
			config.enable_denylist,
		)?;
		let topic_filter = TopicFilter::parse(&lists.vi_sensitive, config.topic_groups)?;
		let spam_filter = SpamFilter::new(config.hide_links, config.max_message_chars);
		let policy = Policy::new(config.clone());
		Ok(Self {
			config,
			lists,
			keyword_filter,
			topic_filter,
			spam_filter,
			policy,
			extra_filters,
			audit: None,
		})
	}
}

/// Asynchronous micro-batching worker that runs a [`ToxicityScorer`] off the chat hot path.
///
/// Enforces a bounded 128-job queue, micro-batches of up to 16 comments or 150 ms, strictly
/// one inference batch in flight via [`tokio::task::spawn_blocking`], degraded-coverage
/// accounting under backpressure, and cancellation that discards late results.
pub struct BatchWorker<S: ToxicityScorer> {
	tx:                Mutex<Option<mpsc::Sender<ScoringJob>>>,
	cancel:            CancellationToken,
	degraded_ml_count: Arc<AtomicU64>,
	handle:            Mutex<Option<JoinHandle<()>>>,
	_marker:           PhantomData<S>,
}

impl<S: ToxicityScorer> BatchWorker<S> {
	/// Maximum number of comments scored in a single inference call.
	pub const MAX_BATCH_SIZE: usize = 16;
	/// Maximum wait window to accumulate a batch once the first job arrives.
	pub const MAX_BATCH_WAIT: Duration = Duration::from_millis(150);
	/// Bounded pending job queue capacity before dropping ML scoring and counting degraded coverage.
	pub const QUEUE_CAPACITY: usize = 128;

	fn spawn(
		scorer: Arc<S>,
		state: Arc<RwLock<CompiledState>>,
		blocked_users: Arc<BlockedUsers>,
		event_tx: mpsc::Sender<ChatEvent>,
	) -> Self {
		let (tx, rx) = mpsc::channel(Self::QUEUE_CAPACITY);
		let cancel = CancellationToken::new();
		let degraded_ml_count = Arc::new(AtomicU64::new(0));
		let loop_cancel = cancel.clone();

		let handle =
			tokio::spawn(run_worker_loop(rx, scorer, state, blocked_users, event_tx, loop_cancel));

		Self {
			tx: Mutex::new(Some(tx)),
			cancel,
			degraded_ml_count,
			handle: Mutex::new(Some(handle)),
			_marker: PhantomData,
		}
	}

	fn try_enqueue(&self, job: ScoringJob) -> bool {
		if self.cancel.is_cancelled() {
			return false;
		}
		let guard = self.tx.lock().unwrap_or_else(PoisonError::into_inner);
		let Some(tx) = guard.as_ref() else {
			return false;
		};
		match tx.try_send(job) {
			Ok(()) => true,
			Err(TrySendError::Full(_) | TrySendError::Closed(_)) => {
				self.degraded_ml_count.fetch_add(1, Ordering::Relaxed);
				false
			}
		}
	}

	/// Returns the total number of comments whose ML scoring was skipped due to backpressure.
	#[must_use]
	pub fn degraded_ml_count(&self) -> u64 { self.degraded_ml_count.load(Ordering::Relaxed) }

	/// Cancels the worker and closes its input channel without awaiting the active batch.
	///
	/// Any in-flight inference output produced after cancellation is discarded.
	pub fn stop(&self) {
		self.cancel.cancel();
		let mut guard = self.tx.lock().unwrap_or_else(PoisonError::into_inner);
		guard.take();
	}

	/// Cancels the worker, closes input, discards pending jobs, and awaits the active batch.
	pub async fn shutdown(&self) {
		self.stop();
		let handle = {
			let mut guard = self.handle.lock().unwrap_or_else(PoisonError::into_inner);
			guard.take()
		};
		if let Some(handle) = handle {
			let _ = handle.await;
		}
	}
}

impl<S: ToxicityScorer> Drop for BatchWorker<S> {
	fn drop(&mut self) { self.stop(); }
}

/// Hot-reloadable comment moderation pipeline combining synchronous filters with optional ML scoring.
pub struct ModerationPipeline<S: ToxicityScorer = NoopScorer> {
	state:         Arc<RwLock<CompiledState>>,
	blocked_users: Arc<BlockedUsers>,
	worker:        Option<BatchWorker<S>>,
}

impl ModerationPipeline<NoopScorer> {
	/// Creates a synchronous-only pipeline without an ML worker.
	///
	/// # Errors
	/// Returns [`RuleParseError`] if any rule or sensitive-topic list fails to parse.
	pub fn new(
		config: ModerationConfig,
		lists: ModerationLists,
		blocked_users: Arc<BlockedUsers>,
	) -> Result<Self, RuleParseError> {
		let state = CompiledState::build(config, lists, Vec::new())?;
		Ok(Self { state: Arc::new(RwLock::new(state)), blocked_users, worker: None })
	}

	/// Creates a synchronous-only pipeline seeded with default rules and default settings.
	///
	/// # Panics
	/// Never panics unless the embedded seed lists are malformed.
	#[must_use]
	pub fn default_seeded() -> Self {
		Self::new(
			ModerationConfig::default(),
			ModerationLists::default_seeded(),
			Arc::new(BlockedUsers::default()),
		)
		.expect("embedded seed lists must parse cleanly")
	}
}

impl<S: ToxicityScorer> ModerationPipeline<S> {
	/// Creates a pipeline wired to an asynchronous [`BatchWorker`] that emits
	/// [`ChatEvent::Moderated`] updates on `event_tx`.
	///
	/// Must be called from within a Tokio runtime context.
	///
	/// # Errors
	/// Returns [`RuleParseError`] if any rule or sensitive-topic list fails to parse.
	pub fn with_scorer(
		config: ModerationConfig,
		lists: ModerationLists,
		blocked_users: Arc<BlockedUsers>,
		scorer: Arc<S>,
		event_tx: mpsc::Sender<ChatEvent>,
	) -> Result<Self, RuleParseError> {
		let compiled = CompiledState::build(config, lists, Vec::new())?;
		let state = Arc::new(RwLock::new(compiled));
		let worker =
			BatchWorker::spawn(scorer, Arc::clone(&state), Arc::clone(&blocked_users), event_tx);
		Ok(Self { state, blocked_users, worker: Some(worker) })
	}

	/// Registers a nonblocking observer for hidden and masked chat, including asynchronous decisions.
	pub fn set_audit_observer(&self, observer: impl Fn(ModerationAudit<'_>) + Send + Sync + 'static) {
		self.state.write().unwrap_or_else(PoisonError::into_inner).audit = Some(Arc::new(observer));
	}

	/// Appends a custom synchronous [`CommentFilter`] to the pipeline.
	pub fn add_filter(&self, filter: Box<dyn CommentFilter>) {
		let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
		guard.extra_filters.push(filter);
	}

	/// Atomically compiles and swaps new moderation config and lists without restarting capture.
	///
	/// # Errors
	/// Returns [`RuleParseError`] without modifying the active pipeline if compilation fails.
	pub fn reload(
		&self,
		config: ModerationConfig,
		lists: ModerationLists,
	) -> Result<(), RuleParseError> {
		let keyword_filter = KeywordFilter::from_lists_with_toggles(
			&lists,
			config.enable_vi_profanity,
			config.enable_en_profanity,
			config.enable_allowlist,
			config.enable_denylist,
		)?;
		let topic_filter = TopicFilter::parse(&lists.vi_sensitive, config.topic_groups)?;
		let spam_filter = SpamFilter::new(config.hide_links, config.max_message_chars);
		let policy = Policy::new(config.clone());

		let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
		guard.config = config;
		guard.lists = lists;
		guard.keyword_filter = keyword_filter;
		guard.topic_filter = topic_filter;
		guard.spam_filter = spam_filter;
		guard.policy = policy;
		Ok(())
	}

	/// Hot-reloads only [`ModerationConfig`], keeping the current lists.
	///
	/// # Errors
	/// Returns [`RuleParseError`] if recompiling filters with the updated toggles fails.
	pub fn update_config(&self, config: ModerationConfig) -> Result<(), RuleParseError> {
		let lists = self.lists();
		self.reload(config, lists)
	}

	/// Hot-reloads only [`ModerationLists`], keeping the current configuration.
	///
	/// # Errors
	/// Returns [`RuleParseError`] if the updated lists fail to parse.
	pub fn update_lists(&self, lists: ModerationLists) -> Result<(), RuleParseError> {
		let config = self.config();
		self.reload(config, lists)
	}

	/// Returns a snapshot of the active [`ModerationConfig`].
	#[must_use]
	pub fn config(&self) -> ModerationConfig {
		self.state.read().unwrap_or_else(PoisonError::into_inner).config.clone()
	}

	/// Returns a snapshot of the active [`ModerationLists`].
	#[must_use]
	pub fn lists(&self) -> ModerationLists {
		self.state.read().unwrap_or_else(PoisonError::into_inner).lists.clone()
	}

	/// Returns the shared [`BlockedUsers`] registry.
	#[must_use]
	pub const fn blocked_users(&self) -> &Arc<BlockedUsers> { &self.blocked_users }

	/// Explicitly blocks `channel_id`.
	pub fn block_user(&self, channel_id: ChannelId) -> bool { self.blocked_users.block(channel_id) }

	/// Unblocks `channel_id` from both explicit and session auto-block sets.
	pub fn unblock_user(&self, channel_id: &ChannelId) -> bool {
		self.blocked_users.unblock(channel_id)
	}

	/// Clears per-session auto-block counters and session blocks while preserving explicit blocks.
	pub fn clear_session(&self) { self.blocked_users.clear_session(); }

	/// Returns whether an asynchronous ML toxicity worker is attached.
	#[must_use]
	pub const fn has_ml_worker(&self) -> bool { self.worker.is_some() }

	/// Returns the number of comments whose ML scoring was skipped due to queue saturation.
	#[must_use]
	pub fn degraded_ml_count(&self) -> u64 {
		self.worker.as_ref().map_or(0, BatchWorker::degraded_ml_count)
	}

	/// Cancels the ML worker immediately without waiting for any active batch.
	pub fn stop_ml(&self) {
		if let Some(worker) = &self.worker {
			worker.stop();
		}
	}

	/// Cancels the ML worker and awaits completion of any active in-flight batch.
	pub async fn shutdown_ml(&self) {
		if let Some(worker) = &self.worker {
			worker.shutdown().await;
		}
	}

	/// Moderates `event` synchronously, attaches any resulting [`ModerationVerdict`],
	/// updates session auto-block counters, and enqueues eligible events for async ML scoring.
	pub fn moderate_event(&self, event: &mut ChatEvent) -> Option<ModerationVerdict> {
		let author = event.author()?.clone();
		let plain_text = event.plain_text().unwrap_or_default();
		let is_paid = event.is_paid();
		let message_id = event.message_id().cloned();

		let normalized = NormalizedText::new(&plain_text);
		let mut findings = Findings::default();
		self.blocked_users.check(&normalized, &author, &mut findings);

		let (verdict, ml_enabled, auto_block_threshold, allowlisted_for_ml, audit, custom_pattern) = {
			let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
			if !guard.config.enabled {
				return None;
			}
			guard.keyword_filter.check(&normalized, &author, &mut findings);
			guard.topic_filter.check(&normalized, &author, &mut findings);
			guard.spam_filter.check(&normalized, &author, &mut findings);
			for extra in &guard.extra_filters {
				extra.check(&normalized, &author, &mut findings);
			}
			let allowlisted = !findings.has_profanity()
				&& !findings.has_sensitive()
				&& !findings.has_spam()
				&& guard.keyword_filter.is_allowlisted_message(&normalized);
			let verdict = guard.policy.evaluate(&findings, is_paid);
			let custom_pattern = if guard.audit.is_some() && guard.config.enable_denylist {
				findings
					.keyword_hits
					.iter()
					.find(|hit| {
						guard.lists.custom_rules.iter().any(|rule| {
							rule.pattern == hit.pattern && rule.mode == hit.mode && rule.action == hit.action
						})
					})
					.map(|hit| hit.pattern.clone())
			} else {
				None
			};
			(
				verdict,
				guard.config.ml_enabled,
				guard.config.auto_block_sensitive_threshold,
				allowlisted,
				guard.audit.clone(),
				custom_pattern,
			)
		};

		if let Some(ref v) = verdict {
			event.set_moderation(v.clone());
			let auto_blocked = is_hidden_sensitive(v)
				&& author.channel_id.as_ref().is_some_and(|id| {
					self.blocked_users.record_auto_block_transition(id, auto_block_threshold)
				});
			if let (Some(id), Some(audit)) = (&message_id, audit)
				&& matches!(v.action, ModerationAction::Hide | ModerationAction::Mask)
			{
				audit(ModerationAudit {
					message_id: id,
					author: &author,
					text: &plain_text,
					verdict: v,
					auto_blocked,
					custom_pattern: custom_pattern.as_deref(),
				});
			}
		}

		if ml_enabled
			&& !allowlisted_for_ml
			&& let Some(worker) = &self.worker
			&& let Some(id) = message_id
			&& !plain_text.trim().is_empty()
			&& should_score_with_ml(verdict.as_ref(), is_paid)
		{
			worker.try_enqueue(ScoringJob {
				message_id: id,
				author,
				text: plain_text,
				is_paid,
				sync_findings: findings,
				sync_verdict: verdict.clone(),
				custom_pattern,
			});
		}

		verdict
	}

	/// Evaluates arbitrary text synchronously without mutating session counters,
	/// intended for the Settings "Thử câu" preview box.
	#[must_use]
	pub fn test_text(&self, text: &str) -> ModerationTestResult {
		let anonymous = Author {
			name:       String::new(),
			channel_id: None,
			avatar:     None,
			roles:      Roles::default(),
			member:     None,
		};
		self.test_text_detailed(text, &anonymous, false, None)
	}

	/// Evaluates arbitrary text with an explicit author, paid flag, and optional toxicity score
	/// without mutating session state.
	#[must_use]
	pub fn test_text_detailed(
		&self,
		text: &str,
		author: &Author,
		is_paid: bool,
		toxicity: Option<f32>,
	) -> ModerationTestResult {
		let normalized = NormalizedText::new(text);
		let mut findings =
			Findings { toxicity: toxicity.map(ToxicityScore::new), ..Findings::default() };
		self.blocked_users.check(&normalized, author, &mut findings);

		let verdict = {
			let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
			if guard.config.enabled {
				guard.keyword_filter.check(&normalized, author, &mut findings);
				guard.topic_filter.check(&normalized, author, &mut findings);
				guard.spam_filter.check(&normalized, author, &mut findings);
				for extra in &guard.extra_filters {
					extra.check(&normalized, author, &mut findings);
				}
				if !findings.has_profanity()
					&& !findings.has_sensitive()
					&& !findings.has_spam()
					&& guard.keyword_filter.is_allowlisted_message(&normalized)
				{
					findings.toxicity = None;
				}
				guard.policy.evaluate(&findings, is_paid)
			} else {
				None
			}
		};

		ModerationTestResult {
			verdict,
			findings,
			normalized_exact: normalized.exact().to_owned(),
			normalized_folded: normalized.folded().to_owned(),
			normalized_squashed: normalized.squashed().to_owned(),
		}
	}
}

const fn is_hidden_sensitive(verdict: &ModerationVerdict) -> bool {
	matches!(verdict.reason, ModerationReason::Sensitive { .. })
		&& matches!(verdict.action, ModerationAction::Hide | ModerationAction::Mask)
}

const fn should_score_with_ml(verdict: Option<&ModerationVerdict>, is_paid: bool) -> bool {
	match verdict {
		None => true,
		Some(v) => match v.reason {
			ModerationReason::BlockedUser | ModerationReason::Spam { .. } => false,
			ModerationReason::Profanity => !is_paid && !matches!(v.action, ModerationAction::Hide),
			ModerationReason::Sensitive { insult, .. } => !insult,
			ModerationReason::Toxicity => !matches!(v.action, ModerationAction::Hide),
		},
	}
}

async fn run_worker_loop<S: ToxicityScorer>(
	mut rx: mpsc::Receiver<ScoringJob>,
	scorer: Arc<S>,
	state: Arc<RwLock<CompiledState>>,
	blocked_users: Arc<BlockedUsers>,
	event_tx: mpsc::Sender<ChatEvent>,
	cancel: CancellationToken,
) {
	let mut batch: Vec<ScoringJob> = Vec::with_capacity(BatchWorker::<S>::MAX_BATCH_SIZE);

	loop {
		batch.clear();
		let first = tokio::select! {
			biased;
			() = cancel.cancelled() => break,
			item = rx.recv() => item,
		};
		let Some(job) = first else {
			break;
		};
		batch.push(job);

		let deadline = tokio::time::Instant::now() + BatchWorker::<S>::MAX_BATCH_WAIT;
		while batch.len() < BatchWorker::<S>::MAX_BATCH_SIZE {
			let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
			if remaining.is_zero() {
				break;
			}
			tokio::select! {
				biased;
				() = cancel.cancelled() => return,
				() = tokio::time::sleep(remaining) => break,
				item = rx.recv() => {
					if let Some(next) = item {
						batch.push(next);
					} else {
						break;
					}
				}
			}
		}

		if cancel.is_cancelled() {
			break;
		}

		let texts: Vec<String> = batch.iter().map(|job| job.text.clone()).collect();
		let scorer_ref = Arc::clone(&scorer);
		let batch_result = tokio::task::spawn_blocking(move || {
			let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
			scorer_ref.score_batch(&refs)
		})
		.await;

		if cancel.is_cancelled() {
			break;
		}

		let probabilities = match batch_result {
			Ok(Ok(values)) => values,
			Ok(Err(err)) => {
				tracing::warn!(error = %err, "toxicity scorer failed for batch");
				continue;
			}
			Err(join_err) => {
				tracing::warn!(error = %join_err, "toxicity worker blocking task failed");
				continue;
			}
		};

		let (policy, threshold, audit) = {
			let guard = state.read().unwrap_or_else(PoisonError::into_inner);
			(guard.policy.clone(), guard.config.auto_block_sensitive_threshold, guard.audit.clone())
		};

		for (mut job, raw_score) in batch.drain(..).zip(probabilities) {
			if cancel.is_cancelled() {
				return;
			}
			if let Some(verdict) = evaluate_scoring_job(
				&mut job,
				raw_score,
				&policy,
				&blocked_users,
				threshold,
				audit.as_ref(),
			) {
				tokio::select! {
					biased;
					() = cancel.cancelled() => return,
					sent = event_tx.send(ChatEvent::Moderated { id: job.message_id, verdict }) => {
						if sent.is_err() {
							return;
						}
					}
				}
			}
		}
	}
}

fn evaluate_scoring_job(
	job: &mut ScoringJob,
	raw_score: f32,
	policy: &Policy,
	blocked_users: &BlockedUsers,
	threshold: u32,
	audit: Option<&AuditObserver>,
) -> Option<ModerationVerdict> {
	let score = ToxicityScore::new(raw_score);
	let mut findings = std::mem::take(&mut job.sync_findings);
	findings.toxicity = Some(score);
	let evaluated = policy.evaluate(&findings, job.is_paid);
	let was_hidden_sensitive = job.sync_verdict.as_ref().is_some_and(is_hidden_sensitive);
	let auto_blocked = !was_hidden_sensitive
		&& evaluated.as_ref().is_some_and(is_hidden_sensitive)
		&& job
			.author
			.channel_id
			.as_ref()
			.is_some_and(|id| blocked_users.record_auto_block_transition(id, threshold));
	let outgoing = match evaluated {
		Some(verdict) => (job.sync_verdict.as_ref() != Some(&verdict)).then_some(verdict),
		None => job.sync_verdict.is_none().then_some(ModerationVerdict {
			action: ModerationAction::Allow,
			reason: ModerationReason::Toxicity,
			spans:  Vec::new(),
			score:  Some(score),
		}),
	};
	if let (Some(audit), Some(verdict)) = (audit, &outgoing)
		&& matches!(verdict.action, ModerationAction::Hide | ModerationAction::Mask)
	{
		audit(ModerationAudit {
			message_id: &job.message_id,
			author: &job.author,
			text: &job.text,
			verdict,
			auto_blocked,
			custom_pattern: job.custom_pattern.as_deref(),
		});
	}
	outgoing
}
