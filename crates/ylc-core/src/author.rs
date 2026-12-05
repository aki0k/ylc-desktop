use serde::{Serialize, Serializer};

/// Canonical channel identifier in the source protocol.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(transparent)]
pub struct ChannelId(String);

impl ChannelId {
	/// Accepts a 24-byte channel ID beginning with `UC` and using URL-safe ASCII.
	#[must_use]
	pub fn parse(value: &str) -> Option<Self> {
		(value.len() == 24
			&& value.starts_with("UC")
			&& value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
		.then(|| Self(value.to_owned()))
	}

	/// Returns the canonical channel identifier.
	#[must_use]
	pub fn as_str(&self) -> &str { &self.0 }
}

/// Set of author roles. JSON encodes a list of lowercase role names.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Roles(u8);

impl Roles {
	/// Paid channel member.
	pub const MEMBER: Self = Self(8);
	/// Chat moderator.
	pub const MODERATOR: Self = Self(2);
	/// Channel owner.
	pub const OWNER: Self = Self(1);
	/// Verified author or artist.
	pub const VERIFIED: Self = Self(4);

	/// Returns whether every requested role is set.
	#[must_use]
	pub const fn contains(self, role: Self) -> bool { self.0 & role.0 == role.0 }

	/// Adds a role to the set.
	pub const fn insert(&mut self, role: Self) { self.0 |= role.0; }
}

impl Serialize for Roles {
	fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
	where
		S: Serializer,
	{
		let roles = [
			(Self::OWNER, "owner"),
			(Self::MODERATOR, "moderator"),
			(Self::VERIFIED, "verified"),
			(Self::MEMBER, "member"),
		];
		serializer
			.collect_seq(roles.into_iter().filter(|(role, _)| self.contains(*role)).map(|(_, name)| name))
	}
}

/// Image reference and optional accessible text.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
pub struct Image {
	/// Remote URL of the image.
	pub url: String,
	/// Text describing the image, if supplied.
	pub alt: Option<String>,
}

/// Badge metadata for a paid channel member.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
pub struct MemberBadge {
	/// Badge art, if supplied.
	pub image:  Option<Image>,
	/// Label associated with the badge.
	pub label:  String,
	/// Membership duration in months when known.
	pub months: Option<u32>,
}

/// Identity and presentation data for a chat author.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
pub struct Author {
	/// Display name or handle reported by the source.
	pub name:       String,
	/// Canonical channel identifier, if available.
	pub channel_id: Option<ChannelId>,
	/// Author profile image, if available.
	pub avatar:     Option<Image>,
	/// Known roles in this chat.
	pub roles:      Roles,
	/// Membership badge, if available.
	pub member:     Option<MemberBadge>,
}
