use std::{future::Future, time::Duration};

use crate::{CaptureIssue, ChatEvent, StreamInfo};

/// One source poll worth of normalized events and pacing information.
#[derive(Debug)]
pub struct Batch {
	/// Sources can replace an item in place by following its removal with
	/// the replacement bearing the same ID in this batch.
	pub events:      Vec<ChatEvent>,
	/// Suggested delay before polling again after this batch.
	pub retry_after: Duration,
}

/// Determines what the pipeline should do after a source error.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SourceFailure {
	/// Retry the operation with the configured backoff.
	Retry,
	/// Retry with backoff and report that recovery may skip events.
	CaptureGap,
	/// The source reached its natural end.
	Ended,
	/// Stop the session with the supplied stable error code.
	Failed(&'static str),
}

/// Source port that owns its connection and cursor. The pipeline runs it in one task.
pub trait ChatSource: Send + 'static {
	/// Typed error from a source operation.
	type Error: std::error::Error + Send + Sync + 'static;

	/// Connects and returns resolved stream metadata. Dropping the future cancels the attempt.
	fn connect(&mut self) -> impl Future<Output = Result<StreamInfo, Self::Error>> + Send;
	/// Polls the connected source. Dropping the future cancels the poll.
	fn next_batch(&mut self) -> impl Future<Output = Result<Batch, Self::Error>> + Send;

	/// Drains diagnostics for the most recent successful batch.
	fn take_capture_issues(&mut self) -> impl Iterator<Item = CaptureIssue> { std::iter::empty() }

	/// Classifies a source failure. The default treats errors as retryable.
	fn classify_error(&self, _error: &Self::Error) -> SourceFailure { SourceFailure::Retry }
}
