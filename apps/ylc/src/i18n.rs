//! Minimal desktop UI localization for system tray menus and startup notices.

use std::env;

use serde::{Deserialize, Serialize};
use ylc_core::SessionState;

/// Supported desktop UI languages (`"vi"` and `"en"`).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiLang {
	/// Vietnamese (default).
	#[default]
	Vi,
	/// English.
	En,
}

impl UiLang {
	/// Detects the preferred UI language from OS locale environment variables.
	///
	/// Checks `LC_ALL`, `LC_MESSAGES`, and `LANG` in order; defaults to [`Self::Vi`]
	/// when no locale is configured.
	#[must_use]
	pub fn detect_os() -> Self {
		for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
			if let Ok(value) = env::var(key)
				&& !value.trim().is_empty()
			{
				return Self::from_locale(&value);
			}
		}
		Self::Vi
	}

	/// Maps a POSIX/BCP-47 locale identifier (such as `"en_US.UTF-8"` or `"vi-VN"`) to [`UiLang`].
	#[must_use]
	pub fn from_locale(locale: &str) -> Self {
		let lower = locale.trim().to_ascii_lowercase();
		if lower.starts_with("en") { Self::En } else { Self::Vi }
	}

	/// Returns the short ISO-639-1 language code (`"vi"` or `"en"`).
	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::Vi => "vi",
			Self::En => "en",
		}
	}
}

/// Static English desktop tray and dialog strings.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UiText {
	/// Menu item opening the browser control panel.
	OpenControl,
	/// Menu item opening the browser slow-mode reader.
	OpenReader,
	/// Menu item copying the OBS overlay URL to the clipboard.
	CopyObsUrl,
	/// Menu item exiting the application cleanly.
	Quit,
	/// Tray status line while idle.
	StatusIdle,
	/// Tray status line while connecting to a stream.
	StatusConnecting,
	/// Tray status line while live capture is running.
	StatusLive,
	/// Tray status line while reconnecting after an upstream failure.
	StatusReconnecting,
	/// Tray status line after a stream ended naturally.
	StatusEnded,
	/// Tray status line after capture failed permanently.
	StatusFailed,
	/// Tray status line while draining a stopping session.
	StatusStopping,
	/// Heading shown when the configured loopback port is held by another program.
	PortInUseTitle,
	/// Body shown when the configured loopback port is held by another program.
	PortInUseBody,
}

impl UiText {
	/// Returns the English desktop text for this label.
	#[must_use]
	pub const fn text(self) -> &'static str {
		match self {
			Self::OpenControl => "Open Control Panel",
			Self::OpenReader => "Open Reader",
			Self::CopyObsUrl => "Copy OBS URL",
			Self::Quit => "Quit YLC",
			Self::StatusIdle => "Not connected",
			Self::StatusConnecting => "Connecting…",
			Self::StatusLive => "Live",
			Self::StatusReconnecting => "Reconnecting…",
			Self::StatusEnded => "Stream ended",
			Self::StatusFailed => "Connection error",
			Self::StatusStopping => "Stopping…",
			Self::PortInUseTitle => "Local port is already in use",
			Self::PortInUseBody => {
				"Another application is using YLC's local port. Change the port in prefs.json and relaunch."
			}
		}
	}

	/// Maps a [`SessionState`] and `stopping` flag to the matching status label.
	#[must_use]
	pub const fn from_session_state(state: &SessionState, stopping: bool) -> Self {
		if stopping {
			return Self::StatusStopping;
		}
		match state {
			SessionState::Idle => Self::StatusIdle,
			SessionState::Connecting => Self::StatusConnecting,
			SessionState::Live { .. } => Self::StatusLive,
			SessionState::Reconnecting { .. } => Self::StatusReconnecting,
			SessionState::Ended => Self::StatusEnded,
			SessionState::Failed { .. } => Self::StatusFailed,
		}
	}
}
