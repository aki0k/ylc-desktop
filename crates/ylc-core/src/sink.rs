use crate::ChatEvent;

/// Capture problems that downstream diagnostics can count separately from replay eviction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureIssue {
	/// An upstream request or response failed.
	UpstreamError {
		/// Whether the source may have skipped a portion of the stream during recovery.
		possible_gap: bool,
	},
	/// A recognized event could not be normalized or exceeded the JSON payload limit.
	RejectedEvent,
}

/// Synchronous boundary between capture and nonblocking downstream consumers.
pub trait EventSink: Send + Sync + 'static {
	/// Accepts one chat or status event. Implementations should return promptly
	/// and apply their own bounded fan-out or retention.
	fn publish(&self, event: ChatEvent);

	/// Receives a capture diagnostic. The default implementation ignores it.
	fn capture_issue(&self, _issue: CaptureIssue) {}
}
