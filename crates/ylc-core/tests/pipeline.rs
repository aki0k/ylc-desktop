//! Integration coverage for the public chat engine API.

use std::{collections::VecDeque, future, io, sync::{Arc, Mutex}, time::Duration};

use tokio_util::sync::CancellationToken;
use ylc_core::{Author, Batch, CaptureIssue, ChatEvent, ChatMessage, ChatPipeline, ChatSource, EventSink, ExponentialBackoff, FixedInterval, MessageId, MessagePart, RetryPolicy, Roles, SessionInput, SessionState, SourceFailure, StreamInfo, VideoId};

type ResultBatch = Result<Batch, io::Error>;

struct FixtureSource {
	info:    StreamInfo,
	batches: VecDeque<ResultBatch>,
}

impl ChatSource for FixtureSource {
	type Error = io::Error;

	fn connect(&mut self) -> impl Future<Output = Result<StreamInfo, Self::Error>> + Send {
		future::ready(Ok(self.info.clone()))
	}

	async fn next_batch(&mut self) -> ResultBatch {
		match self.batches.pop_front() {
			Some(result) => result,
			None => future::pending().await,
		}
	}

	fn classify_error(&self, error: &Self::Error) -> SourceFailure {
		match error.kind() {
			io::ErrorKind::UnexpectedEof => SourceFailure::Ended,
			io::ErrorKind::FileTooLarge => SourceFailure::CaptureGap,
			_ => SourceFailure::Retry,
		}
	}
}

#[derive(Clone, Default)]
struct Events(Arc<Mutex<Vec<ChatEvent>>>, Arc<Mutex<Vec<CaptureIssue>>>);

impl EventSink for Events {
	fn publish(&self, event: ChatEvent) { self.0.lock().unwrap().push(event); }

	fn capture_issue(&self, issue: CaptureIssue) { self.1.lock().unwrap().push(issue); }
}

fn info() -> StreamInfo { StreamInfo::new(VideoId::parse("abcdefghijk").unwrap()) }

fn message(id: &str, text: &str) -> ChatEvent {
	ChatEvent::Message(ChatMessage {
		id:         MessageId::parse(id).unwrap(),
		t:          None,
		author:     Author {
			name:       "@example".into(),
			channel_id: None,
			avatar:     None,
			roles:      Roles::default(),
			member:     None,
		},
		parts:      vec![MessagePart::Text { text: text.into() }],
		moderation: None,
	})
}

fn batch(events: Vec<ChatEvent>) -> Batch { Batch { events, retry_after: Duration::ZERO } }

#[tokio::test]
async fn resumes_after_a_transient_error_and_deduplicates_across_batches() {
	let first = message("first", "original");
	let changed = message("first", "updated");
	let second = message("second", "new");
	let changed_again = message("first", "updated again");
	let removed = ChatEvent::Removed { id: MessageId::parse("first").unwrap() };
	let batches = [
		Ok(batch(vec![first.clone()])),
		Err(io::ErrorKind::ConnectionReset.into()),
		Ok(batch(vec![first.clone(), removed.clone(), changed.clone(), second.clone()])),
		Ok(batch(vec![removed.clone(), changed.clone(), removed.clone(), changed_again.clone()])),
		Ok(batch(vec![removed.clone()])),
		Err(io::ErrorKind::UnexpectedEof.into()),
	];
	let sink = Events::default();
	let end = ChatPipeline::builder()
		.source(FixtureSource { info: info(), batches: batches.into() })
		.sink(sink.clone())
		.retry_policy(FixedInterval::new(Duration::ZERO, 2))
		.build()
		.unwrap()
		.run(CancellationToken::new())
		.await;

	assert_eq!(end, SessionState::Ended);
	assert_eq!(*sink.0.lock().unwrap(), [
		ChatEvent::Status(SessionState::Connecting),
		ChatEvent::Status(SessionState::Live { info: info() }),
		first,
		ChatEvent::Status(SessionState::Reconnecting { attempt: 1 }),
		ChatEvent::Status(SessionState::Live { info: info() }),
		removed.clone(),
		changed,
		second,
		removed.clone(),
		changed_again,
		removed,
		ChatEvent::Status(SessionState::Ended),
	]);
}

#[tokio::test]
async fn evicts_old_ids_from_the_deduplication_window() {
	let event = message("first", "old");
	let sink = Events::default();
	let batches = [
		Ok(batch(vec![event.clone(), message("second", "new"), event.clone()])),
		Err(io::ErrorKind::UnexpectedEof.into()),
	];
	ChatPipeline::builder()
		.source(FixtureSource { info: info(), batches: batches.into() })
		.sink(sink.clone())
		.retry_policy(FixedInterval::new(Duration::ZERO, 2))
		.dedup_capacity(1)
		.build()
		.unwrap()
		.run(CancellationToken::new())
		.await;

	assert_eq!(sink.0.lock().unwrap().iter().filter(|value| **value == event).count(), 2);
}

#[tokio::test]
async fn cancellation_interrupts_an_in_flight_poll() {
	let cancel = CancellationToken::new();
	let sink = Events::default();
	let task = tokio::spawn(
		ChatPipeline::builder()
			.source(FixtureSource { info: info(), batches: VecDeque::new() })
			.sink(sink.clone())
			.retry_policy(FixedInterval::default())
			.build()
			.unwrap()
			.run(cancel.clone()),
	);
	tokio::task::yield_now().await;
	cancel.cancel();
	assert_eq!(
		tokio::time::timeout(Duration::from_secs(1), task).await.unwrap().unwrap(),
		SessionState::Ended
	);
	assert!(sink.0.lock().unwrap().contains(&ChatEvent::Status(SessionState::Live { info: info() })));
}

#[tokio::test]
async fn publishes_a_terminal_reason_when_retries_are_exhausted() {
	let sink = Events::default();
	let end = ChatPipeline::builder()
		.source(FixtureSource {
			info:    info(),
			batches: [Err(io::ErrorKind::TimedOut.into())].into(),
		})
		.sink(sink.clone())
		.retry_policy(FixedInterval::new(Duration::ZERO, 0))
		.build()
		.unwrap()
		.run(CancellationToken::new())
		.await;
	assert_eq!(end, SessionState::Failed { reason: "source.retry_exhausted" });
	assert_eq!(sink.0.lock().unwrap().last(), Some(&ChatEvent::Status(end)));
}

#[test]
fn state_transitions_and_backoff_are_bounded() {
	let idle = SessionState::Idle;
	assert_eq!(idle.clone().transition(SessionInput::Connected(info())), SessionState::Idle);
	let connecting = idle.transition(SessionInput::Start);
	assert_eq!(connecting.clone().transition(SessionInput::Start), SessionState::Connecting);
	let ended = connecting.transition(SessionInput::End);
	assert_eq!(ended.transition(SessionInput::Start), SessionState::Ended);
	let mut retry = ExponentialBackoff;
	assert!(
		(Duration::from_millis(500)..=Duration::from_secs(1)).contains(&retry.next_delay(1).unwrap())
	);
	assert!(
		(Duration::from_secs(15)..=Duration::from_secs(30)).contains(&retry.next_delay(8).unwrap())
	);
	assert_eq!(retry.next_delay(9), None);
	let suggested = Duration::from_secs(8);
	assert_eq!(retry.poll_delay(suggested), suggested);
	assert_eq!(FixedInterval::default().poll_delay(suggested), Duration::from_secs(3));
}

#[tokio::test]
async fn rejects_oversized_events_before_dedup_and_reports_upstream_gaps_separately() {
	let nested_payload = "𐐀".repeat(ChatEvent::MAX_ENCODED_BYTES / 4);
	let accepted = message("same-id", "small");
	let batches = [
		Err(io::ErrorKind::FileTooLarge.into()),
		Ok(batch(vec![message("same-id", &nested_payload), accepted.clone()])),
		Err(io::ErrorKind::UnexpectedEof.into()),
	];
	let sink = Events::default();
	ChatPipeline::builder()
		.source(FixtureSource { info: info(), batches: batches.into() })
		.sink(sink.clone())
		.retry_policy(FixedInterval::new(Duration::ZERO, 2))
		.build()
		.unwrap()
		.run(CancellationToken::new())
		.await;

	assert_eq!(*sink.1.lock().unwrap(), [
		CaptureIssue::UpstreamError { possible_gap: true },
		CaptureIssue::RejectedEvent,
	]);
	assert_eq!(
		sink.0.lock().unwrap().iter().filter(|event| event.message_id().is_some()).collect::<Vec<_>>(),
		vec![&accepted]
	);
}

#[tokio::test]
async fn cancellation_interrupts_retry_sleep() {
	let cancel = CancellationToken::new();
	let sink = Events::default();
	let task = tokio::spawn(
		ChatPipeline::builder()
			.source(FixtureSource {
				info:    info(),
				batches: [Err(io::ErrorKind::TimedOut.into())].into(),
			})
			.sink(sink.clone())
			.retry_policy(FixedInterval::new(Duration::from_secs(30), 2))
			.build()
			.unwrap()
			.run(cancel.clone()),
	);
	tokio::task::yield_now().await;
	assert_eq!(
		sink.0.lock().unwrap().last(),
		Some(&ChatEvent::Status(SessionState::Reconnecting { attempt: 1 }))
	);
	cancel.cancel();
	assert_eq!(
		tokio::time::timeout(Duration::from_secs(1), task).await.unwrap().unwrap(),
		SessionState::Ended
	);
}

#[tokio::test]
async fn cancellation_stops_delivery_mid_batch() {
	struct CancellingSink(Events, CancellationToken);
	impl EventSink for CancellingSink {
		fn publish(&self, event: ChatEvent) {
			if event.message_id().is_some() {
				self.1.cancel();
			}
			self.0.publish(event);
		}
	}

	let cancel = CancellationToken::new();
	let sink = Events::default();
	let first = message("first", "one");
	let batches = [Ok(batch(vec![first.clone(), message("second", "two")]))];
	let end = ChatPipeline::builder()
		.source(FixtureSource { info: info(), batches: batches.into() })
		.sink(CancellingSink(sink.clone(), cancel.clone()))
		.retry_policy(FixedInterval::default())
		.build()
		.unwrap()
		.run(cancel)
		.await;

	assert_eq!(end, SessionState::Ended);
	assert_eq!(
		sink.0.lock().unwrap().iter().filter(|event| event.message_id().is_some()).collect::<Vec<_>>(),
		vec![&first]
	);
}

#[test]
fn bounds_message_ids_by_utf8_bytes() {
	assert!(MessageId::parse(&"é".repeat(128)).is_some());
	assert!(MessageId::parse(&"é".repeat(129)).is_none());
}

#[tokio::test]
async fn retains_a_removal_when_the_replacement_is_rejected() {
	let item = message("first", "original");
	let removed = ChatEvent::Removed { id: MessageId::parse("first").unwrap() };
	let oversized = message("first", &"x".repeat(ChatEvent::MAX_ENCODED_BYTES));
	let sink = Events::default();
	let batches = [
		Ok(batch(vec![item.clone(), removed.clone(), oversized])),
		Err(io::ErrorKind::UnexpectedEof.into()),
	];

	ChatPipeline::builder()
		.source(FixtureSource { info: info(), batches: batches.into() })
		.sink(sink.clone())
		.retry_policy(FixedInterval::new(Duration::ZERO, 2))
		.build()
		.unwrap()
		.run(CancellationToken::new())
		.await;

	let events = sink.0.lock().unwrap();
	assert_eq!(events.iter().filter(|e| e.message_id().is_some()).collect::<Vec<_>>(), [
		&item, &removed
	]);
}

#[tokio::test]
async fn suppresses_an_old_message_replayed_after_its_removal() {
	let removed = ChatEvent::Removed { id: MessageId::parse("old").unwrap() };
	let sink = Events::default();
	let batches = [
		Ok(batch(vec![removed.clone()])),
		Ok(batch(vec![message("old", "removed before first sight")])),
		Ok(batch(vec![removed.clone(), message("old", "previous replacement")])),
		Err(io::ErrorKind::UnexpectedEof.into()),
	];

	ChatPipeline::builder()
		.source(FixtureSource { info: info(), batches: batches.into() })
		.sink(sink.clone())
		.retry_policy(FixedInterval::new(Duration::ZERO, 2))
		.build()
		.unwrap()
		.run(CancellationToken::new())
		.await;

	let events = sink.0.lock().unwrap();
	assert_eq!(events.iter().filter(|e| e.message_id().is_some()).collect::<Vec<_>>(), [&removed]);
}
