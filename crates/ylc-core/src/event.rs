use serde::Serialize;

use crate::{Author, ChatMessage, MembershipEvent, MembershipKind, MessageId, MessagePart, ModerationVerdict, Paid, SessionState, Sticker};

/// Event emitted by the pipeline. JSON uses a top-level `kind` field.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatEvent {
	/// Ordinary chat message.
	Message(ChatMessage),
	/// Paid chat message.
	SuperChat(Paid<ChatMessage>),
	/// Paid sticker.
	SuperSticker(Paid<Sticker>),
	/// Membership announcement.
	Membership(MembershipEvent),
	/// Retracts or removes a previously seen item.
	Removed {
		/// Identifier of the removed item.
		id: MessageId,
	},
	/// Asynchronous moderation update for a previously published item.
	Moderated {
		/// Identifier of the moderated item.
		id:      MessageId,
		/// Final moderation verdict to apply.
		verdict: ModerationVerdict,
	},
	/// Current session state.
	Status(SessionState),
}

impl ChatEvent {
	/// Largest event payload accepted by the pipeline, in serialized JSON bytes.
	pub const MAX_ENCODED_BYTES: usize = 16 * 1024;

	/// Returns the item ID for content, removal, and moderation events.
	#[must_use]
	pub const fn message_id(&self) -> Option<&MessageId> {
		match self {
			Self::Message(message) => Some(&message.id),
			Self::SuperChat(paid) => Some(&paid.inner.id),
			Self::SuperSticker(paid) => Some(&paid.inner.id),
			Self::Membership(event) => Some(&event.id),
			Self::Removed { id } | Self::Moderated { id, .. } => Some(id),
			Self::Status(_) => None,
		}
	}

	/// Returns the author for user-generated chat events.
	#[must_use]
	pub const fn author(&self) -> Option<&Author> {
		match self {
			Self::Message(message) => Some(&message.author),
			Self::SuperChat(paid) => Some(&paid.inner.author),
			Self::SuperSticker(paid) => Some(&paid.inner.author),
			Self::Membership(event) => Some(&event.author),
			Self::Removed { .. } | Self::Moderated { .. } | Self::Status(_) => None,
		}
	}

	/// Returns the source Unix timestamp in milliseconds, when available.
	#[must_use]
	pub const fn timestamp(&self) -> Option<i64> {
		match self {
			Self::Message(message) => message.t,
			Self::SuperChat(paid) => paid.inner.t,
			Self::SuperSticker(paid) => paid.inner.t,
			Self::Membership(event) => event.t,
			Self::Removed { .. } | Self::Moderated { .. } | Self::Status(_) => None,
		}
	}

	/// Returns whether this event represents a paid Super Chat or Super Sticker.
	#[must_use]
	pub const fn is_paid(&self) -> bool { matches!(self, Self::SuperChat(_) | Self::SuperSticker(_)) }

	/// Returns whether this event represents a paid or membership highlight.
	#[must_use]
	pub const fn is_highlight(&self) -> bool {
		matches!(self, Self::SuperChat(_) | Self::SuperSticker(_) | Self::Membership(_))
	}

	/// Extracts plain text body suitable for moderation or preview, when present.
	#[must_use]
	pub fn plain_text(&self) -> Option<String> {
		match self {
			Self::Message(message) => Some(message.plain_text()),
			Self::SuperChat(paid) => Some(paid.inner.plain_text()),
			Self::Membership(event) => match &event.membership {
				MembershipKind::Milestone { parts, .. } => Some(MessagePart::join_plain(parts)),
				_ => None,
			},
			Self::SuperSticker(_) | Self::Removed { .. } | Self::Moderated { .. } | Self::Status(_) => {
				None
			}
		}
	}

	/// Returns the attached moderation verdict, if any.
	#[must_use]
	pub const fn moderation(&self) -> Option<&ModerationVerdict> {
		match self {
			Self::Message(message) => message.moderation.as_ref(),
			Self::SuperChat(paid) => paid.inner.moderation.as_ref(),
			Self::Membership(event) => event.moderation.as_ref(),
			Self::Moderated { verdict, .. } => Some(verdict),
			Self::SuperSticker(_) | Self::Removed { .. } | Self::Status(_) => None,
		}
	}

	/// Attaches or replaces the moderation verdict on message-bearing events.
	pub fn set_moderation(&mut self, verdict: ModerationVerdict) {
		match self {
			Self::Message(message) => message.moderation = Some(verdict),
			Self::SuperChat(paid) => paid.inner.moderation = Some(verdict),
			Self::Membership(event) => event.moderation = Some(verdict),
			Self::Moderated { verdict: current, .. } => *current = verdict,
			Self::SuperSticker(_) | Self::Removed { .. } | Self::Status(_) => {}
		}
	}
}
