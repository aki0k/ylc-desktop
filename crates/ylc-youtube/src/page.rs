use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use ylc_core::VideoId;

use crate::YouTubeError;

#[derive(Deserialize)]
struct VideoDetails {
	title:  Option<String>,
	author: Option<String>,
}

pub(crate) struct LivePage {
	pub video_id:       VideoId,
	pub title:          Option<String>,
	pub channel:        Option<String>,
	pub api_key:        String,
	pub client_version: String,
	pub continuation:   String,
}

impl LivePage {
	const CONTINUATION: &'static str = r#"['"]continuation['"]:\s*['"]([^'"]+)['"]"#;
	const KEY: &'static str = r#"['"]INNERTUBE_API_KEY['"]:\s*['"]([^'"]+)['"]"#;
	const REPLAY: &'static str = r#"['"]isReplay['"]:\s*true\b"#;
	const VERSION: &'static str = r#"['"]clientVersion['"]:\s*['"]([\d.]+)['"]"#;
	const VIDEO: &'static str =
		r#"<link rel="canonical" href="https://www.youtube.com/watch\?v=([\w-]{11})">"#;
	const VIDEO_DETAILS_MARKER: &'static str = "\"videoDetails\":";

	fn field(regex: &Regex, html: &str, name: &'static str) -> Result<String, YouTubeError> {
		regex
			.captures(html)
			.and_then(|captures| captures.get(1))
			.map(|value| value.as_str().to_owned())
			.ok_or(YouTubeError::PageField(name))
	}

	fn parse_video_details(html: &str) -> (Option<String>, Option<String>) {
		let Some((_, rest)) = html.split_once(Self::VIDEO_DETAILS_MARKER) else {
			return (None, None);
		};
		let trimmed = rest.trim_start();
		if !trimmed.starts_with('{') {
			return (None, None);
		}
		let mut stream = serde_json::Deserializer::from_str(trimmed).into_iter::<VideoDetails>();
		let Some(Ok(details)) = stream.next() else {
			return (None, None);
		};
		let title = details.title.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
		let channel = details.author.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
		(title, channel)
	}
}

impl TryFrom<&str> for LivePage {
	type Error = YouTubeError;

	fn try_from(html: &str) -> Result<Self, Self::Error> {
		static VIDEO: LazyLock<Regex> =
			LazyLock::new(|| Regex::new(LivePage::VIDEO).expect("video regex"));
		static REPLAY: LazyLock<Regex> =
			LazyLock::new(|| Regex::new(LivePage::REPLAY).expect("replay regex"));
		static KEY: LazyLock<Regex> =
			LazyLock::new(|| Regex::new(LivePage::KEY).expect("API key regex"));
		static VERSION: LazyLock<Regex> =
			LazyLock::new(|| Regex::new(LivePage::VERSION).expect("client version regex"));
		static CONTINUATION: LazyLock<Regex> =
			LazyLock::new(|| Regex::new(LivePage::CONTINUATION).expect("continuation regex"));

		if REPLAY.is_match(html) {
			return Err(YouTubeError::Ended);
		}
		let id = VIDEO.captures(html).and_then(|captures| VideoId::parse(captures.get(1)?.as_str()));
		let (Some(video_id), Some((_, chat_html))) = (id, html.split_once("\"liveChatRenderer\":"))
		else {
			return Err(YouTubeError::NoLiveChat);
		};
		let (title, channel) = Self::parse_video_details(html);
		Ok(Self {
			video_id,
			title,
			channel,
			api_key: Self::field(&KEY, html, "INNERTUBE_API_KEY")?,
			client_version: Self::field(&VERSION, html, "clientVersion")?,
			continuation: Self::field(&CONTINUATION, chat_html, "continuation")?,
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const WATCH: &str = r#"
        <link rel="canonical" href="https://www.youtube.com/watch?v=abcdefghijk">
        <script>ytcfg.set({"INNERTUBE_API_KEY":"public-key","clientVersion":"2.20261204.01.00"});</script>
        <script>var ytInitialPlayerResponse = {"videoDetails":{"videoId":"abcdefghijk","title":"Ông đi qua bà đi lại","author":"sora is dabest"}};</script>
        <script>var ytInitialData = {"continuation":"recommendations",
            "liveChatRenderer":{"continuations":[{"reloadContinuationData":{"continuation":"live-chat"}}]}};</script>
    "#;

	#[test]
	fn selects_chat_continuation_and_rejects_replay() {
		let page = LivePage::try_from(WATCH).unwrap();
		assert_eq!(page.video_id.as_str(), "abcdefghijk");
		assert_eq!(page.title.as_deref(), Some("Ông đi qua bà đi lại"));
		assert_eq!(page.channel.as_deref(), Some("sora is dabest"));
		assert_eq!(page.continuation, "live-chat");
		let replay =
			WATCH.replace("\"liveChatRenderer\":{", "\"liveChatRenderer\":{\"isReplay\": true,");
		assert!(matches!(LivePage::try_from(replay.as_str()), Err(YouTubeError::Ended)));
		let no_chat = WATCH.replace("liveChatRenderer", "recommendationsRenderer");
		assert!(matches!(LivePage::try_from(no_chat.as_str()), Err(YouTubeError::NoLiveChat)));
	}
}
