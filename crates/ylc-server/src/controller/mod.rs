//! HTTP and SSE controllers bridging `axum` routes to application services.

mod api;
mod sse;
mod state;
mod static_files;

pub use api::ApiController;
use axum::{Json, response::{IntoResponse, Response}};
pub use sse::SseController;
pub use state::AppState;
pub use static_files::{StaticController, StaticFile};

use crate::domain::ApiError;

impl IntoResponse for ApiError {
	fn into_response(self) -> Response { (self.status, Json(self.to_json_body())).into_response() }
}
