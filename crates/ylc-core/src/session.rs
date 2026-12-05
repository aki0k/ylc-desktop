use serde::Serialize;

use crate::StreamInfo;

/// State of one polling session, tagged with `state` in JSON.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SessionState {
	/// The session has yet to start.
	#[default]
	Idle,
	/// A source connection is in progress.
	Connecting,
	/// The source is active and can produce events.
	Live {
		/// Resolved stream metadata.
		info: StreamInfo,
	},
	/// The pipeline is waiting to retry a failed source operation.
	Reconnecting {
		/// One-based consecutive retry attempt.
		attempt: u32,
	},
	/// The source ended or polling was cancelled.
	Ended,
	/// The source failed permanently or exhausted its retry budget.
	Failed {
		/// Stable machine-readable error code.
		reason: &'static str,
	},
}

/// Inputs accepted by the session state machine.
pub enum SessionInput {
	/// Start from the idle state.
	Start,
	/// Mark an initial connection or recovery as successful.
	Connected(StreamInfo),
	/// Enter retry state with the supplied attempt number.
	Retry(u32),
	/// End an active session.
	End,
	/// Fail an active session with a stable error code.
	Fail(&'static str),
}

impl SessionState {
	/// Applies the input. Invalid or duplicate transitions preserve the current state.
	#[must_use]
	pub fn transition(self, input: SessionInput) -> Self {
		match (&self, input) {
			(Self::Idle, SessionInput::Start) => Self::Connecting,
			(Self::Connecting | Self::Reconnecting { .. }, SessionInput::Connected(info)) => {
				Self::Live { info }
			}
			(
				Self::Connecting | Self::Live { .. } | Self::Reconnecting { .. },
				SessionInput::Retry(attempt),
			) => Self::Reconnecting { attempt },
			(
				Self::Connecting | Self::Live { .. } | Self::Reconnecting { .. },
				SessionInput::Fail(reason),
			) => Self::Failed { reason },
			(Self::Connecting | Self::Live { .. } | Self::Reconnecting { .. }, SessionInput::End) => {
				Self::Ended
			}
			_ => self,
		}
	}
}
