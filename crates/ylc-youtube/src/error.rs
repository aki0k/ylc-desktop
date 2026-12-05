use reqwest::StatusCode;
use thiserror::Error;

/// Failures from target parsing, connection, or an upstream chat poll.
#[derive(Debug, Error)]
pub enum YouTubeError {
	/// The input could not be resolved to a supported target.
	#[error("Enter a YouTube video URL, video ID, handle, or channel ID")]
	InvalidTarget,
	/// The watch page advertises no available live chat.
	#[error("The YouTube watch page has no available live chat")]
	NoLiveChat,
	/// The chat ended or the watch page describes a replay.
	#[error("The YouTube live chat has ended")]
	Ended,
	/// Required page field missing from the returned markup.
	#[error("The YouTube page is missing {0}")]
	PageField(&'static str),
	/// The upstream cursor expired and may need a page refresh.
	#[error("The YouTube chat continuation expired")]
	ExpiredContinuation,
	/// Polling was attempted before connecting.
	#[error("Connect to the YouTube source before polling")]
	NotConnected,
	/// Upstream returned a non-success HTTP status.
	#[error("YouTube returned HTTP {0}")]
	Http(StatusCode),
	/// HTTP transport failed. The error has its request URL removed.
	#[error("The YouTube request failed: {0}")]
	Request(reqwest::Error),
	/// The decoded upstream response exceeded the configured body limit.
	#[error("The decoded YouTube response exceeds {limit} bytes")]
	ResponseTooLarge {
		/// Configured decoded body limit in bytes.
		limit: usize,
	},
	/// The response body could not be decoded as UTF-8.
	#[error("The YouTube response is not valid UTF-8")]
	InvalidEncoding,
	/// The chat response did not match the expected envelope.
	#[error("Invalid YouTube chat response: {0}")]
	Response(#[from] serde_json::Error),
}

impl From<reqwest::Error> for YouTubeError {
	fn from(error: reqwest::Error) -> Self {
		// The request URL contains the API key.
		Self::Request(error.without_url())
	}
}
