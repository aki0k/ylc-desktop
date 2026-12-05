use std::fmt;

use http::StatusCode;
use serde::Serialize;
use serde_json::{Value, json};

/// Structured, i18n-ready HTTP API error serialized strictly as `{ "code", "params" }`.
///
/// Human-readable prose is never embedded in error payloads; clients translate `code`
/// using `params`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApiError {
	/// HTTP status code associated with this error.
	pub status: StatusCode,
	/// Stable dot-delimited translation key (for example `history.stale_session`).
	pub code:   &'static str,
	/// Structured interpolation parameters for the UI translator.
	pub params: Value,
}

#[derive(Serialize)]
struct ApiErrorBody<'a> {
	code:   &'a str,
	params: &'a Value,
}

impl ApiError {
	/// Creates an error with an explicit status code, stable code key, and parameter payload.
	#[must_use]
	pub const fn new(status: StatusCode, code: &'static str, params: Value) -> Self {
		Self { status, code, params }
	}

	/// Creates a `400 Bad Request` error.
	#[must_use]
	pub const fn bad_request(code: &'static str, params: Value) -> Self {
		Self::new(StatusCode::BAD_REQUEST, code, params)
	}

	/// Creates a `404 Not Found` error.
	#[must_use]
	pub const fn not_found(code: &'static str, params: Value) -> Self {
		Self::new(StatusCode::NOT_FOUND, code, params)
	}

	/// Creates a `409 Conflict` error.
	#[must_use]
	pub const fn conflict(code: &'static str, params: Value) -> Self {
		Self::new(StatusCode::CONFLICT, code, params)
	}

	/// Creates a `410 Gone` error.
	#[must_use]
	pub const fn gone(code: &'static str, params: Value) -> Self {
		Self::new(StatusCode::GONE, code, params)
	}

	/// Creates a `501 Not Implemented` error with empty parameters.
	#[must_use]
	pub fn not_implemented(code: &'static str) -> Self {
		Self::new(StatusCode::NOT_IMPLEMENTED, code, json!({}))
	}

	/// Creates a `503 Service Unavailable` error used for backpressure limits.
	#[must_use]
	pub const fn busy(code: &'static str, params: Value) -> Self {
		Self::new(StatusCode::SERVICE_UNAVAILABLE, code, params)
	}

	/// Serializes the JSON wire payload `{ "code": "...", "params": { ... } }`.
	#[must_use]
	pub fn to_json_body(&self) -> Value {
		serde_json::to_value(ApiErrorBody { code: self.code, params: &self.params })
			.unwrap_or_else(|_| json!({ "code": self.code, "params": {} }))
	}
}

impl fmt::Display for ApiError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "{} ({})", self.code, self.status.as_u16())
	}
}

impl std::error::Error for ApiError {}
