use serde::Serialize;

/// Canonical video identifier for the resolved live stream.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(transparent)]
pub struct VideoId(String);

impl VideoId {
	/// Accepts exactly 11 URL-safe ASCII characters.
	#[must_use]
	pub fn parse(value: &str) -> Option<Self> {
		(value.len() == 11
			&& value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
		.then(|| Self(value.to_owned()))
	}

	/// Returns the canonical video identifier.
	#[must_use]
	pub fn as_str(&self) -> &str { &self.0 }
}

/// Stream metadata published on connection.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
pub struct StreamInfo {
	/// Resolved video identifier, including for a channel or handle target.
	pub video_id: VideoId,
	/// Optional stream title parsed from the watch page.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub title:    Option<String>,
	/// Optional channel display name parsed from the watch page.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub channel:  Option<String>,
}

impl StreamInfo {
	/// Creates a [`StreamInfo`] containing only the resolved [`VideoId`].
	#[must_use]
	pub const fn new(video_id: VideoId) -> Self { Self { video_id, title: None, channel: None } }
}
