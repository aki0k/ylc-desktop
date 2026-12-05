use std::sync::Arc;

use serde::{Serialize, Serializer};
use ylc_core::{ChatEvent, MessageId};

use crate::domain::SessionId;

/// Alias for [`SequencedEvent`] matching the wire envelope terminology.
pub type ChatEnvelope = SequencedEvent;

/// Immutable, pre-encoded chat event envelope shared across replay and SSE subscribers.
///
/// The `payload` string holds a JSON object with the fields `session`, `seq`, `t`, and `event`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SequencedEvent {
	/// Session that captured this event.
	pub session: SessionId,
	/// Monotonic per-session sequence number (one-based).
	pub seq:     u64,
	/// Server capture timestamp in Unix epoch milliseconds.
	pub t:       i64,
	/// Pre-serialized JSON envelope `{ "session", "seq", "t", "event" }`.
	pub payload: Arc<str>,
}

#[derive(Serialize)]
struct WireEnvelope<'a> {
	session: &'a SessionId,
	seq:     u64,
	t:       i64,
	event:   &'a ChatEvent,
}

impl SequencedEvent {
	/// Serializes a [`ChatEvent`] into a shared [`SequencedEvent`] envelope.
	///
	/// # Errors
	///
	/// Returns a JSON serialization error if encoding the inner event fails.
	pub fn encode(
		session: SessionId,
		seq: u64,
		t: i64,
		event: &ChatEvent,
	) -> Result<Self, serde_json::Error> {
		let json = serde_json::to_string(&WireEnvelope { session: &session, seq, t, event })?;
		Ok(Self { session, seq, t, payload: Arc::from(json) })
	}

	/// Returns the serialized UTF-8 byte length of the envelope payload.
	#[must_use]
	pub fn payload_bytes(&self) -> usize { self.payload.len() }
}

impl Serialize for SequencedEvent {
	fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
	where
		S: Serializer,
	{
		let value: serde_json::Value =
			serde_json::from_str(&self.payload).map_err(serde::ser::Error::custom)?;
		value.serialize(serializer)
	}
}

/// Ephemeral text-to-speech playback trigger broadcast over SSE `tts`.
///
/// TTS cues bypass chat replay history and are scoped to one capture session.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct TtsCue {
	/// Opaque clip identifier served at `/api/tts/{id}`.
	pub id:       String,
	/// Originating chat event identifier for UI speaking indicators.
	pub event_id: MessageId,
	/// Session that produced this cue; stale cues are dropped on session switch.
	pub session:  SessionId,
	/// Relative URL pointing to the synthesized audio clip.
	pub url:      String,
}

/// Replay bounds emitted over SSE `resync` when a subscriber lags behind the broadcast channel.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ResyncPayload {
	/// Active or frozen session identifier.
	pub session:        SessionId,
	/// Capture timestamp of the oldest retained event, if any.
	pub oldest_t:       Option<i64>,
	/// Capture timestamp of the newest retained event, if any.
	pub newest_t:       Option<i64>,
	/// Sequence number of the oldest retained event, if any.
	pub oldest_seq:     Option<u64>,
	/// Sequence number of the newest retained event, if any.
	pub newest_seq:     Option<u64>,
	/// Highest sequence number emitted so far in this session.
	pub high_water_seq: u64,
}
