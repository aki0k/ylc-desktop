use std::{pin::Pin, sync::Arc, task::{Context, Poll}, time::Duration};

use futures::Stream;
use serde_json::json;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast::error::RecvError, mpsc};
use tokio_util::sync::CancellationToken;

use crate::{application::{ChatStore, StreamSubscription}, domain::{ApiError, ResyncPayload, SequencedEvent, SessionSnapshot, StreamTopic, SubscribeOptions, SubscribeResult, TtsCue}};

const CLIENT_BUFFER_CAPACITY: usize = 256;

/// Framework-agnostic frame emitted by [`EventStream`] for SSE delivery.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StreamMessage {
	/// Current session status snapshot (`event: status`).
	Status(SessionSnapshot),
	/// Sequenced chat event envelope (`event: chat`, `id: <seq>`).
	Chat(SequencedEvent),
	/// Retained chat event sent as part of snapshot or reconnect replay.
	Replay(SequencedEvent),
	/// Ephemeral text-to-speech playback trigger (`event: tts`).
	Tts(TtsCue),
	/// Replay bounds notification after broadcast lag (`event: resync`).
	Resync(ResyncPayload),
}

/// RAII guard tying an active SSE subscriber permit and metric gauge to the response body stream.
pub struct SsePermitGuard<C: ChatStore + ?Sized> {
	store:   Arc<C>,
	_permit: OwnedSemaphorePermit,
}

impl<C: ChatStore + ?Sized> Drop for SsePermitGuard<C> {
	fn drop(&mut self) { self.store.adjust_active_sse(-1); }
}

/// Bounded per-client live stream holding its concurrency permit until dropped.
///
/// Dropping this stream immediately releases the SSE permit and closes the internal channel so
/// the background fan-out pump exits without leaking tasks.
pub struct EventStream<C: ChatStore + ?Sized> {
	rx:      mpsc::Receiver<StreamMessage>,
	_permit: SsePermitGuard<C>,
}

impl<C: ChatStore + ?Sized> Stream for EventStream<C> {
	type Item = StreamMessage;

	fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
		self.rx.poll_recv(cx)
	}
}

/// Application service managing bounded SSE subscriptions, snapshot handoff, dedup, and lag resync.
pub struct StreamService<C: ChatStore + ?Sized> {
	store:         Arc<C>,
	permits:       Arc<Semaphore>,
	write_timeout: Duration,
}

impl<C: ChatStore + ?Sized> Clone for StreamService<C> {
	fn clone(&self) -> Self {
		Self {
			store:         Arc::clone(&self.store),
			permits:       Arc::clone(&self.permits),
			write_timeout: self.write_timeout,
		}
	}
}

impl<C: ChatStore + ?Sized> StreamService<C> {
	/// Creates a stream service capped at `max_clients` concurrent subscribers (clamped to
	/// `1..=Semaphore::MAX_PERMITS`) and `write_timeout` delivery deadline per buffered frame.
	#[must_use]
	pub fn new(store: Arc<C>, max_clients: usize, write_timeout: Duration) -> Self {
		let permits = max_clients.clamp(1, Semaphore::MAX_PERMITS);
		Self { store, permits: Arc::new(Semaphore::new(permits)), write_timeout }
	}

	pub(crate) const fn write_timeout(&self) -> Duration { self.write_timeout }

	/// Acquires an SSE permit, subscribes before taking the bounded snapshot, and starts streaming.
	///
	/// Cancelling `shutdown` terminates all open streams cleanly during server shutdown.
	///
	/// # Errors
	///
	/// Returns `503 Service Unavailable` (`server.busy`) when all SSE subscriber slots are occupied.
	pub fn open_stream(&self, shutdown: CancellationToken) -> Result<EventStream<C>, ApiError> {
		self.open_stream_with(shutdown, SubscribeOptions::default()).map(|(stream, _)| stream)
	}

	pub(crate) fn open_stream_with(
		&self,
		shutdown: CancellationToken,
		opts: SubscribeOptions,
	) -> Result<(EventStream<C>, SubscribeResult), ApiError> {
		let permit = self
			.permits
			.clone()
			.try_acquire_owned()
			.map_err(|_| ApiError::busy("server.busy", json!({ "resource": "sse" })))?;
		self.store.adjust_active_sse(1);
		let guard = SsePermitGuard { store: Arc::clone(&self.store), _permit: permit };
		let (rx, result) = self.start_pump(shutdown, opts);
		Ok((EventStream { rx, _permit: guard }, result))
	}

	pub(crate) fn replace_subscription(
		&self,
		stream: &mut EventStream<C>,
		shutdown: CancellationToken,
		opts: SubscribeOptions,
	) -> SubscribeResult {
		let (rx, result) = self.start_pump(shutdown, opts);
		stream.rx = rx;
		result
	}

	fn start_pump(
		&self,
		shutdown: CancellationToken,
		opts: SubscribeOptions,
	) -> (mpsc::Receiver<StreamMessage>, SubscribeResult) {
		let subscription = self.store.subscribe_with(&opts);
		let result = SubscribeResult {
			session:        subscription.session.clone(),
			high_water_seq: subscription.high_water_seq,
			resumed:        subscription.resumed,
		};
		let (tx, rx) = mpsc::channel(CLIENT_BUFFER_CAPACITY);

		let store = Arc::clone(&self.store);
		let write_timeout = self.write_timeout;
		tokio::spawn(async move {
			Self::pump_client(store, subscription, tx, write_timeout, shutdown, &opts.topics).await;
		});

		(rx, result)
	}

	async fn pump_client(
		store: Arc<C>,
		mut sub: StreamSubscription,
		tx: mpsc::Sender<StreamMessage>,
		write_timeout: Duration,
		shutdown: CancellationToken,
		topics: &[StreamTopic],
	) {
		let status_enabled = topics.contains(&StreamTopic::Status);
		let chat_enabled = topics.contains(&StreamTopic::Chat);
		if status_enabled
			&& !Self::send_frame(&tx, StreamMessage::Status(sub.status), write_timeout, &shutdown).await
		{
			return;
		}
		for event in sub.snapshot_events.into_iter().filter(|_| chat_enabled) {
			if !Self::send_frame(&tx, StreamMessage::Replay(event), write_timeout, &shutdown).await {
				return;
			}
		}

		let mut current_session = sub.session;
		let mut last_seq = sub.high_water_seq;
		let mut status_open = true;
		let mut tts_open = topics.contains(&StreamTopic::Tts);

		loop {
			tokio::select! {
				biased;
				() = shutdown.cancelled() => break,
				() = tx.closed() => break,
				status_res = sub.status_rx.recv(), if status_open => {
					match status_res {
						Ok(snapshot) => {
							if snapshot.session != current_session {
								current_session = snapshot.session.clone();
								last_seq = 0;
							}
							if status_enabled && !Self::send_frame(&tx, StreamMessage::Status(snapshot), write_timeout, &shutdown).await {
								break;
							}
						}
						Err(RecvError::Lagged(_)) => {
							let snapshot = store.snapshot();
							if snapshot.session != current_session {
								current_session = snapshot.session.clone();
								last_seq = 0;
							}
							if status_enabled && !Self::send_frame(&tx, StreamMessage::Status(snapshot), write_timeout, &shutdown).await {
								break;
							}
						}
						Err(RecvError::Closed) => status_open = false,
					}
				}
				tts_res = sub.tts_rx.recv(), if tts_open => {
					match tts_res {
						Ok(cue) => {
							if cue.session == current_session
								&& !Self::send_frame(&tx, StreamMessage::Tts(cue), write_timeout, &shutdown).await
							{
								break;
							}
						}
						Err(RecvError::Lagged(_)) => {}
						Err(RecvError::Closed) => tts_open = false,
					}
				}
				chat_res = sub.chat_rx.recv(), if chat_enabled => {
					match chat_res {
						Ok(envelope) => {
							if envelope.session == current_session && envelope.seq <= last_seq {
								continue;
							}
							if envelope.session != current_session {
								continue;
							}
							last_seq = envelope.seq;
							if !Self::send_frame(&tx, StreamMessage::Chat(envelope), write_timeout, &shutdown).await {
								break;
							}
						}
						Err(RecvError::Lagged(skipped)) => {
							store.record_subscriber_lag(skipped);
							let resync = store.resync_payload();
							if resync.session != current_session {
								current_session = resync.session.clone();
								last_seq = 0;
							}
							if !Self::send_frame(&tx, StreamMessage::Resync(resync), write_timeout, &shutdown).await {
								break;
							}
						}
						Err(RecvError::Closed) => break,
					}
				}
			}
		}
	}

	async fn send_frame(
		tx: &mpsc::Sender<StreamMessage>,
		msg: StreamMessage,
		write_timeout: Duration,
		shutdown: &CancellationToken,
	) -> bool {
		tokio::select! {
			biased;
			() = shutdown.cancelled() => false,
			result = tokio::time::timeout(write_timeout, tx.send(msg)) => {
				if result.is_err() {
					tracing::debug!("Closing stalled SSE subscriber after write deadline");
					false
				} else {
					matches!(result, Ok(Ok(())))
				}
			}
		}
	}
}
