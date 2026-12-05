use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Enforcement action produced by comment moderation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModerationAction {
	/// Show the event normally and allow text-to-speech.
	Allow,
	/// Replace matched spans with mask glyphs while keeping the bubble visible.
	Mask,
	/// Hide ordinary messages from the overlay and skip text-to-speech.
	Hide,
	/// Show the message on the overlay, mark it in the reader, and skip text-to-speech.
	Flag,
}

/// Category of a sensitive-topic match.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicGroup {
	/// National leaders and high offices.
	Leaders,
	/// Political party and state institutions.
	PartyState,
}

/// Category of a spam filter match.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpamKind {
	/// Message contains an unauthorized URL or domain link.
	Link,
	/// Plain-text body exceeds the configured character limit.
	LongText,
}

/// Structured reason explaining why a moderation verdict was issued.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ModerationReason {
	/// Matched a profanity rule.
	Profanity,
	/// Author channel is blocked.
	BlockedUser,
	/// Matched a sensitive political or sovereignty topic.
	Sensitive {
		/// Sensitive topic group that matched.
		group:  TopicGroup,
		/// Whether an insult or toxicity signal also fired.
		insult: bool,
	},
	/// Matched link or wall-of-text spam protection.
	Spam {
		/// Specific spam rule that fired.
		spam_kind: SpamKind,
	},
	/// Exceeded an ML toxicity threshold.
	Toxicity,
}

/// UTF-8 byte span within a normalized or plain message string.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct TextSpan {
	/// Inclusive UTF-8 start byte offset.
	pub start: usize,
	/// Exclusive UTF-8 end byte offset.
	pub end:   usize,
}

/// Clamped toxicity probability in `[0.0, 1.0]` with total ordering and hashing.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ToxicityScore(u32);

impl ToxicityScore {
	/// Clamps finite values into `[0.0, 1.0]`, normalizing NaN and `-0.0` to `0.0`.
	#[must_use]
	pub fn new(value: f32) -> Self {
		let clamped = if value.is_nan() { 0.0 } else { value.clamp(0.0, 1.0) };
		let normalized = if clamped == 0.0 { 0.0_f32 } else { clamped };
		Self(normalized.to_bits())
	}

	/// Returns the probability as an `f32` in `[0.0, 1.0]`.
	#[must_use]
	pub const fn get(self) -> f32 { f32::from_bits(self.0) }
}

impl Ord for ToxicityScore {
	fn cmp(&self, other: &Self) -> std::cmp::Ordering { self.get().total_cmp(&other.get()) }
}

impl PartialOrd for ToxicityScore {
	fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(other)) }
}

impl Serialize for ToxicityScore {
	fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
	where
		S: Serializer,
	{
		serializer.serialize_f32(self.get())
	}
}

impl<'de> Deserialize<'de> for ToxicityScore {
	fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
	where
		D: Deserializer<'de>,
	{
		f32::deserialize(deserializer).map(Self::new)
	}
}

/// Moderation decision attached to a chat item or emitted asynchronously as a follow-up.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct ModerationVerdict {
	/// Action to apply on the overlay, reader, and TTS surfaces.
	pub action: ModerationAction,
	/// Primary reason for the action.
	pub reason: ModerationReason,
	/// Matched byte spans used for masking, when applicable.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub spans:  Vec<TextSpan>,
	/// Optional ML toxicity probability.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub score:  Option<ToxicityScore>,
}

impl ModerationVerdict {
	/// Returns `true` only when text-to-speech is permitted to read this item.
	#[must_use]
	pub const fn allows_tts(&self) -> bool { matches!(self.action, ModerationAction::Allow) }
}
