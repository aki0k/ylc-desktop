use serde::Serialize;

use crate::{Author, MessageId, MessagePart, ModerationVerdict};

/// A membership announcement with author and display data.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
pub struct MembershipEvent {
	/// Stable announcement identifier.
	pub id:         MessageId,
	/// Member, purchaser, or recipient associated with the announcement.
	pub author:     Author,
	/// Unix timestamp in milliseconds, when supplied by the source.
	pub t:          Option<i64>,
	/// Display text reported by the source.
	pub headline:   String,
	/// Membership label, when available.
	pub label:      Option<String>,
	/// Event-specific membership data.
	#[serde(flatten)]
	pub membership: MembershipKind,
	/// Optional moderation decision attached to this announcement.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub moderation: Option<ModerationVerdict>,
}

/// Membership variants, tagged with `variant` in JSON.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(tag = "variant", rename_all = "snake_case")]
pub enum MembershipKind {
	/// A viewer joined or upgraded their membership.
	NewMember,
	/// A member shared a membership milestone.
	Milestone {
		/// Membership duration when recognized, in months.
		months: Option<u32>,
		/// Optional member-written content in display order.
		parts:  Vec<MessagePart>,
	},
	/// A viewer purchased gift memberships.
	GiftPurchase {
		/// Number of memberships purchased, when known.
		count: Option<u32>,
	},
	/// A viewer received a gift membership.
	GiftRedeemed {
		/// Display name of the purchaser when supplied.
		from: Option<String>,
	},
}
