use std::{io, marker::PhantomData, net::SocketAddr, sync::Arc};

use axum::{Router, routing::{delete, get, post}};
use rust_embed::RustEmbed;
use tokio::{net::TcpListener, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use tower_http::{compression::{CompressionLayer, predicate::{DefaultPredicate, NotForContentType, Predicate as _}}, trace::TraceLayer};

use crate::{application::{ModerationPort, NoopModerationPort, NoopTtsPort, TtsPort}, config::{ServerConfig, ServerError}, controller::{ApiController, AppState, SseController, StaticController}, infrastructure::{ChatHub, RustEmbedStore, WebAssets}};

/// Builder for [`OverlayServer`] with injectable hub, port adapters, and embedded assets.
pub struct OverlayServerBuilder<A: RustEmbed + Send + Sync + 'static = WebAssets> {
	config:     ServerConfig,
	hub:        Option<Arc<ChatHub>>,
	moderation: Arc<dyn ModerationPort>,
	tts:        Arc<dyn TtsPort>,
	_assets:    PhantomData<fn() -> A>,
}

impl<A: RustEmbed + Send + Sync + 'static> OverlayServerBuilder<A> {
	/// Overrides the full [`ServerConfig`].
	#[must_use]
	pub fn config(mut self, config: ServerConfig) -> Self {
		self.config = config;
		self
	}

	/// Sets the local socket address to bind.
	#[must_use]
	pub const fn bind(mut self, addr: SocketAddr) -> Self {
		self.config.bind = addr;
		self
	}

	/// Attaches the shared [`ChatHub`] backing SSE and history endpoints.
	#[must_use]
	pub fn hub(mut self, hub: Arc<ChatHub>) -> Self {
		self.hub = Some(hub);
		self
	}

	/// Attaches a moderation port implementation for `/api/moderation/*`.
	#[must_use]
	pub fn moderation(mut self, port: Arc<dyn ModerationPort>) -> Self {
		self.moderation = port;
		self
	}

	/// Attaches a text-to-speech port implementation for `/api/tts/*`.
	#[must_use]
	pub fn tts(mut self, port: Arc<dyn TtsPort>) -> Self {
		self.tts = port;
		self
	}

	/// Selects a different [`RustEmbed`] asset bundle type (for example in tests).
	#[must_use]
	pub fn assets<B: RustEmbed + Send + Sync + 'static>(self) -> OverlayServerBuilder<B> {
		OverlayServerBuilder {
			config:     self.config,
			hub:        self.hub,
			moderation: self.moderation,
			tts:        self.tts,
			_assets:    PhantomData,
		}
	}

	/// Validates configuration and constructs an [`OverlayServer`].
	///
	/// # Errors
	///
	/// Returns [`ServerError::InvalidConfig`] when any configured limit or bind address is invalid.
	pub fn build(self) -> Result<OverlayServer<A>, ServerError> {
		self.config.validate()?;
		let hub = match self.hub {
			Some(hub) => {
				hub.limits().validate().map_err(ServerError::InvalidConfig)?;
				hub
			}
			None => Arc::new(ChatHub::new(self.config.retention)),
		};
		Ok(OverlayServer {
			config: self.config,
			hub,
			moderation: self.moderation,
			tts: self.tts,
			extra_routes: Vec::new(),
			_assets: PhantomData,
		})
	}
}

/// Handle to a running [`OverlayServer`] task reporting its bound address and graceful stop.
pub struct ServerHandle {
	local_addr: SocketAddr,
	cancel:     CancellationToken,
	task:       JoinHandle<Result<(), ServerError>>,
}

impl ServerHandle {
	/// Returns the actual bound loopback socket address (useful when binding port `0` in tests).
	#[must_use]
	pub const fn local_addr(&self) -> SocketAddr { self.local_addr }

	/// Signals graceful server shutdown and closes active SSE streams.
	pub fn shutdown(&self) { self.cancel.cancel(); }

	/// Waits for the server task to finish after cancellation or an error.
	///
	/// # Errors
	///
	/// Returns [`ServerError::Serve`] if the server task failed or panicked.
	pub async fn wait(self) -> Result<(), ServerError> {
		match self.task.await {
			Ok(result) => result,
			Err(err) => Err(ServerError::Serve(io::Error::other(err.to_string()))),
		}
	}

	/// Signals graceful shutdown and awaits complete server exit.
	///
	/// # Errors
	///
	/// Returns [`ServerError::Serve`] if the server task exited with an I/O error.
	pub async fn stop(self) -> Result<(), ServerError> {
		self.cancel.cancel();
		self.wait().await
	}
}

/// Local HTTP and SSE server hosting the embedded web surfaces and chat APIs.
pub struct OverlayServer<A: RustEmbed + Send + Sync + 'static = WebAssets> {
	config:       ServerConfig,
	hub:          Arc<ChatHub>,
	moderation:   Arc<dyn ModerationPort>,
	tts:          Arc<dyn TtsPort>,
	extra_routes: Vec<Router<AppState>>,
	_assets:      PhantomData<fn() -> A>,
}

impl OverlayServer<WebAssets> {
	/// Starts building an [`OverlayServer`] using [`WebAssets`] and [`ServerConfig::default`].
	#[must_use]
	pub fn builder() -> OverlayServerBuilder<WebAssets> {
		OverlayServerBuilder {
			config:     ServerConfig::default(),
			hub:        None,
			moderation: Arc::new(NoopModerationPort),
			tts:        Arc::new(NoopTtsPort),
			_assets:    PhantomData,
		}
	}
}

impl<A: RustEmbed + Send + Sync + 'static> OverlayServer<A> {
	/// Merges additional stateful routes (such as the desktop control API) before the 404 fallback.
	#[must_use]
	pub fn with_routes(mut self, extra: Router<AppState>) -> Self {
		self.extra_routes.push(extra);
		self
	}

	/// Returns the configured [`ServerConfig`].
	#[must_use]
	pub const fn config(&self) -> &ServerConfig { &self.config }

	/// Returns the shared [`ChatHub`].
	#[must_use]
	pub const fn hub(&self) -> &Arc<ChatHub> { &self.hub }

	/// Builds a standalone [`Router`] suitable for in-process testing via `tower::ServiceExt::oneshot`.
	pub fn router(&self) -> Router { self.router_with_cancel(CancellationToken::new()) }

	/// Builds a [`Router`] wired to an explicit shutdown [`CancellationToken`].
	pub fn router_with_cancel(&self, cancel: CancellationToken) -> Router {
		let state = AppState::new(
			Arc::clone(&self.hub),
			&self.config,
			Arc::clone(&self.moderation),
			Arc::clone(&self.tts),
			Arc::new(RustEmbedStore::<A>::new()),
			cancel,
		);

		let mut app = Router::new()
			.route("/", get(StaticController::redirect_root))
			.route("/control", get(StaticController::redirect_control))
			.route("/control/", get(StaticController::control_index))
			.route("/control/{*path}", get(StaticController::control_asset))
			.route("/overlay", get(StaticController::overlay_index))
			.route("/overlay/", get(StaticController::overlay_index))
			.route("/overlay/{*path}", get(StaticController::overlay_asset))
			.route("/reader", get(StaticController::reader_index))
			.route("/reader/", get(StaticController::reader_index))
			.route("/reader/{*path}", get(StaticController::reader_asset))
			.route("/shared/{*path}", get(StaticController::shared_asset))
			.route("/assets/{*path}", get(StaticController::bundled_asset))
			.route("/api/events", get(SseController::events))
			.route("/api/ws", get(SseController::ws))
			.route("/api/state", get(ApiController::state))
			.route("/api/history", get(ApiController::history))
			.route("/api/history/bounds", get(ApiController::history_bounds))
			.route("/api/history/reveal/{id}", get(ApiController::history_reveal))
			.route(
				"/api/moderation/lists",
				get(ApiController::moderation_get_lists).put(ApiController::moderation_update_lists),
			)
			.route("/api/moderation/test", post(ApiController::moderation_test))
			.route("/api/moderation/block", post(ApiController::moderation_block))
			.route("/api/moderation/block/{channel_id}", delete(ApiController::moderation_unblock))
			.route(
				"/api/moderation/log",
				get(ApiController::moderation_log).delete(ApiController::moderation_clear_log),
			)
			.route("/api/tts/{id}", get(ApiController::tts_audio))
			.route("/api/tts/{id}/done", post(ApiController::tts_done));

		for extra in &self.extra_routes {
			app = app.merge(extra.clone());
		}

		let compression =
			CompressionLayer::new().compress_when(DefaultPredicate::new().and(NotForContentType::SSE));

		app
			.fallback(StaticController::fallback)
			.with_state(state)
			.layer(compression)
			.layer(TraceLayer::new_for_http())
	}

	/// Binds the configured loopback address and serves HTTP and SSE until `cancel` is triggered.
	///
	/// # Errors
	///
	/// Returns [`ServerError::PortInUse`] if the port is already bound, [`ServerError::Bind`] for
	/// other bind failures, or [`ServerError::InvalidConfig`] if configuration is invalid.
	pub async fn serve(self, cancel: CancellationToken) -> Result<ServerHandle, ServerError> {
		self.config.validate()?;
		let listener = TcpListener::bind(self.config.bind).await.map_err(|err| {
			if err.kind() == io::ErrorKind::AddrInUse {
				ServerError::PortInUse(self.config.bind.port())
			} else {
				ServerError::Bind(err)
			}
		})?;
		let local_addr = listener.local_addr().map_err(ServerError::Bind)?;
		let router = self.router_with_cancel(cancel.clone());
		let shutdown = cancel.clone();

		let task = tokio::spawn(async move {
			axum::serve(listener, router)
				.with_graceful_shutdown(shutdown.cancelled_owned())
				.await
				.map_err(ServerError::Serve)
		});

		Ok(ServerHandle { local_addr, cancel, task })
	}
}
