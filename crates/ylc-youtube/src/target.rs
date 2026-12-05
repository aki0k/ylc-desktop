use std::str::FromStr;

use url::Url;
use ylc_core::{ChannelId, VideoId};

use crate::YouTubeError;

/// A public live video or channel. Parse a watch URL, short link, ID, or handle with `FromStr`.
///
/// ```
/// use ylc_youtube::LiveTarget;
/// let target: LiveTarget = "abcdefghijk".parse()?;
/// assert_eq!(target.live_url().as_str(), "https://www.youtube.com/watch?v=abcdefghijk");
/// # Ok::<(), ylc_youtube::YouTubeError>(())
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LiveTarget {
	/// A specific live video.
	Video(VideoId),
	/// A channel handle including the leading `@`.
	Handle(String),
	/// A channel resolved by its canonical identifier.
	Channel(ChannelId),
}

impl LiveTarget {
	pub(crate) const ORIGIN: &str = "https://www.youtube.com";

	/// Builds a URL on the canonical `YouTube` host.
	///
	/// # Panics
	///
	/// Panics if the compile-time base URL is invalid.
	#[must_use]
	pub fn live_url(&self) -> Url {
		let mut url = Url::parse(Self::ORIGIN).expect("valid YouTube URL");
		match self {
			Self::Video(id) => {
				url.set_path("/watch");
				url.query_pairs_mut().append_pair("v", id.as_str());
			}
			Self::Handle(handle) => {
				url.path_segments_mut().expect("hierarchical URL").push(handle).push("live");
			}
			Self::Channel(id) => {
				url
					.path_segments_mut()
					.expect("hierarchical URL")
					.push("channel")
					.push(id.as_str())
					.push("live");
			}
		}
		url
	}

	fn handle(value: &str) -> Option<Self> {
		let name = value.strip_prefix('@')?;
		(!name.is_empty()
			&& name.chars().count() <= 30
			&& name.chars().all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '·')))
		.then(|| Self::Handle(value.to_owned()))
	}

	fn from_url(url: &Url) -> Option<Self> {
		if !matches!(url.scheme(), "http" | "https")
			|| url.port().is_some()
			|| !url.username().is_empty()
			|| url.password().is_some()
		{
			return None;
		}
		let host = url.host_str()?;
		let segments: Vec<_> = url.path().trim_end_matches('/').split('/').skip(1).collect();
		match (host, segments.as_slice()) {
			("youtu.be", [id]) | ("youtube.com" | "www.youtube.com" | "m.youtube.com", ["live", id]) => {
				VideoId::parse(id).map(Self::Video)
			}
			("youtube.com" | "www.youtube.com" | "m.youtube.com", ["watch"]) => url
				.query_pairs()
				.find(|(key, _)| key == "v")
				.and_then(|(_, id)| VideoId::parse(&id))
				.map(Self::Video),
			(
				"youtube.com" | "www.youtube.com" | "m.youtube.com",
				["channel", id] | ["channel", id, "live"],
			) => ChannelId::parse(id).map(Self::Channel),
			("youtube.com" | "www.youtube.com" | "m.youtube.com", [handle] | [handle, "live"]) => {
				let decoded = percent_encoding::percent_decode_str(handle).decode_utf8().ok()?;
				Self::handle(&decoded)
			}
			_ => None,
		}
	}
}

impl FromStr for LiveTarget {
	type Err = YouTubeError;

	fn from_str(value: &str) -> Result<Self, Self::Err> {
		let value = value.trim();
		VideoId::parse(value)
			.map(Self::Video)
			.or_else(|| ChannelId::parse(value).map(Self::Channel))
			.or_else(|| Self::handle(value))
			.or_else(|| Url::parse(value).ok().as_ref().and_then(Self::from_url))
			.ok_or(YouTubeError::InvalidTarget)
	}
}
