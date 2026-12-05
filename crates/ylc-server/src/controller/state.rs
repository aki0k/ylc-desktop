use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::{application::{AssetStore, HistoryService, ModerationPort, StreamService, TtsPort, rpc_service::RpcService}, config::ServerConfig, infrastructure::ChatHub};

/// Shared Axum router state available to built-in routes and routes mounted via `with_routes`.
#[derive(Clone)]
pub struct AppState {
	hub:        Arc<ChatHub>,
	history:    HistoryService<ChatHub>,
	rpc:        Arc<RpcService<ChatHub>>,
	stream:     StreamService<ChatHub>,
	moderation: Arc<dyn ModerationPort>,
	tts:        Arc<dyn TtsPort>,
	assets:     Arc<dyn AssetStore>,
	shutdown:   CancellationToken,
}

impl AppState {
	/// Constructs shared router state wired to `hub`, port adapters, and a shutdown token.
	#[must_use]
	pub fn new(
		hub: Arc<ChatHub>,
		config: &ServerConfig,
		moderation: Arc<dyn ModerationPort>,
		tts: Arc<dyn TtsPort>,
		assets: Arc<dyn AssetStore>,
		shutdown: CancellationToken,
	) -> Self {
		let history = HistoryService::new(Arc::clone(&hub), config.max_history_inflight);
		let stream =
			StreamService::new(Arc::clone(&hub), config.max_sse_clients, config.sse_write_timeout);
		let rpc = Arc::new(RpcService::new(history.clone(), Arc::clone(&moderation)));
		Self { hub, history, rpc, stream, moderation, tts, assets, shutdown }
	}

	/// Returns the shared [`ChatHub`].
	#[must_use]
	pub const fn hub(&self) -> &Arc<ChatHub> { &self.hub }

	/// Returns the bounded history application service.
	#[must_use]
	pub const fn history(&self) -> &HistoryService<ChatHub> { &self.history }

	/// Returns the bounded live SSE application service.
	#[must_use]
	pub const fn stream(&self) -> &StreamService<ChatHub> { &self.stream }

	pub(crate) fn rpc(&self) -> Arc<RpcService<ChatHub>> { Arc::clone(&self.rpc) }

	/// Returns the configured moderation adapter.
	#[must_use]
	pub const fn moderation(&self) -> &Arc<dyn ModerationPort> { &self.moderation }

	/// Returns the configured text-to-speech adapter.
	#[must_use]
	pub const fn tts(&self) -> &Arc<dyn TtsPort> { &self.tts }

	/// Returns the embedded static asset store.
	#[must_use]
	pub const fn assets(&self) -> &Arc<dyn AssetStore> { &self.assets }

	/// Returns the server shutdown cancellation token.
	#[must_use]
	pub const fn shutdown(&self) -> &CancellationToken { &self.shutdown }
}
