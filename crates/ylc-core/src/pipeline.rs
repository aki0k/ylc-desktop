use std::{collections::{HashSet, VecDeque}, future::Future, hash::{DefaultHasher, Hash, Hasher}, io::{self, Write}};

use tokio_util::sync::CancellationToken;

use crate::{CaptureIssue, ChatEvent, ChatSource, EventSink, MessageId, RetryPolicy, SessionInput, SessionState, SourceFailure};

/// Owns one source and drives it until cancellation, failure, or the end of chat.
pub struct ChatPipeline<S, K, R>
where
	S: ChatSource,
	K: EventSink,
	R: RetryPolicy,
{
	source: S,
	sink:   K,
	retry:  R,
	state:  SessionState,
	recent: RecentEvents,
}

/// Configures the source, event sink, pacing policy, and deduplication window.
pub struct ChatPipelineBuilder<S, K, R> {
	source:   Option<S>,
	sink:     Option<K>,
	retry:    Option<R>,
	capacity: usize,
}

impl<S, K, R> ChatPipelineBuilder<S, K, R>
where
	S: ChatSource,
	K: EventSink,
	R: RetryPolicy,
{
	/// Attaches the source instance this pipeline will own.
	#[must_use]
	pub fn source(mut self, source: S) -> Self {
		self.source = Some(source);
		self
	}

	/// Attaches the sink that receives status, events, and diagnostics.
	#[must_use]
	pub fn sink(mut self, sink: K) -> Self {
		self.sink = Some(sink);
		self
	}

	/// Attaches the policy for healthy polls and transient failures.
	#[must_use]
	pub fn retry_policy(mut self, retry: R) -> Self {
		self.retry = Some(retry);
		self
	}

	/// Sets the deduplication window. The default and maximum are 4,096 keys.
	#[must_use]
	pub fn dedup_capacity(mut self, capacity: usize) -> Self {
		self.capacity = capacity.min(4_096);
		self
	}

	/// Returns `None` until a source, sink, and retry policy have been supplied.
	#[must_use]
	pub fn build(self) -> Option<ChatPipeline<S, K, R>> {
		Some(ChatPipeline {
			source: self.source?,
			sink:   self.sink?,
			retry:  self.retry?,
			state:  SessionState::Idle,
			recent: RecentEvents {
				capacity: self.capacity,
				keys:     HashSet::new(),
				order:    VecDeque::new(),
			},
		})
	}
}

impl<S, K, R> ChatPipeline<S, K, R>
where
	S: ChatSource,
	K: EventSink,
	R: RetryPolicy,
{
	/// Creates a builder. Supply a source, sink, and retry policy before building.
	///
	/// ```
	/// # use std::{future, io};
	/// use ylc_core::{ChatEvent, ChatPipeline, ChatSource, EventSink, ExponentialBackoff};
	/// # use ylc_core::{Batch, StreamInfo};
	/// # struct Source;
	/// # impl ChatSource for Source {
	/// #     type Error = io::Error;
	/// #     fn connect(&mut self) -> impl Future<Output = Result<StreamInfo, Self::Error>> {
	/// #         future::pending()
	/// #     }
	/// #     fn next_batch(&mut self) -> impl Future<Output = Result<Batch, Self::Error>> {
	/// #         future::pending()
	/// #     }
	/// # }
	/// struct Console;
	/// impl EventSink for Console {
	///     fn publish(&self, event: ChatEvent) {
	///         println!("{event:?}");
	///     }
	/// }
	/// # let source = Source;
	/// let pipeline = ChatPipeline::builder()
	///     .source(source)
	///     .sink(Console)
	///     .retry_policy(ExponentialBackoff)
	///     .build();
	/// assert!(pipeline.is_some());
	/// ```
	#[must_use]
	pub fn builder() -> ChatPipelineBuilder<S, K, R> {
		ChatPipelineBuilder { source: None, sink: None, retry: None, capacity: 4_096 }
	}

	/// Runs this session in the caller's Tokio task and returns the final status.
	///
	/// Cancellation interrupts requests and waits and stops further batch delivery.
	/// The pipeline holds one batch at a time and keeps a session-local, bounded
	/// deduplication window across reconnects. The sink must return promptly.
	///
	/// # Panics
	///
	/// Panics if run without a Tokio runtime with time enabled.
	pub async fn run(mut self, cancel: CancellationToken) -> SessionState {
		self.transition(SessionInput::Start);
		let mut attempts = 0_u32;
		let mut info = None;
		loop {
			let result = if info.is_none() {
				match Self::until_cancelled(&cancel, self.source.connect()).await {
					Some(Ok(connected)) => {
						self.transition(SessionInput::Connected(connected.clone()));
						info = Some(connected);
						continue;
					}
					Some(Err(error)) => error,
					None => break,
				}
			} else {
				match Self::until_cancelled(&cancel, self.source.next_batch()).await {
					Some(Ok(batch)) => {
						if matches!(self.state, SessionState::Reconnecting { .. })
							&& let Some(connected) = &info
						{
							self.transition(SessionInput::Connected(connected.clone()));
						}
						attempts = 0;
						for issue in self.source.take_capture_issues() {
							if cancel.is_cancelled() {
								break;
							}
							self.sink.capture_issue(issue);
						}
						self.publish_batch(batch.events, &cancel);
						if Self::until_cancelled(
							&cancel,
							tokio::time::sleep(self.retry.poll_delay(batch.retry_after)),
						)
						.await
						.is_none()
						{
							break;
						}
						continue;
					}
					Some(Err(error)) => error,
					None => break,
				}
			};

			let failure = self.source.classify_error(&result);
			if failure != SourceFailure::Ended {
				let possible_gap = failure == SourceFailure::CaptureGap;
				self.sink.capture_issue(CaptureIssue::UpstreamError { possible_gap });
				tracing::debug!(possible_gap, "Chat source reported an error");
			}
			match failure {
				SourceFailure::Ended => break,
				SourceFailure::Failed(reason) => {
					self.transition(SessionInput::Fail(reason));
					return self.state;
				}
				SourceFailure::Retry | SourceFailure::CaptureGap => {
					attempts = attempts.saturating_add(1);
					let Some(delay) = self.retry.next_delay(attempts) else {
						self.transition(SessionInput::Fail("source.retry_exhausted"));
						return self.state;
					};
					self.transition(SessionInput::Retry(attempts));
					if Self::until_cancelled(&cancel, tokio::time::sleep(delay)).await.is_none() {
						break;
					}
				}
			}
		}
		self.transition(SessionInput::End);
		self.state
	}

	fn publish_batch(&mut self, events: Vec<ChatEvent>, cancel: &CancellationToken) {
		let mut events = events.into_iter().peekable();
		while !cancel.is_cancelled() {
			let Some(event) = events.next() else {
				break;
			};
			if !self.fits_payload_limit(&event) {
				continue;
			}
			if let ChatEvent::Removed { id } = &event
				&& events.peek().is_some_and(|next| {
					!matches!(next, ChatEvent::Removed { .. }) && next.message_id() == Some(id)
				})
				&& let Some(replacement) = events.next()
			{
				if self.fits_payload_limit(&replacement) {
					if self.recent.accept_replacement(id, &replacement) {
						self.sink.publish(event);
						if !cancel.is_cancelled() {
							self.sink.publish(replacement);
						}
					}
				} else if self.recent.accept(&event) {
					self.sink.publish(event);
				}
			} else if self.recent.accept(&event) {
				self.sink.publish(event);
			}
		}
	}

	fn fits_payload_limit(&self, event: &ChatEvent) -> bool {
		if serde_json::to_writer(PayloadLimit(ChatEvent::MAX_ENCODED_BYTES), event).is_ok() {
			return true;
		}
		self.sink.capture_issue(CaptureIssue::RejectedEvent);
		tracing::warn!(limit = ChatEvent::MAX_ENCODED_BYTES, "Rejected oversized chat event");
		false
	}

	async fn until_cancelled<F>(cancel: &CancellationToken, future: F) -> Option<F::Output>
	where
		F: Future,
	{
		tokio::select! {
				biased;
				() = cancel.cancelled() => None,
				result = future => Some(result),
		}
	}

	fn transition(&mut self, input: SessionInput) {
		self.state = std::mem::take(&mut self.state).transition(input);
		self.sink.publish(ChatEvent::Status(self.state.clone()));
	}
}

#[derive(Clone, Eq, Hash, PartialEq)]
enum EventKey {
	Item(MessageId),
	Removal(MessageId),
	Replacement(MessageId, u64),
}

struct RecentEvents {
	capacity: usize,
	keys:     HashSet<EventKey>,
	order:    VecDeque<EventKey>,
}

impl RecentEvents {
	fn accept(&mut self, event: &ChatEvent) -> bool {
		if matches!(event, ChatEvent::Moderated { .. }) {
			return true;
		}
		let Some(id) = event.message_id() else {
			return true;
		};
		let removal = EventKey::Removal(id.clone());
		let key = if matches!(event, ChatEvent::Removed { .. }) {
			removal
		} else {
			if self.keys.contains(&removal) {
				return false;
			}
			EventKey::Item(id.clone())
		};
		self.insert(key)
	}

	fn accept_replacement(&mut self, id: &MessageId, event: &ChatEvent) -> bool {
		if self.keys.contains(&EventKey::Removal(id.clone())) {
			return false;
		}
		let mut hasher = DefaultHasher::new();
		event.hash(&mut hasher);
		self.insert(EventKey::Replacement(id.clone(), hasher.finish()))
	}

	fn insert(&mut self, key: EventKey) -> bool {
		if !self.keys.insert(key.clone()) {
			return false;
		}

		self.order.push_back(key);
		if self.order.len() > self.capacity
			&& let Some(oldest) = self.order.pop_front()
		{
			self.keys.remove(&oldest);
		}
		true
	}
}

// Count serialized bytes and stop at the limit without allocating a JSON buffer.
struct PayloadLimit(usize);

impl Write for PayloadLimit {
	fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
		self.0 = self.0.checked_sub(bytes.len()).ok_or(io::ErrorKind::FileTooLarge)?;
		Ok(bytes.len())
	}

	fn flush(&mut self) -> io::Result<()> { Ok(()) }
}
