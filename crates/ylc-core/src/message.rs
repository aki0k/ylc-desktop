use serde::Serialize;

use crate::{Author, Image, ModerationVerdict};

/// Opaque message identifier scoped to the current session.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(transparent)]
pub struct MessageId(String);

impl MessageId {
	/// Accepts nonblank identifiers up to 256 UTF-8 bytes without rewriting them.
	#[must_use]
	pub fn parse(value: &str) -> Option<Self> {
		(!value.trim().is_empty() && value.len() <= 256).then(|| Self(value.to_owned()))
	}

	/// Returns the raw identifier string.
	#[must_use]
	pub fn as_str(&self) -> &str { &self.0 }
}

/// An ordered segment of message content.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(untagged)]
pub enum MessagePart {
	/// Plain text segment.
	Text {
		/// Original text content.
		text: String,
	},
	/// Unicode emoji segment.
	Emoji {
		/// Unicode sequence or textual fallback.
		emoji: String,
	},
	/// Custom emoji rendered from an image.
	CustomEmoji {
		/// Emoji image and its accessible label.
		custom: Image,
	},
}

impl MessagePart {
	/// Joins plain text and unicode emoji segments into a single string.
	#[must_use]
	pub fn join_plain(parts: &[Self]) -> String {
		let mut out = String::new();
		for part in parts {
			match part {
				Self::Text { text } => out.push_str(text),
				Self::Emoji { emoji } => out.push_str(emoji),
				Self::CustomEmoji { .. } => {}
			}
		}
		out
	}
}

/// Chat text with author data and source timing.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
pub struct ChatMessage {
	/// Stable identifier within this chat.
	pub id:         MessageId,
	/// Sender of the message.
	pub author:     Author,
	/// Unix timestamp in milliseconds, when supplied by the source.
	pub t:          Option<i64>,
	/// Message segments in display order.
	pub parts:      Vec<MessagePart>,
	/// Optional moderation decision attached to this message.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub moderation: Option<ModerationVerdict>,
}

impl ChatMessage {
	/// Joins text and unicode emoji segments into plain text.
	#[must_use]
	pub fn plain_text(&self) -> String { MessagePart::join_plain(&self.parts) }
}
