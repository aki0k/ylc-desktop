//! Desktop application lifecycle orchestrating the Tokio server thread and `tao` tray loop.

use std::{env, io, net::{Ipv4Addr, SocketAddr}, sync::{Arc, mpsc as std_mpsc}, thread};

use muda::MenuEvent;
use tao::{event::{Event, StartCause}, event_loop::{ControlFlow, EventLoopBuilder}, platform::run_return::EventLoopExtRunReturn};
use thiserror::Error;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use ylc_server::{ChatStore, ModerationPort, OverlayServer, ServerError, TtsPort};

use crate::{api::ControlApi, controller::{ControllerInitError, DesktopController}, i18n::UiText, prefs::PrefsStore, tray::{AppCommand, TrayController, TrayError}};

/// Top-level startup and runtime errors returned by [`App::run`].
#[derive(Debug, Error)]
pub enum AppError {
	/// Failed to initialize the background Tokio runtime.
	#[error("failed to initialize Tokio runtime: {0}")]
	Runtime(#[source] io::Error),
	/// Failed to initialize the desktop controller (for example TLS CA certificates unavailable).
	#[error("desktop controller initialization failed: {0}")]
	Controller(#[from] ControllerInitError),
	/// Configured loopback port is held by a non-YLC process.
	#[error("local port {0} is already used by another application")]
	PortInUseForeign(u16),
	/// Embedded HTTP server failed to build or bind.
	#[error("embedded server failed: {0}")]
	Server(#[from] ServerError),
	/// Graphical desktop environment / GTK display is unavailable.
	#[error("desktop GUI is unavailable ({0}); set YLC_HEADLESS=1 to run without a tray icon")]
	GuiUnavailable(String),
	/// System tray initialization failed.
	#[error("system tray failed: {0}")]
	Tray(#[from] TrayError),
	/// Background runtime thread failed to start.
	#[error("background runtime thread terminated unexpectedly during startup")]
	StartupChannelClosed,
}

#[derive(Debug)]
enum UserEvent {
	Menu(MenuEvent),
	RefreshTray,
}

enum StartupOutcome {
	Running { bound_port: u16, controller: Arc<DesktopController> },
	ForwardedToExisting,
}

/// Entry point and process coordinator for the YLC desktop application.
pub struct App;

impl App {
	/// Runs the desktop application until the user selects Quit from the tray (or Ctrl+C in headless mode).
	///
	/// Set `YLC_HEADLESS=1` to run the embedded server without creating a GUI tray or `tao` event loop.
	///
	/// # Errors
	///
	/// Returns [`AppError`] if the Tokio runtime, HTTP server, or tray fails to start.
	pub fn run() -> Result<(), AppError> {
		let store = PrefsStore::default_location();
		if Self::is_headless() {
			return Self::run_headless(store);
		}
		Self::run_desktop(store)
	}

	/// Runs the embedded server without a GUI tray loop, exiting cleanly on Ctrl+C.
	///
	/// # Errors
	///
	/// Returns [`AppError`] if the Tokio runtime or embedded server fails to start.
	pub fn run_headless(store: PrefsStore) -> Result<(), AppError> {
		let runtime = tokio::runtime::Builder::new_multi_thread()
			.enable_all()
			.thread_name("ylc-worker")
			.build()
			.map_err(AppError::Runtime)?;

		runtime.block_on(async move {
			let controller = Arc::new(DesktopController::new(store)?);
			let prefs = controller.prefs_snapshot();
			let cancel = CancellationToken::new();

			let handle =
				match Self::start_server(Arc::clone(&controller), prefs.port, cancel.clone()).await {
					Ok(handle) => handle,
					Err(ServerError::PortInUse(port)) => {
						if DesktopController::probe_existing_instance(port).await {
							tracing::info!(port, "existing YLC instance detected; exiting");
							return Ok(());
						}
						Self::notify_foreign_port_in_use(port);
						return Err(AppError::PortInUseForeign(port));
					}
					Err(err) => return Err(AppError::Server(err)),
				};

			let bound_port = handle.local_addr().port();
			tracing::info!(port = bound_port, "YLC headless server listening on 127.0.0.1");

			if prefs.auto_reconnect && !prefs.last_url.trim().is_empty() {
				let target = prefs.last_url.clone();
				let ctrl = Arc::clone(&controller);
				tokio::spawn(async move {
					if let Err(err) = ctrl.start_youtube_session(&target).await {
						tracing::warn!(error = %err, "auto-reconnect failed");
					}
				});
			}

			let _ = tokio::signal::ctrl_c().await;
			tracing::info!("shutting down YLC headless server");
			let _ = controller.shutdown().await;
			let _ = handle.stop().await;
			Ok(())
		})
	}

	fn run_desktop(store: PrefsStore) -> Result<(), AppError> {
		Self::ensure_gui_display_available()?;

		let runtime = tokio::runtime::Builder::new_multi_thread()
			.enable_all()
			.thread_name("ylc-worker")
			.build()
			.map_err(AppError::Runtime)?;

		let (startup_tx, startup_rx) = std_mpsc::sync_channel::<Result<StartupOutcome, AppError>>(1);
		let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
		let rt_handle = runtime.handle().clone();
		let runtime_thread = Self::spawn_runtime_thread(runtime, store, startup_tx, shutdown_rx)?;

		let outcome = startup_rx.recv().map_err(|_| AppError::StartupChannelClosed)??;
		let StartupOutcome::Running { bound_port, controller } = outcome else {
			let _ = runtime_thread.join();
			return Ok(());
		};

		#[cfg_attr(
			not(target_os = "macos"),
			expect(unused_mut, reason = "macos configures activation policy")
		)]
		let mut event_loop = match Self::build_event_loop() {
			Ok(event_loop) => event_loop,
			Err(err) => {
				let _ = shutdown_tx.send(());
				let _ = runtime_thread.join();
				return Err(err);
			}
		};
		#[cfg(target_os = "macos")]
		{
			use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
			event_loop.set_activation_policy(ActivationPolicy::Accessory);
		}

		let menu_proxy = event_loop.create_proxy();
		MenuEvent::set_event_handler(Some(Arc::new(move |event| {
			let _ = menu_proxy.send_event(UserEvent::Menu(event));
		})));

		let prefs_proxy = event_loop.create_proxy();
		controller.set_ui_change_callback(Arc::new(move || {
			let _ = prefs_proxy.send_event(UserEvent::RefreshTray);
		}));

		let status_watcher_cancel = CancellationToken::new();
		let watcher_task = Self::spawn_status_watcher(
			&rt_handle,
			Arc::clone(controller.hub()),
			event_loop.create_proxy(),
			status_watcher_cancel.child_token(),
		);

		let mut tray: Option<TrayController> = None;
		let mut tray_init_error: Option<TrayError> = None;

		event_loop.run_return(|event, _target, control_flow| {
			*control_flow = ControlFlow::Wait;
			Self::handle_loop_event(
				&event,
				bound_port,
				&controller,
				&mut tray,
				&mut tray_init_error,
				control_flow,
			);
		});

		MenuEvent::set_event_handler(None);
		status_watcher_cancel.cancel();
		watcher_task.abort();
		let _ = shutdown_tx.send(());
		let _ = runtime_thread.join();

		if let Some(err) = tray_init_error {
			return Err(AppError::Tray(err));
		}
		Ok(())
	}

	#[cfg_attr(
		not(target_os = "linux"),
		expect(clippy::unnecessary_wraps, reason = "Linux checks DISPLAY/WAYLAND_DISPLAY")
	)]
	fn ensure_gui_display_available() -> Result<(), AppError> {
		#[cfg(target_os = "linux")]
		{
			let has_display = env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
				|| env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
			if !has_display {
				return Err(AppError::GuiUnavailable(
					"neither DISPLAY nor WAYLAND_DISPLAY is set".to_owned(),
				));
			}
		}
		Ok(())
	}

	fn build_event_loop() -> Result<tao::event_loop::EventLoop<UserEvent>, AppError> {
		std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
			EventLoopBuilder::<UserEvent>::with_user_event().build()
		}))
		.map_err(|payload| {
			let reason = payload
				.downcast_ref::<&str>()
				.copied()
				.or_else(|| payload.downcast_ref::<String>().map(String::as_str))
				.unwrap_or("windowing backend initialization failed");
			AppError::GuiUnavailable(reason.to_owned())
		})
	}

	fn spawn_runtime_thread(
		runtime: tokio::runtime::Runtime,
		store: PrefsStore,
		startup_tx: std_mpsc::SyncSender<Result<StartupOutcome, AppError>>,
		shutdown_rx: oneshot::Receiver<()>,
	) -> Result<thread::JoinHandle<()>, AppError> {
		thread::Builder::new()
			.name("ylc-runtime".to_owned())
			.spawn(move || {
				runtime.block_on(Self::run_background_server(store, startup_tx, shutdown_rx));
			})
			.map_err(AppError::Runtime)
	}

	async fn run_background_server(
		store: PrefsStore,
		startup_tx: std_mpsc::SyncSender<Result<StartupOutcome, AppError>>,
		shutdown_rx: oneshot::Receiver<()>,
	) {
		let controller = match DesktopController::new(store) {
			Ok(controller) => Arc::new(controller),
			Err(err) => {
				let _ = startup_tx.send(Err(AppError::Controller(err)));
				return;
			}
		};
		let prefs = controller.prefs_snapshot();
		let cancel = CancellationToken::new();

		let server_handle =
			match Self::start_server(Arc::clone(&controller), prefs.port, cancel.clone()).await {
				Ok(handle) => handle,
				Err(ServerError::PortInUse(port)) => {
					if DesktopController::probe_existing_instance(port).await {
						Self::open_url(&Self::control_url(port));
						let _ = startup_tx.send(Ok(StartupOutcome::ForwardedToExisting));
						return;
					}
					Self::notify_foreign_port_in_use(port);
					let _ = startup_tx.send(Err(AppError::PortInUseForeign(port)));
					return;
				}
				Err(err) => {
					let _ = startup_tx.send(Err(AppError::Server(err)));
					return;
				}
			};

		let bound_port = server_handle.local_addr().port();
		tracing::info!(port = bound_port, "YLC server listening on 127.0.0.1");

		if prefs.open_browser_on_start {
			Self::open_url(&Self::control_url(bound_port));
		}

		if prefs.auto_reconnect && !prefs.last_url.trim().is_empty() {
			let target = prefs.last_url.clone();
			let ctrl = Arc::clone(&controller);
			tokio::spawn(async move {
				if let Err(err) = ctrl.start_youtube_session(&target).await {
					tracing::warn!(error = %err, "auto-reconnect failed");
				}
			});
		}

		if startup_tx
			.send(Ok(StartupOutcome::Running { bound_port, controller: Arc::clone(&controller) }))
			.is_err()
		{
			let _ = controller.shutdown().await;
			let _ = server_handle.stop().await;
			return;
		}

		let _ = shutdown_rx.await;
		tracing::info!("stopping capture session and embedded server");
		if let Err(err) = controller.shutdown().await {
			tracing::warn!(error = %err, "session shutdown reported timeout");
		}
		if let Err(err) = server_handle.stop().await {
			tracing::warn!(error = %err, "embedded server stopped with error");
		}
	}

	fn spawn_status_watcher(
		rt_handle: &tokio::runtime::Handle,
		status_hub: Arc<ylc_server::ChatHub>,
		status_proxy: tao::event_loop::EventLoopProxy<UserEvent>,
		cancel: CancellationToken,
	) -> tokio::task::JoinHandle<()> {
		rt_handle.spawn(async move {
			let mut status_rx = status_hub.subscribe().status_rx;
			loop {
				tokio::select! {
					biased;
					() = cancel.cancelled() => break,
					res = status_rx.recv() => match res {
						Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
							let _ = status_proxy.send_event(UserEvent::RefreshTray);
						}
						Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
					}
				}
			}
		})
	}

	fn handle_loop_event(
		event: &Event<'_, UserEvent>,
		bound_port: u16,
		controller: &DesktopController,
		tray: &mut Option<TrayController>,
		tray_init_error: &mut Option<TrayError>,
		control_flow: &mut ControlFlow,
	) {
		match event {
			Event::NewEvents(StartCause::Init) => {
				let snapshot = controller.hub().snapshot();
				match TrayController::new(&snapshot.state, snapshot.stopping) {
					Ok(created) => *tray = Some(created),
					Err(err) => {
						*tray_init_error = Some(err);
						*control_flow = ControlFlow::Exit;
					}
				}
			}
			Event::UserEvent(UserEvent::RefreshTray) => {
				if let Some(tray_ctrl) = tray.as_mut() {
					let snapshot = controller.hub().snapshot();
					tray_ctrl.sync(&snapshot.state, snapshot.stopping);
				}
			}
			Event::UserEvent(UserEvent::Menu(menu_event)) => {
				let command = tray.as_ref().and_then(|tray_ctrl| tray_ctrl.translate_event(menu_event));
				if let Some(cmd) = command {
					match cmd {
						AppCommand::OpenControl => Self::open_url(&Self::control_url(bound_port)),
						AppCommand::OpenReader => Self::open_url(&Self::reader_url(bound_port)),
						AppCommand::CopyObsUrl => {
							let prefs = controller.prefs_snapshot();
							let url = Self::overlay_url(bound_port, &prefs);
							if let Err(err) = TrayController::copy_to_clipboard(&url) {
								tracing::warn!(error = %err, "failed to copy OBS URL to clipboard");
							}
						}
						AppCommand::Quit => {
							tray.take();
							*control_flow = ControlFlow::Exit;
						}
					}
				}
			}
			_ => {}
		}
	}

	async fn start_server(
		controller: Arc<DesktopController>,
		port: u16,
		cancel: CancellationToken,
	) -> Result<ylc_server::ServerHandle, ServerError> {
		let bind = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
		let moderation: Arc<dyn ModerationPort> = Arc::clone(&controller) as Arc<dyn ModerationPort>;
		let tts: Arc<dyn TtsPort> = Arc::clone(&controller) as Arc<dyn TtsPort>;
		let server = OverlayServer::builder()
			.bind(bind)
			.hub(Arc::clone(controller.hub()))
			.moderation(moderation)
			.tts(tts)
			.build()?
			.with_routes(ControlApi::router(controller));
		server.serve(cancel).await
	}

	/// Builds the local control panel URL for `port`.
	#[must_use]
	pub fn control_url(port: u16) -> String { format!("http://127.0.0.1:{port}/control/") }

	/// Builds the local slow-mode reader URL for `port`.
	#[must_use]
	pub fn reader_url(port: u16) -> String { format!("http://127.0.0.1:{port}/reader/") }

	/// Builds the OBS overlay URL for `port` incorporating the user's saved overlay preferences.
	#[must_use]
	pub fn overlay_url(port: u16, prefs: &crate::prefs::Prefs) -> String {
		let query = prefs.overlay.to_query_string(prefs.lang);
		format!("http://127.0.0.1:{port}/overlay/{query}")
	}

	fn is_headless() -> bool {
		env::var("YLC_HEADLESS")
			.is_ok_and(|val| matches!(val.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
	}

	fn open_url(url: &str) {
		if let Err(err) = webbrowser::open(url) {
			tracing::warn!(url, error = %err, "failed to open URL in default browser");
		}
	}

	fn notify_foreign_port_in_use(port: u16) {
		let title = UiText::PortInUseTitle.text();
		let body = UiText::PortInUseBody.text();
		tracing::error!(port, title, body, "local port is held by a foreign process");
		eprintln!("{title} (127.0.0.1:{port}): {body}");

		#[cfg(target_os = "macos")]
		{
			use std::process::Command;

			let escaped_title = title.replace('"', "\\\"");
			let escaped_body = format!("{body} (127.0.0.1:{port})").replace('"', "\\\"");
			let script = format!(
				"display alert \"{escaped_title}\" message \"{escaped_body}\" as warning buttons {{\"OK\"}}"
			);
			let _ = Command::new("osascript").args(["-e", &script]).spawn();
		}
	}
}
