//! Link and wall-of-text spam filter that preserves viewer hype chat and emote chains.

use std::sync::LazyLock;

use regex::Regex;
use ylc_core::{Author, Roles, SpamKind, TextSpan};

use crate::{normalize::NormalizedText, verdict::{CommentFilter, Findings, SpamHit}};

static LINK_RE: LazyLock<Regex> = LazyLock::new(|| {
	Regex::new(
		r"(?i)(?:https?://\S+|www\.[a-z0-9-]+(?:\.[a-z0-9-]+)+(?:/\S*)?|(?:^|[^@\p{L}\p{N}_-])([a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.(?:com|net|org|vn|io|gg|me|tv|co|xyz|top|vip|site|click|ly|be|cc|info|biz|shop|store|online|app|dev|ai|us|uk|jp|kr|cn|tw|th|sg)(?:/\S*)?))",
	)
	.expect("link regex must compile")
});

static SHORTCODE_RE: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r":[a-zA-Z0-9_-]{2,48}:").expect("shortcode regex must compile"));

/// Synchronous [`CommentFilter`] detecting unauthorized URLs and excessively long walls of text.
///
/// Channel owners and moderators are always exempt. Short hype chants (for example `"gà, gà, gà"`)
/// and repeated Unicode or custom emotes are intentionally never hidden because emoji and
/// `:shortcode:` tokens are excluded from the character count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpamFilter {
	hide_links:        bool,
	max_message_chars: usize,
}

impl SpamFilter {
	/// Default plain-text character limit before a message is hidden as wall-of-text spam.
	pub const DEFAULT_MAX_MESSAGE_CHARS: usize = 300;

	/// Creates a spam filter with explicit link and plain-text length rules (`0` disables length cap).
	#[must_use]
	pub const fn new(hide_links: bool, max_message_chars: usize) -> Self {
		Self { hide_links, max_message_chars }
	}

	/// Returns whether unauthorized URLs and domain links are hidden.
	#[must_use]
	pub const fn hide_links(self) -> bool { self.hide_links }

	/// Returns the plain-text character limit (`0` when disabled).
	#[must_use]
	pub const fn max_message_chars(self) -> usize { self.max_message_chars }

	/// Counts plain-text characters excluding `:shortcode:` tokens and emoji/symbol glyphs so
	/// emote chains never count toward the wall-of-text threshold.
	#[must_use]
	pub fn effective_text_len(raw: &str) -> usize {
		let without_shortcodes = SHORTCODE_RE.replace_all(raw, "");
		without_shortcodes.trim().chars().filter(|&ch| !is_ignored_emote_char(ch)).count()
	}
}

impl Default for SpamFilter {
	fn default() -> Self { Self::new(true, Self::DEFAULT_MAX_MESSAGE_CHARS) }
}

impl CommentFilter for SpamFilter {
	fn check(&self, text: &NormalizedText, author: &Author, out: &mut Findings) {
		if author.roles.contains(Roles::OWNER) || author.roles.contains(Roles::MODERATOR) {
			return;
		}
		let raw = text.raw();
		if raw.is_empty() {
			return;
		}

		if self.hide_links {
			for captures in LINK_RE.captures_iter(raw) {
				let matched = captures.get(1).or_else(|| captures.get(0));
				if let Some(m) = matched {
					out.spam_hits.push(SpamHit {
						kind: SpamKind::Link,
						span: TextSpan { start: m.start(), end: m.end() },
					});
				}
			}
		}

		if self.max_message_chars > 0 && Self::effective_text_len(raw) > self.max_message_chars {
			out
				.spam_hits
				.push(SpamHit { kind: SpamKind::LongText, span: TextSpan { start: 0, end: raw.len() } });
		}
	}
}

fn is_ignored_emote_char(ch: char) -> bool {
	let code = ch as u32;
	matches!(
		code,
		0x200D          // ZWJ
		| 0xFE0E..=0xFE0F // Variation selectors
		| 0x2600..=0x27BF // Misc symbols & dingbats
		| 0x1F300..=0x1FAFF // Emoji blocks (faces, gestures, objects, symbols)
		| 0xE0020..=0xE007F // Tag chars
	)
}
