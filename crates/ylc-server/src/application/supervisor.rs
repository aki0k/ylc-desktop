use std::{sync::{Arc, atomic::{AtomicBool, Ordering}}, time::Duration};

use thiserror::Error;
use tokio::{sync::Mutex, task::JoinHandle, time::Instant};
use tokio_util::sync::CancellationToken;
use ylc_core::{CaptureIssue, ChatEvent, ChatPipeline, ChatSource, EventSink, RetryPolicy, SessionState};

use crate::{application::ChatStore, domain::{SessionId, TtsCue}};

/// Errors returned by [`SessionSupervisor`] lifecycle operations.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum SupervisorError {
	/// A capture session is already active; callers must stop it before starting another.
	#[error("capture session {0} is already running")]
	AlreadyRunning(SessionId),
	/// The supervisor is shutting down and rejects all further starts.
	#[error("session supervisor is shutting down")]
	ShuttingDown,
	/// A previous stop is still waiting for a cooperative blocking task to finish.
	#[error("previous session is still stopping")]
	Stopping,
	/// Stopping exceeded the grace period while waiting for a cooperative blocking worker.
	#[error("stopping session timed out waiting for blocking work to finish")]
	StopTimeout,
}

/// [`EventSink`] adapter stamping every publication and diagnostic with one [`SessionId`].
///
/// Any event, capture issue, or TTS cue emitted after the session begins stopping or is replaced
/// by a newer session is discarded by the backing [`ChatStore`].
pub struct SessionScopedSink<C: ChatStore + ?Sized> {
	store:   Arc<C>,
	session: SessionId,
}

impl<C: ChatStore + ?Sized> Clone for SessionScopedSink<C> {
	fn clone(&self) -> Self { Self { store: Arc::clone(&self.store), session: self.session.clone() } }
}

impl<C: ChatStore + ?Sized> SessionScopedSink<C> {
	/// Wraps `store` so all publications carry `session`.
	#[must_use]
	pub const fn new(store: Arc<C>, session: SessionId) -> Self { Self { store, session } }

	/// Returns the session identifier bound to this sink.
	#[must_use]
	pub const fn session_id(&self) -> &SessionId { &self.session }

	/// Publishes an ephemeral TTS cue scoped to this session.
	pub fn publish_tts(&self, cue: TtsCue) { self.store.publish_tts_for_session(&self.session, cue); }
}

impl<C: ChatStore + ?Sized> EventSink for SessionScopedSink<C> {
	fn publish(&self, event: ChatEvent) { self.store.publish_for_session(&self.session, event); }

	fn capture_issue(&self, issue: CaptureIssue) {
		self.store.capture_issue_for_session(&self.session, issue);
	}
}

/// Context passed to a custom session spawner in [`SessionSupervisor::start_with`].
pub struct SessionContext<C: ChatStore + ?Sized> {
	/// Newly installed capture session identifier.
	pub session: SessionId,
	/// Session-scoped cancellation token cancelled on stop, shutdown, or natural pipeline exit.
	pub cancel:  CancellationToken,
	/// Session-scoped event sink discarding stale publications automatically.
	pub sink:    SessionScopedSink<C>,
}

/// Owned task handles tracked and joined by [`SessionSupervisor`] for one capture session.
pub struct SessionHandles {
	/// Primary polling pipeline task returning its terminal [`SessionState`].
	pub pipeline:    JoinHandle<SessionState>,
	/// Additional cancellable async worker tasks (aborted after the stop grace period if needed).
	pub cancellable: Vec<JoinHandle<()>>,
	/// Cooperative blocking tasks that cannot be force-aborted and keep the app in `Stopping`
	/// until they exit.
	pub blocking:    Vec<JoinHandle<()>>,
}

impl SessionHandles {
	/// Wraps a single pipeline task with no auxiliary workers.
	#[must_use]
	pub const fn from_pipeline(pipeline: JoinHandle<SessionState>) -> Self {
		Self { pipeline, cancellable: Vec::new(), blocking: Vec::new() }
	}

	/// Registers an additional cancellable async worker task to join on session exit.
	#[must_use]
	pub fn with_cancellable(mut self, handle: JoinHandle<()>) -> Self {
		self.cancellable.push(handle);
		self
	}

	/// Registers a cooperative blocking task that must complete before starting a replacement session.
	#[must_use]
	pub fn with_blocking(mut self, handle: JoinHandle<()>) -> Self {
		self.blocking.push(handle);
		self
	}
}

struct ActiveSession {
	session:        SessionId,
	cancel:         CancellationToken,
	stop_requested: Arc<AtomicBool>,
	runner:         JoinHandle<()>,
	blocking:       Vec<JoinHandle<()>>,
}

struct DrainingBlocking {
	session:  SessionId,
	blocking: Vec<JoinHandle<()>>,
}

struct SupervisorState {
	active:   Option<ActiveSession>,
	draining: Option<DrainingBlocking>,
}

/// Serialized lifecycle supervisor owning at most one active capture session at a time.
///
/// - Concurrent `start` calls are serialized; while a session is running, subsequent starts return
///   [`SupervisorError::AlreadyRunning`] so at most one poller exists.
/// - Explicit `stop` stops admission immediately, cancels the session, awaits the pipeline and
///   cancellable workers within one shared `grace_period` (default `5s`) before aborting remaining
///   cancellable tasks, then awaits cooperative blocking tasks up to the same stop deadline.
///   Handles remain owned inside the supervisor until joined, so cancelling a `stop` future never
///   detaches workers or permits a replacement session before cleanup finishes.
/// - Natural `Ended` / `Failed` completion reaps workers and freezes the hub's replay clock so
///   readers can inspect the final window until explicit `stop`, the next `start`, or `shutdown`.
/// - `shutdown` rejects future starts, stops any active session, and joins all tracked tasks.
pub struct SessionSupervisor<C: ChatStore + ?Sized> {
	store:         Arc<C>,
	grace_period:  Duration,
	shutting_down: AtomicBool,
	state:         Mutex<SupervisorState>,
}

impl<C: ChatStore + ?Sized> SessionSupervisor<C> {
	/// Default cooperative shutdown grace period (`5s`) before aborting cancellable tasks.
	pub const DEFAULT_GRACE_PERIOD: Duration = Duration::from_secs(5);
	/// Maximum permitted cooperative shutdown grace period (`1h`) to prevent monotonic clock overflow.
	pub const MAX_GRACE_PERIOD: Duration = Duration::from_secs(3_600);

	/// Creates a supervisor backed by `store` using [`Self::DEFAULT_GRACE_PERIOD`].
	#[must_use]
	pub fn new(store: Arc<C>) -> Self { Self::with_grace_period(store, Self::DEFAULT_GRACE_PERIOD) }

	/// Creates a supervisor backed by `store` with a custom stop grace period
	/// (clamped to [`Self::MAX_GRACE_PERIOD`]).
	#[must_use]
	pub fn with_grace_period(store: Arc<C>, grace_period: Duration) -> Self {
		Self {
			store,
			grace_period: grace_period.min(Self::MAX_GRACE_PERIOD),
			shutting_down: AtomicBool::new(false),
			state: Mutex::new(SupervisorState { active: None, draining: None }),
		}
	}

	fn deadline_from_now(grace_period: Duration) -> Instant {
		let now = Instant::now();
		let capped = grace_period.min(Self::MAX_GRACE_PERIOD);
		now.checked_add(capped).or_else(|| now.checked_add(Self::DEFAULT_GRACE_PERIOD)).unwrap_or(now)
	}

	/// Returns whether [`Self::shutdown`] has been initiated.
	#[must_use]
	pub fn is_shutting_down(&self) -> bool { self.shutting_down.load(Ordering::Acquire) }

	/// Starts a standard [`ChatPipeline`] session for `source` and `retry`.
	///
	/// # Errors
	///
	/// Returns [`SupervisorError`] when a session is already running, still stopping, or shutting down.
	pub async fn start<S, R>(&self, source: S, retry: R) -> Result<SessionId, SupervisorError>
	where
		S: ChatSource,
		R: RetryPolicy,
	{
		self
			.start_with(move |ctx| {
				let cancel = ctx.cancel.child_token();
				let pipeline =
					ChatPipeline::builder().source(source).sink(ctx.sink).retry_policy(retry).build();
				let handle = tokio::spawn(async move {
					match pipeline {
						Some(pipeline) => pipeline.run(cancel).await,
						None => SessionState::Failed { reason: "pipeline.invalid" },
					}
				});
				SessionHandles::from_pipeline(handle)
			})
			.await
	}

	/// Starts a session using a custom task spawner that can attach auxiliary workers.
	///
	/// # Errors
	///
	/// Returns [`SupervisorError`] when a session is already running, still stopping, or shutting down.
	pub async fn start_with<F>(&self, spawn: F) -> Result<SessionId, SupervisorError>
	where
		F: FnOnce(SessionContext<C>) -> SessionHandles,
	{
		let mut guard = self.state.lock().await;
		if self.is_shutting_down() {
			return Err(SupervisorError::ShuttingDown);
		}
		self.try_reap_draining(&mut guard).await?;

		if let Some(active) = &guard.active {
			if active.stop_requested.load(Ordering::Acquire) {
				return Err(SupervisorError::Stopping);
			}
			if !active.runner.is_finished() {
				return Err(SupervisorError::AlreadyRunning(active.session.clone()));
			}
			// Reap naturally completed session cancel-safely before installing a replacement.
			let deadline = Self::deadline_from_now(self.grace_period);
			if let Some(active_mut) = guard.active.as_mut() {
				let _ = (&mut active_mut.runner).await;
			}
			if let Some(finished) = guard.active.take()
				&& !finished.blocking.is_empty()
			{
				self.store.begin_stop(&finished.session);
				guard.draining =
					Some(DrainingBlocking { session: finished.session, blocking: finished.blocking });
				if let Some(draining) = guard.draining.as_mut() {
					Self::join_blocking_in_place(&mut draining.blocking, deadline).await;
				}
				if guard.draining.as_ref().is_some_and(|d| d.blocking.is_empty()) {
					let _ = guard.draining.take();
				} else {
					return Err(SupervisorError::Stopping);
				}
			}
		}

		let session = SessionId::generate();
		let cancel = CancellationToken::new();
		let stop_requested = Arc::new(AtomicBool::new(false));

		self.store.start_session(session.clone());
		let ctx = SessionContext {
			session: session.clone(),
			cancel:  cancel.clone(),
			sink:    SessionScopedSink::new(Arc::clone(&self.store), session.clone()),
		};
		let handles = spawn(ctx);

		let runner = Self::spawn_runner(
			Arc::clone(&self.store),
			session.clone(),
			cancel.clone(),
			Arc::clone(&stop_requested),
			handles.pipeline,
			handles.cancellable,
			self.grace_period,
		);

		guard.active = Some(ActiveSession {
			session: session.clone(),
			cancel,
			stop_requested,
			runner,
			blocking: handles.blocking,
		});
		Ok(session)
	}

	/// Explicitly stops any active or naturally completed session, clears replay history, and
	/// transitions back to [`SessionState::Idle`].
	///
	/// # Errors
	///
	/// Returns [`SupervisorError::StopTimeout`] if a cooperative blocking task outlives the grace
	/// period; the server remains in `stopping` state until a subsequent stop reaps it.
	pub async fn stop(&self) -> Result<(), SupervisorError> {
		let mut guard = self.state.lock().await;
		self.stop_locked(&mut guard).await
	}

	/// Rejects all future [`Self::start`] calls, stops any active session, and joins all tasks.
	///
	/// # Errors
	///
	/// Returns [`SupervisorError::StopTimeout`] if a cooperative blocking task exceeds the grace period.
	pub async fn shutdown(&self) -> Result<(), SupervisorError> {
		self.shutting_down.store(true, Ordering::Release);
		let mut guard = self.state.lock().await;
		self.stop_locked(&mut guard).await
	}

	/// Returns the currently tracked session identifier, if one is active (and not yet reaped).
	pub async fn active_session(&self) -> Option<SessionId> {
		let guard = self.state.lock().await;
		guard.active.as_ref().filter(|active| !active.runner.is_finished()).map(|a| a.session.clone())
	}

	async fn stop_locked(&self, guard: &mut SupervisorState) -> Result<(), SupervisorError> {
		let deadline = Self::deadline_from_now(self.grace_period);

		// Drain any previously timed-out blocking handles in place so dropping this future never
		// detaches unfinished workers.
		if let Some(draining) = guard.draining.as_mut() {
			Self::join_blocking_in_place(&mut draining.blocking, deadline).await;
			if !draining.blocking.is_empty() {
				return Err(SupervisorError::StopTimeout);
			}
			if let Some(finished) = guard.draining.take() {
				self.store.complete_stop(&finished.session);
			}
		}

		// Keep `active` owned inside `guard.active` until its runner has fully exited.
		if let Some(active) = guard.active.as_mut() {
			active.stop_requested.store(true, Ordering::Release);
			self.store.begin_stop(&active.session);
			active.cancel.cancel();
			let _ = (&mut active.runner).await;
		} else {
			let current = self.store.snapshot().session;
			self.store.complete_stop(&current);
			return Ok(());
		}

		let Some(finished) = guard.active.take() else {
			return Ok(());
		};

		if !finished.blocking.is_empty() {
			guard.draining =
				Some(DrainingBlocking { session: finished.session, blocking: finished.blocking });
			if let Some(draining) = guard.draining.as_mut() {
				Self::join_blocking_in_place(&mut draining.blocking, deadline).await;
				if !draining.blocking.is_empty() {
					return Err(SupervisorError::StopTimeout);
				}
			}
			if let Some(done) = guard.draining.take() {
				self.store.complete_stop(&done.session);
			}
			return Ok(());
		}

		self.store.complete_stop(&finished.session);
		Ok(())
	}

	async fn try_reap_draining(&self, guard: &mut SupervisorState) -> Result<(), SupervisorError> {
		let Some(draining) = guard.draining.take() else {
			return Ok(());
		};
		let mut still_running = Vec::new();
		for handle in draining.blocking {
			if handle.is_finished() {
				let _ = handle.await;
			} else {
				still_running.push(handle);
			}
		}
		if still_running.is_empty() {
			self.store.complete_stop(&draining.session);
			Ok(())
		} else {
			guard.draining =
				Some(DrainingBlocking { session: draining.session, blocking: still_running });
			Err(SupervisorError::Stopping)
		}
	}

	fn spawn_runner(
		store: Arc<C>,
		session: SessionId,
		cancel: CancellationToken,
		stop_requested: Arc<AtomicBool>,
		mut pipeline: JoinHandle<SessionState>,
		cancellable: Vec<JoinHandle<()>>,
		grace_period: Duration,
	) -> JoinHandle<()> {
		tokio::spawn(async move {
			let _drop_guard = cancel.clone().drop_guard();

			let (final_state, deadline) = tokio::select! {
				result = &mut pipeline => (Self::unpack_pipeline_result(result), Self::deadline_from_now(grace_period)),
				() = cancel.cancelled() => {
					let deadline = Self::deadline_from_now(grace_period);
					let state = if let Ok(result) = tokio::time::timeout_at(deadline, &mut pipeline).await {
						Self::unpack_pipeline_result(result)
					} else {
						pipeline.abort();
						let _ = pipeline.await;
						SessionState::Ended
					};
					(state, deadline)
				}
			};

			// Signal all auxiliary workers to exit and share the same grace-period deadline.
			cancel.cancel();

			for mut worker in cancellable {
				if tokio::time::timeout_at(deadline, &mut worker).await.is_err() {
					worker.abort();
					let _ = worker.await;
				}
			}

			if !stop_requested.load(Ordering::Acquire) {
				let terminal = match final_state {
					SessionState::Failed { reason } => SessionState::Failed { reason },
					_ => SessionState::Ended,
				};
				store.freeze_session(&session, terminal);
			}
		})
	}

	fn unpack_pipeline_result(result: Result<SessionState, tokio::task::JoinError>) -> SessionState {
		match result {
			Ok(state) => state,
			Err(err) => {
				if err.is_cancelled() {
					SessionState::Ended
				} else {
					tracing::error!("Capture pipeline task panicked");
					SessionState::Failed { reason: "pipeline.panicked" }
				}
			}
		}
	}

	async fn join_blocking_in_place(handles: &mut Vec<JoinHandle<()>>, deadline: Instant) {
		let mut idx = 0;
		while idx < handles.len() {
			if tokio::time::timeout_at(deadline, &mut handles[idx]).await.is_ok() {
				drop(handles.remove(idx));
			} else {
				idx += 1;
			}
		}
	}
}
