use std::{fmt, sync::atomic::{AtomicU64, Ordering}, time::{SystemTime, UNIX_EPOCH}};

use serde::{Deserialize, Serialize};
use ylc_core::SessionState;

use crate::domain::HubMetrics;

static SESSION_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Opaque identifier for one capture session and its bounded replay window.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(String);

impl SessionId {
	/// Maximum UTF-8 byte length accepted for an external session identifier.
	pub const MAX_LEN: usize = 128;

	/// Generates a fresh, unique, URL-safe session identifier.
	#[must_use]
	pub fn generate() -> Self {
		let seq = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
		let millis = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0_u128, |d| d.as_millis());
		Self(format!("s-{millis:x}-{seq}"))
	}

	/// Parses a non-empty URL-safe session identifier up to [`Self::MAX_LEN`] bytes.
	#[must_use]
	pub fn parse(value: &str) -> Option<Self> {
		(!value.is_empty()
			&& value.len() <= Self::MAX_LEN
			&& value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
		.then(|| Self(value.to_owned()))
	}

	/// Returns the raw session identifier string.
	#[must_use]
	pub fn as_str(&self) -> &str { &self.0 }
}

impl fmt::Display for SessionId {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(&self.0) }
}

/// Application-scoped session status and live hub metrics returned by `/api/state` and SSE `status`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SessionSnapshot {
	/// Stable application signature (`"ylc"`) used for single-instance detection.
	pub app:      &'static str,
	/// Active or most recently completed capture session identifier.
	pub session:  SessionId,
	/// Current capture session state.
	pub state:    SessionState,
	/// Whether an explicit stop is draining session workers before returning to `Idle`.
	pub stopping: bool,
	/// Cumulative counters and live retention gauges from the hub.
	pub metrics:  HubMetrics,
}

impl SessionSnapshot {
	/// Stable signature identifying this server as a YLC instance.
	pub const APP_NAME: &'static str = "ylc";

	/// Constructs a snapshot stamped with [`Self::APP_NAME`].
	#[must_use]
	pub const fn new(
		session: SessionId,
		state: SessionState,
		stopping: bool,
		metrics: HubMetrics,
	) -> Self {
		Self { app: Self::APP_NAME, session, state, stopping, metrics }
	}
}
