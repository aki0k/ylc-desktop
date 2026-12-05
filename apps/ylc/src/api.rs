//! Control HTTP API routes mounted onto [`ylc_server::OverlayServer`].

use std::{fmt, future::{Ready, ready}, sync::Arc};

use axum::{Extension, Json, Router, body::Bytes, extract::rejection::JsonRejection, routing::{get, post}};
use serde::Deserialize;
use serde_json::json;
use ylc_server::{ApiError, AppState, SessionSnapshot};

use crate::{controller::{CheckKeyResponse, DesktopController, TtsActionResponse}, prefs::{AppPrefs, PrefsUpdatePayload}};

/// Request body for `POST /api/session`.
#[derive(Clone, Debug, Deserialize)]
pub struct StartSessionRequest {
	/// `YouTube` live URL, 11-character video ID, or `@channel` handle.
	#[serde(alias = "target", alias = "url")]
	pub input: String,
}

/// Optional request body for `POST /api/tts/test`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct TtsTestRequest {
	/// Optional custom sample sentence to synthesize instead of the default template sample.
	#[serde(default)]
	pub text:          Option<String>,
	/// When `true`, synthesizes and returns the clip `url` for immediate in-browser preview
	/// without broadcasting a duplicate cue to `/overlay`.
	#[serde(default)]
	pub local_preview: bool,
}

/// Optional request body for `POST /api/tts/check-key`.
#[derive(Clone, Default, Deserialize)]
pub struct CheckKeyRequest {
	/// Optional candidate Google Cloud API key to validate (defaults to the stored secret if omitted).
	#[serde(default, alias = "key")]
	pub api_key: Option<String>,
}

impl fmt::Debug for CheckKeyRequest {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("CheckKeyRequest")
			.field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
			.finish()
	}
}

/// Axum router factory and handlers for the desktop control API.
pub struct ControlApi;

impl ControlApi {
	/// Builds the control API [`Router<AppState>`] ready to mount via [`ylc_server::OverlayServer::with_routes`].
	pub fn router(controller: Arc<DesktopController>) -> Router<AppState> {
		Router::<AppState>::new()
			.route("/api/session", post(Self::start_session).delete(Self::stop_session))
			.route("/api/prefs", get(Self::get_prefs).put(Self::update_prefs))
			.route("/api/prefs/reset", post(Self::reset_prefs))
			.route("/api/tts/test", post(Self::tts_test))
			.route("/api/tts/replay", post(Self::tts_replay))
			.route("/api/tts/check-key", post(Self::tts_check_key))
			.layer(Extension(controller))
	}

	async fn start_session(
		Extension(controller): Extension<Arc<DesktopController>>,
		body: Result<Json<StartSessionRequest>, JsonRejection>,
	) -> Result<Json<SessionSnapshot>, ApiError> {
		let Json(req) = body.map_err(|_| ApiError::bad_request("request.invalid_json", json!({})))?;
		controller.start_youtube_session(&req.input).await.map(Json)
	}

	async fn stop_session(
		Extension(controller): Extension<Arc<DesktopController>>,
	) -> Result<Json<SessionSnapshot>, ApiError> {
		controller.stop_session().await.map(Json)
	}

	fn get_prefs(Extension(controller): Extension<Arc<DesktopController>>) -> Ready<Json<AppPrefs>> {
		ready(Json(controller.app_prefs()))
	}

	async fn update_prefs(
		Extension(controller): Extension<Arc<DesktopController>>,
		body: Result<Json<PrefsUpdatePayload>, JsonRejection>,
	) -> Result<Json<AppPrefs>, ApiError> {
		let Json(patch) = body.map_err(|_| ApiError::bad_request("request.invalid_json", json!({})))?;
		tokio::task::spawn_blocking(move || controller.update_prefs(&patch))
			.await
			.map_err(|_| {
				ApiError::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "prefs.save_failed", json!({}))
			})?
			.map(Json)
	}

	async fn reset_prefs(
		Extension(controller): Extension<Arc<DesktopController>>,
	) -> Result<Json<AppPrefs>, ApiError> {
		tokio::task::spawn_blocking(move || controller.reset_prefs())
			.await
			.map_err(|_| {
				ApiError::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "prefs.save_failed", json!({}))
			})?
			.map(Json)
	}

	async fn tts_test(
		Extension(controller): Extension<Arc<DesktopController>>,
		body: Bytes,
	) -> Result<Json<TtsActionResponse>, ApiError> {
		let req: TtsTestRequest = if body.is_empty() {
			TtsTestRequest::default()
		} else {
			serde_json::from_slice(&body)
				.map_err(|_| ApiError::bad_request("request.invalid_json", json!({})))?
		};
		controller.test_tts(req.text.as_deref(), req.local_preview).await.map(Json)
	}

	fn tts_replay(
		Extension(controller): Extension<Arc<DesktopController>>,
	) -> Ready<Result<Json<TtsActionResponse>, ApiError>> {
		ready(controller.replay_last_tts().map(Json))
	}

	async fn tts_check_key(
		Extension(controller): Extension<Arc<DesktopController>>,
		body: Bytes,
	) -> Result<Json<CheckKeyResponse>, ApiError> {
		let req: CheckKeyRequest = if body.is_empty() {
			CheckKeyRequest::default()
		} else {
			serde_json::from_slice(&body)
				.map_err(|_| ApiError::bad_request("request.invalid_json", json!({})))?
		};
		controller.check_cloud_key(req.api_key.as_deref()).await.map(Json)
	}
}
