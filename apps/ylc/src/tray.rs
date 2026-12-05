//! System tray icon, localized context menu, command mapping, and safe clipboard helper.

use std::{io::{self, Write}, process::{Command, Stdio}};

use muda::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use thiserror::Error;
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use ylc_core::SessionState;

use crate::i18n::UiText;

const EMBEDDED_ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

/// High-level user actions triggered from the desktop system tray menu.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AppCommand {
	/// Open the local control panel in the default browser.
	OpenControl,
	/// Open the slow-mode chat reader in the default browser.
	OpenReader,
	/// Copy the configured OBS overlay URL to the system clipboard.
	CopyObsUrl,
	/// Gracefully stop capture, shut down the HTTP server, and exit the application.
	Quit,
}

/// Errors produced while constructing the system tray icon or menu.
#[derive(Debug, Error)]
pub enum TrayError {
	/// Embedded PNG icon failed to decode.
	#[error("failed to decode embedded tray icon: {0}")]
	DecodeIcon(#[from] image::ImageError),
	/// RGBA pixel buffer was rejected by `tray-icon`.
	#[error("failed to construct tray icon pixels: {0}")]
	InvalidIcon(#[from] tray_icon::BadIcon),
	/// Appending an item to the `muda` menu failed.
	#[error("failed to build tray menu: {0}")]
	Menu(#[from] muda::Error),
	/// Creating the native platform tray icon failed.
	#[error("failed to initialize system tray icon: {0}")]
	Tray(#[from] tray_icon::Error),
}

/// Owns the native system tray icon and its context menu on the main thread.
pub struct TrayController {
	tray:        TrayIcon,
	status_item: MenuItem,
}

impl TrayController {
	const ID_COPY_OBS: &'static str = "ylc.copy_obs_url";
	const ID_OPEN_CONTROL: &'static str = "ylc.open_control";
	const ID_OPEN_READER: &'static str = "ylc.open_reader";
	const ID_QUIT: &'static str = "ylc.quit";
	const ID_STATUS: &'static str = "ylc.status";

	/// Creates the tray icon and menu using the embedded PNG asset.
	///
	/// Must be called on the main thread after the `tao` event loop has started.
	///
	/// # Errors
	///
	/// Returns [`TrayError`] if decoding the icon or registering the native tray fails.
	pub fn new(state: &SessionState, stopping: bool) -> Result<Self, TrayError> {
		let icon = Self::decode_embedded_icon()?;
		let status_text = UiText::from_session_state(state, stopping).text();

		let status_item = MenuItem::with_id(Self::ID_STATUS, status_text, false, None);
		let open_control =
			MenuItem::with_id(Self::ID_OPEN_CONTROL, UiText::OpenControl.text(), true, None);
		let open_reader =
			MenuItem::with_id(Self::ID_OPEN_READER, UiText::OpenReader.text(), true, None);
		let copy_obs_url = MenuItem::with_id(Self::ID_COPY_OBS, UiText::CopyObsUrl.text(), true, None);
		let quit_item = MenuItem::with_id(Self::ID_QUIT, UiText::Quit.text(), true, None);

		let menu = Menu::new();
		menu.append(&status_item)?;
		menu.append(&PredefinedMenuItem::separator())?;
		menu.append(&open_control)?;
		menu.append(&open_reader)?;
		menu.append(&copy_obs_url)?;
		menu.append(&PredefinedMenuItem::separator())?;
		menu.append(&quit_item)?;

		let tooltip = format!("YLC — {status_text}");
		let tray = TrayIconBuilder::new()
			.with_menu(Box::new(menu))
			.with_tooltip(tooltip)
			.with_icon(icon)
			.build()?;

		Ok(Self { tray, status_item })
	}

	/// Translates a `muda` [`MenuEvent`] into a typed [`AppCommand`].
	#[must_use]
	pub fn translate_event(&self, event: &MenuEvent) -> Option<AppCommand> {
		Self::command_for_menu_id(event.id())
	}

	/// Maps a static menu identifier to an [`AppCommand`].
	#[must_use]
	pub fn command_for_menu_id(id: &MenuId) -> Option<AppCommand> {
		match id.as_ref() {
			Self::ID_OPEN_CONTROL => Some(AppCommand::OpenControl),
			Self::ID_OPEN_READER => Some(AppCommand::OpenReader),
			Self::ID_COPY_OBS => Some(AppCommand::CopyObsUrl),
			Self::ID_QUIT => Some(AppCommand::Quit),
			_ => None,
		}
	}

	/// Refreshes the status line and tooltip.
	pub fn sync(&mut self, state: &SessionState, stopping: bool) {
		let status_text = UiText::from_session_state(state, stopping).text();
		self.status_item.set_text(status_text);
		let _ = self.tray.set_tooltip(Some(format!("YLC — {status_text}")));
	}

	/// Copies `text` to the OS clipboard using native platform CLI tools without unsafe code.
	///
	/// # Errors
	///
	/// Returns an [`io::Error`] if no supported clipboard utility is available or fails.
	pub fn copy_to_clipboard(text: &str) -> io::Result<()> {
		#[cfg(target_os = "macos")]
		{
			Self::pipe_to_command("pbcopy", &[], text)
		}
		#[cfg(target_os = "windows")]
		{
			Self::pipe_to_command("clip", &[], text)
		}
		#[cfg(all(unix, not(target_os = "macos")))]
		{
			Self::pipe_to_command("wl-copy", &[], text)
				.or_else(|_| Self::pipe_to_command("xclip", &["-selection", "clipboard"], text))
				.or_else(|_| Self::pipe_to_command("xsel", &["--clipboard", "--input"], text))
		}
	}

	fn pipe_to_command(program: &str, args: &[&str], text: &str) -> io::Result<()> {
		let mut child = Command::new(program)
			.args(args)
			.stdin(Stdio::piped())
			.stdout(Stdio::null())
			.stderr(Stdio::null())
			.spawn()?;
		if let Some(mut stdin) = child.stdin.take() {
			stdin.write_all(text.as_bytes())?;
		}
		let status = child.wait()?;
		if status.success() {
			Ok(())
		} else {
			Err(io::Error::other(format!("{program} exited with status {status}")))
		}
	}

	/// Decodes the embedded PNG icon into an RGBA [`Icon`] suitable for `tray-icon`.
	///
	/// # Errors
	///
	/// Returns [`TrayError`] if PNG decoding or RGBA validation fails.
	pub fn decode_embedded_icon() -> Result<Icon, TrayError> {
		let rgba = image::load_from_memory(EMBEDDED_ICON_PNG)?.into_rgba8();
		let (width, height) = rgba.dimensions();
		Ok(Icon::from_rgba(rgba.into_raw(), width, height)?)
	}
}
