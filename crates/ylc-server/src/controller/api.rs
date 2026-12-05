use std::{convert::Infallible, future::{Ready, ready}, pin::Pin, sync::Arc, task::{Context, Poll}};

use axum::{Json, body::Body, extract::{Path, Query, State, rejection::{JsonRejection, QueryRejection}}, http::{HeaderValue, StatusCode, header}, response::{IntoResponse, Response}};
use bytes::Bytes;
use futures::Stream;
use serde_json::json;
use ylc_core::{ChannelId, MessageId};

use crate::{application::{BlockUserRequest, BlockUserResponse, HistoryPermitGuard, ModerationLists, ModerationTestRequest, ModerationTestResult, rpc_service::blocking}, controller::AppState, domain::{ApiError, HistoryBounds, HistoryQuery, ModerationLogEntry, ModerationLogQuery, RevealResponse, SessionSnapshot}, infrastructure::ChatHub};

struct PermittedBody {
	payload: Option<Bytes>,
	_permit: HistoryPermitGuard<ChatHub>,
}

impl Stream for PermittedBody {
	type Item = Result<Bytes, Infallible>;

	fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
		Poll::Ready(self.payload.take().map(Ok))
	}
}

/// Axum handlers for JSON state, bounded history, moderation, and TTS endpoints.
pub struct ApiController;

impl ApiController {
	/// Handles `GET /api/state`.
	pub fn state(State(state): State<AppState>) -> Ready<Json<SessionSnapshot>> {
		ready(Json(state.history().state()))
	}

	/// Handles `GET /api/history` with bounded page sizing and body-scoped concurrency permits.
	///
	/// # Errors
	///
	/// Returns typed [`ApiError`] JSON payloads on invalid queries, stale sessions, expired cursors,
	/// or when the concurrency limit is reached.
	pub fn history(
		State(state): State<AppState>,
		query: Result<Query<HistoryQuery>, QueryRejection>,
	) -> Ready<Result<Response, ApiError>> {
		ready(Self::history_sync(&state, query))
	}

	/// Handles `GET /api/history/bounds`.
	pub fn history_bounds(State(state): State<AppState>) -> Ready<Json<HistoryBounds>> {
		ready(Json(state.history().bounds()))
	}

	/// Handles `GET /api/history/reveal/{id}`.
	///
	/// # Errors
	///
	/// Returns `400` on invalid identifiers or `404` when the item is not retained or not hidden.
	pub fn history_reveal(
		State(state): State<AppState>,
		Path(raw_id): Path<String>,
	) -> Ready<Result<Json<RevealResponse>, ApiError>> {
		ready(Self::history_reveal_sync(&state, &raw_id))
	}

	/// Handles `GET /api/moderation/lists`.
	///
	/// # Errors
	///
	/// Propagates typed [`ApiError`] failures from the configured [`crate::ModerationPort`].
	pub async fn moderation_get_lists(
		State(state): State<AppState>,
	) -> Result<Json<ModerationLists>, ApiError> {
		let moderation = Arc::clone(state.moderation());
		blocking(move || moderation.get_lists()).await.map(Json)
	}

	/// Handles `PUT /api/moderation/lists` off the async worker pool so disk persistence does not block Tokio.
	///
	/// # Errors
	///
	/// Returns `400` (`request.invalid_json`) on malformed payloads or propagates adapter errors.
	pub async fn moderation_update_lists(
		State(state): State<AppState>,
		body: Result<Json<serde_json::Value>, JsonRejection>,
	) -> Result<Json<ModerationLists>, ApiError> {
		let invalid = || ApiError::bad_request("request.invalid_json", json!({}));
		let Json(payload) = body.map_err(|_| invalid())?;
		let replaces_blocks = payload.get("blocked_users").is_some();
		let lists = serde_json::from_value(payload).map_err(|_| invalid())?;
		let moderation = Arc::clone(state.moderation());
		tokio::task::spawn_blocking(move || {
			if replaces_blocks { moderation.update_lists(lists) } else { moderation.update_rules(lists) }
		})
		.await
		.map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "server.internal", json!({})))?
		.map(Json)
	}

	/// Handles `POST /api/moderation/test` off the async worker pool (ML inference may be CPU-bound).
	///
	/// # Errors
	///
	/// Returns `400` (`request.invalid_json`) on malformed payloads or propagates adapter errors.
	pub async fn moderation_test(
		State(state): State<AppState>,
		body: Result<Json<ModerationTestRequest>, JsonRejection>,
	) -> Result<Json<ModerationTestResult>, ApiError> {
		let Json(req) = body.map_err(|_| ApiError::bad_request("request.invalid_json", json!({})))?;
		let moderation = Arc::clone(state.moderation());
		tokio::task::spawn_blocking(move || moderation.test_text(req))
			.await
			.map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "server.internal", json!({})))?
			.map(Json)
	}

	/// Handles `POST /api/moderation/block` off the async worker pool so disk persistence does not block Tokio.
	///
	/// # Errors
	///
	/// Returns `400` for malformed JSON or invalid channel IDs, or propagates adapter errors.
	pub async fn moderation_block(
		State(state): State<AppState>,
		body: Result<Json<BlockUserRequest>, JsonRejection>,
	) -> Result<Json<BlockUserResponse>, ApiError> {
		let Json(req) = body.map_err(|_| ApiError::bad_request("request.invalid_json", json!({})))?;
		if ChannelId::parse(&req.channel_id).is_none() {
			return Err(ApiError::bad_request(
				"moderation.invalid_channel_id",
				json!({ "channel_id": req.channel_id }),
			));
		}
		let moderation = Arc::clone(state.moderation());
		tokio::task::spawn_blocking(move || moderation.block_user(req))
			.await
			.map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "server.internal", json!({})))?
			.map(Json)
	}

	/// Removes a channel block.
	///
	/// # Errors
	///
	/// Returns typed channel validation or persistence errors.
	pub async fn moderation_unblock(
		State(state): State<AppState>,
		Path(channel_id): Path<String>,
	) -> Result<StatusCode, ApiError> {
		let moderation = Arc::clone(state.moderation());
		blocking(move || moderation.unblock_user(&channel_id)).await?;
		Ok(StatusCode::NO_CONTENT)
	}

	/// Returns recent moderation decisions with optional search filters.
	///
	/// # Errors
	///
	/// Returns an error when the log cannot be read.
	pub async fn moderation_log(
		State(state): State<AppState>,
		Query(query): Query<ModerationLogQuery>,
	) -> Result<Json<Vec<ModerationLogEntry>>, ApiError> {
		let moderation = Arc::clone(state.moderation());
		blocking(move || moderation.moderation_log(&query)).await.map(Json)
	}

	/// Clears the moderation log.
	///
	/// # Errors
	///
	/// Returns an error when the log cannot be cleared.
	pub async fn moderation_clear_log(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
		let moderation = Arc::clone(state.moderation());
		blocking(move || moderation.clear_moderation_log()).await?;
		Ok(StatusCode::NO_CONTENT)
	}

	/// Handles `GET /api/tts/{id}` (accepting an optional `.mp3` suffix).
	///
	/// # Errors
	///
	/// Returns `404` when the audio clip does not exist or has been evicted from cache.
	pub fn tts_audio(
		State(state): State<AppState>,
		Path(raw_id): Path<String>,
	) -> Ready<Result<Response, ApiError>> {
		ready(Self::tts_audio_sync(&state, &raw_id))
	}

	/// Handles `POST /api/tts/{id}/done`.
	///
	/// # Errors
	///
	/// Propagates typed [`ApiError`] failures from the configured [`crate::TtsPort`].
	pub fn tts_done(
		State(state): State<AppState>,
		Path(raw_id): Path<String>,
	) -> Ready<Result<StatusCode, ApiError>> {
		let id = Self::normalize_tts_id(&raw_id);
		ready(state.tts().ack_done(id).map(|()| StatusCode::NO_CONTENT))
	}

	fn history_sync(
		state: &AppState,
		query: Result<Query<HistoryQuery>, QueryRejection>,
	) -> Result<Response, ApiError> {
		let Query(query) =
			query.map_err(|_| ApiError::bad_request("history.invalid_query", json!({})))?;
		let lease = state.history().acquire_history(&query)?;
		let (page, permit) = lease.into_parts();
		let encoded = Bytes::from(page.to_json_bytes());
		let body = Body::from_stream(PermittedBody { payload: Some(encoded), _permit: permit });

		Ok(
			Response::builder()
				.status(StatusCode::OK)
				.header(header::CONTENT_TYPE, HeaderValue::from_static("application/json"))
				.header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))
				.body(body)
				.unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()),
		)
	}

	fn history_reveal_sync(state: &AppState, raw_id: &str) -> Result<Json<RevealResponse>, ApiError> {
		let id = MessageId::parse(raw_id)
			.ok_or_else(|| ApiError::bad_request("history.invalid_id", json!({ "id": raw_id })))?;
		state.history().reveal(&id).map(Json)
	}

	fn tts_audio_sync(state: &AppState, raw_id: &str) -> Result<Response, ApiError> {
		let id = Self::normalize_tts_id(raw_id);
		let audio = state.tts().get_audio(id)?;
		Ok(
			Response::builder()
				.status(StatusCode::OK)
				.header(header::CONTENT_TYPE, audio.mime)
				.header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))
				.body(Body::from(audio.bytes))
				.unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()),
		)
	}

	fn normalize_tts_id(raw: &str) -> &str { raw.strip_suffix(".mp3").unwrap_or(raw) }
}
