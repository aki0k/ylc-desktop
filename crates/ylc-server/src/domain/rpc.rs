use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::domain::{ApiError, SessionId};

pub(crate) const MAX_RPC_BYTES: usize = 64 * 1024;

#[derive(Deserialize)]
pub(crate) struct RpcRequest {
	pub jsonrpc: String,
	pub id:      Option<Value>,
	pub method:  String,
	#[serde(default = "empty_params")]
	pub params:  Value,
}

fn empty_params() -> Value { json!({}) }

#[derive(Serialize)]
pub(crate) struct RpcResponse {
	jsonrpc: &'static str,
	id:      Value,
	#[serde(flatten)]
	body:    RpcBody,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum RpcBody {
	Result(Value),
	Error(RpcErrorBody),
}

#[derive(Serialize)]
struct RpcErrorBody {
	code:   &'static str,
	params: Value,
	status: u16,
}

impl RpcResponse {
	pub fn new(id: Value, result: Result<Value, ApiError>) -> Self {
		let body = match result {
			Ok(value) => RpcBody::Result(value),
			Err(err) => RpcBody::Error(RpcErrorBody {
				code:   err.code,
				params: err.params,
				status: err.status.as_u16(),
			}),
		};
		Self { jsonrpc: "2.0", id, body }
	}
}

/// Live notification topics, independent of snapshot or resume options.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum StreamTopic {
	/// Session state changes.
	Status,
	/// Chat events and resync notifications.
	Chat,
	/// Ephemeral TTS playback cues.
	Tts,
}

/// Topic selection and bounded replay options for a live subscription.
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct SubscribeOptions {
	/// Selected topics.
	pub topics:           Vec<StreamTopic>,
	/// Send a bounded recent snapshot when a resume cursor cannot be used.
	pub include_snapshot: bool,
	/// Highest chat sequence the client has already received.
	pub since_seq:        Option<u64>,
	/// Session owning the client's sequence.
	pub session:          Option<SessionId>,
}

impl Default for SubscribeOptions {
	fn default() -> Self {
		Self {
			topics:           vec![StreamTopic::Status, StreamTopic::Chat, StreamTopic::Tts],
			include_snapshot: true,
			since_seq:        None,
			session:          None,
		}
	}
}

impl SubscribeOptions {
	pub(crate) fn valid(&self) -> bool {
		self.session.as_ref().is_none_or(|session| SessionId::parse(session.as_str()).is_some())
	}
}

/// Cursor captured atomically when changing a subscription.
#[derive(Clone, Debug, Serialize)]
pub struct SubscribeResult {
	/// Session owning the replay cursor.
	pub session:        SessionId,
	/// Highest sequence published at subscription time.
	pub high_water_seq: u64,
	/// Whether replay was resumed from the supplied cursor.
	pub resumed:        bool,
}
