use std::{future::{Ready, ready}, marker::PhantomData};

use axum::{body::Body, extract::{Path, State}, http::{HeaderMap, HeaderValue, StatusCode, Uri, header}, response::{IntoResponse, Redirect, Response}};
use rust_embed::RustEmbed;
use serde_json::json;

use crate::{application::{AssetStore, EmbeddedAsset}, controller::AppState, domain::ApiError, infrastructure::RustEmbedStore};

const IMMUTABLE_CACHE: &str = "public, max-age=31536000, immutable";
const REVALIDATE_CACHE: &str = "no-cache";
const FALLBACK_404_HTML: &str = "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>404</title></head><body><h1>404</h1></body></html>";

/// Embedded static file response adapter setting `Content-Type`, strong `ETag`, and `Cache-Control`.
pub struct StaticFile<A: RustEmbed> {
	path:          String,
	if_none_match: Option<String>,
	status:        StatusCode,
	_marker:       PhantomData<fn() -> A>,
}

impl<A: RustEmbed> StaticFile<A> {
	/// Prepares a `200 OK` response for `path` from embedded bundle `A`.
	#[must_use]
	pub fn new(path: impl Into<String>) -> Self {
		Self {
			path:          path.into(),
			if_none_match: None,
			status:        StatusCode::OK,
			_marker:       PhantomData,
		}
	}

	/// Attaches the request's `If-None-Match` header value so matching `ETag` values return `304 Not Modified`.
	#[must_use]
	pub fn with_if_none_match(mut self, value: Option<String>) -> Self {
		self.if_none_match = value;
		self
	}

	/// Prepares an embedded `404.html` response with status `404 Not Found`.
	#[must_use]
	pub fn not_found() -> Self {
		Self {
			path:          "404.html".to_owned(),
			if_none_match: None,
			status:        StatusCode::NOT_FOUND,
			_marker:       PhantomData,
		}
	}
}

impl<A> IntoResponse for StaticFile<A>
where
	A: RustEmbed + Send + Sync + 'static,
{
	fn into_response(self) -> Response {
		let store = RustEmbedStore::<A>::new();
		StaticController::render_asset(&store, &self.path, self.if_none_match.as_deref(), self.status)
	}
}

/// Axum handlers serving embedded static pages, shared assets, redirects, and 404 fallbacks.
pub struct StaticController;

#[allow(clippy::needless_pass_by_value)] // Axum extractors (`HeaderMap`, `Uri`) require pass-by-value signatures.
impl StaticController {
	/// Redirects `GET /` to `/control/`.
	pub fn redirect_root() -> Ready<Redirect> { ready(Redirect::temporary("/control/")) }

	/// Redirects `GET /control` (without trailing slash) to `/control/`.
	pub fn redirect_control() -> Ready<Redirect> { ready(Redirect::temporary("/control/")) }

	/// Serves the overlay page at `/overlay` and `/overlay/`.
	pub fn overlay_index(State(state): State<AppState>, headers: HeaderMap) -> Ready<Response> {
		ready(Self::serve_page(&state, "overlay/index.html", &headers))
	}

	/// Serves embedded assets under `/overlay/{*path}`.
	pub fn overlay_asset(
		State(state): State<AppState>,
		Path(path): Path<String>,
		headers: HeaderMap,
	) -> Ready<Response> {
		if matches!(path.trim_matches('/'), "" | "index.html") {
			return ready(Self::serve_page(&state, "overlay/index.html", &headers));
		}
		ready(Self::serve_prefixed(&state, "overlay", &path, &headers))
	}

	/// Serves the reader page at `/reader` and `/reader/`.
	pub fn reader_index(State(state): State<AppState>, headers: HeaderMap) -> Ready<Response> {
		ready(Self::serve_page(&state, "reader/index.html", &headers))
	}

	/// Serves embedded assets under `/reader/{*path}`.
	pub fn reader_asset(
		State(state): State<AppState>,
		Path(path): Path<String>,
		headers: HeaderMap,
	) -> Ready<Response> {
		if matches!(path.trim_matches('/'), "" | "index.html") {
			return ready(Self::serve_page(&state, "reader/index.html", &headers));
		}
		ready(Self::serve_prefixed(&state, "reader", &path, &headers))
	}

	/// Serves the control panel home page at `/control/`.
	pub fn control_index(State(state): State<AppState>, headers: HeaderMap) -> Ready<Response> {
		ready(Self::serve_page(&state, "control/index.html", &headers))
	}

	/// Serves control SPA pages (`/control/settings.html`, `/control/settings`) and embedded assets under `/control/{*path}`.
	pub fn control_asset(
		State(state): State<AppState>,
		Path(path): Path<String>,
		headers: HeaderMap,
	) -> Ready<Response> {
		match path.trim_matches('/') {
			"" | "index.html" => ready(Self::serve_page(&state, "control/index.html", &headers)),
			"settings" | "settings.html" => {
				ready(Self::serve_page(&state, "control/settings.html", &headers))
			}
			_ => ready(Self::serve_prefixed(&state, "control", &path, &headers)),
		}
	}

	/// Serves embedded shared scripts, styles, and fonts under `/shared/{*path}`.
	pub fn shared_asset(
		State(state): State<AppState>,
		Path(path): Path<String>,
		headers: HeaderMap,
	) -> Ready<Response> {
		ready(Self::serve_prefixed(&state, "shared", &path, &headers))
	}

	/// Serves content-hashed Vite bundle assets under `/assets/{*path}`.
	pub fn bundled_asset(
		State(state): State<AppState>,
		Path(path): Path<String>,
		headers: HeaderMap,
	) -> Ready<Response> {
		ready(Self::serve_prefixed(&state, "assets", &path, &headers))
	}

	/// Fallback handler returning JSON errors for unknown `/api/*` paths and embedded `404.html`
	/// with status `404` for all other unknown paths.
	pub fn fallback(State(state): State<AppState>, uri: Uri) -> Ready<Response> {
		let path = uri.path();
		if path.starts_with("/api/") || path == "/api" {
			return ready(
				ApiError::not_found("route.not_found", json!({ "path": path })).into_response(),
			);
		}
		ready(Self::render_not_found(state.assets().as_ref()))
	}

	fn serve_prefixed(
		state: &AppState,
		prefix: &str,
		raw_subpath: &str,
		headers: &HeaderMap,
	) -> Response {
		let trimmed = raw_subpath.trim_start_matches('/');
		let full_path = if trimmed.is_empty() {
			format!("{prefix}/index.html")
		} else if trimmed.ends_with('/') {
			format!("{prefix}/{trimmed}index.html")
		} else {
			format!("{prefix}/{trimmed}")
		};
		Self::serve_from_state(state, &full_path, headers)
	}

	fn serve_page(state: &AppState, preferred_path: &str, headers: &HeaderMap) -> Response {
		let if_none_match = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok());
		let store = state.assets().as_ref();
		if store.get(preferred_path).is_some() {
			return Self::render_asset(store, preferred_path, if_none_match, StatusCode::OK);
		}
		Self::render_asset(store, "index.html", if_none_match, StatusCode::OK)
	}

	fn serve_from_state(state: &AppState, path: &str, headers: &HeaderMap) -> Response {
		let if_none_match = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok());
		Self::render_asset(state.assets().as_ref(), path, if_none_match, StatusCode::OK)
	}

	pub(crate) fn render_asset(
		store: &dyn AssetStore,
		path: &str,
		if_none_match: Option<&str>,
		status: StatusCode,
	) -> Response {
		let Some(asset) = store.get(path) else {
			return Self::render_not_found(store);
		};
		Self::build_asset_response(path, asset, if_none_match, status)
	}

	fn render_not_found(store: &dyn AssetStore) -> Response {
		for candidate in ["404.html", "index.html"] {
			if let Some(asset) = store.get(candidate) {
				return Self::build_asset_response(candidate, asset, None, StatusCode::NOT_FOUND);
			}
		}
		Response::builder()
			.status(StatusCode::NOT_FOUND)
			.header(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"))
			.header(header::CACHE_CONTROL, HeaderValue::from_static(REVALIDATE_CACHE))
			.body(Body::from(FALLBACK_404_HTML))
			.unwrap_or_else(|_| StatusCode::NOT_FOUND.into_response())
	}

	fn build_asset_response(
		path: &str,
		asset: EmbeddedAsset,
		if_none_match: Option<&str>,
		status: StatusCode,
	) -> Response {
		let cache_control = Self::cache_control_for(path);
		let content_type = Self::content_type_header(&asset.content_type);

		if status == StatusCode::OK
			&& let Some(candidate) = if_none_match
			&& Self::etag_matches(candidate, &asset.etag)
		{
			return Response::builder()
				.status(StatusCode::NOT_MODIFIED)
				.header(header::ETAG, &asset.etag)
				.header(header::CACHE_CONTROL, cache_control)
				.body(Body::empty())
				.unwrap_or_else(|_| StatusCode::NOT_MODIFIED.into_response());
		}

		Response::builder()
			.status(status)
			.header(header::CONTENT_TYPE, content_type)
			.header(header::ETAG, &asset.etag)
			.header(header::CACHE_CONTROL, cache_control)
			.body(Body::from(asset.data))
			.unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
	}

	fn cache_control_for(path: &str) -> &'static str {
		if path.starts_with("assets/")
			|| path.starts_with("shared/fonts/")
			|| std::path::Path::new(path).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("woff2"))
		{
			IMMUTABLE_CACHE
		} else {
			REVALIDATE_CACHE
		}
	}

	fn content_type_header(mime: &str) -> String {
		match mime {
			"text/html"
			| "text/css"
			| "text/javascript"
			| "application/javascript"
			| "application/json"
			| "image/svg+xml" => format!("{mime}; charset=utf-8"),
			_ => mime.to_owned(),
		}
	}

	fn etag_matches(if_none_match: &str, current: &str) -> bool {
		let trimmed = if_none_match.trim();
		if trimmed == "*" {
			return true;
		}
		trimmed.split(',').any(|part| {
			let candidate = part.trim();
			let normalized = candidate.strip_prefix("W/").unwrap_or(candidate);
			normalized == current
		})
	}
}
