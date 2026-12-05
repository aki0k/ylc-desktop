//! YLC desktop application library combining the embedded HTTP/SSE server,
//! comment moderation, Super Chat text-to-speech, persistent preferences, and system tray.

pub mod api;
pub mod app;
pub mod controller;
mod db;
pub mod i18n;
pub mod prefs;
pub mod tray;

pub use api::{CheckKeyRequest, ControlApi, StartSessionRequest, TtsTestRequest};
pub use app::{App, AppError};
pub use controller::{CheckKeyResponse, ControllerInitError, DesktopController, DynamicTtsError, RuntimeScorer, RuntimeScorerError, SessionSinkBridge, TtsActionResponse};
pub use i18n::{UiLang, UiText};
pub use prefs::{AppPrefs, MlStatus, OverlayAlign, OverlayLayout, OverlayOnly, OverlayPrefs, OverlayPrefsPatch, OverlayTheme, Prefs, PrefsError, PrefsStore, PrefsUpdatePayload, TtsRulesPatch};
pub use tray::{AppCommand, TrayController, TrayError};
