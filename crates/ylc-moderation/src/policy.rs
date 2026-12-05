//! Moderation configuration, sensitive-topic modes, and verdict resolution policy.

use serde::{Deserialize, Serialize};
use ylc_core::{ModerationAction, ModerationReason, ModerationVerdict, SpamKind, TopicGroup};

use crate::{spam::SpamFilter, topic::TopicGroupsConfig, verdict::Findings};

/// Enforcement mode for sensitive political topics.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensitiveTopicMode {
	/// Disable sensitive-topic enforcement.
	Off,
	/// Hide when paired with an insult signal or toxicity >= 0.5; otherwise flag in the reader.
	BlockInsults,
	/// Hide any mention of a configured sensitive entity from the overlay and TTS (default).
	#[default]
	Strict,
}

/// User-editable moderation settings shared across pipeline filters and policy evaluation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[expect(clippy::struct_excessive_bools, reason = "independent user-facing moderation toggles")]
pub struct ModerationConfig {
	/// Master toggle for comment moderation.
	#[serde(default = "default_true")]
	pub enabled:                             bool,
	/// Enable the Vietnamese profanity seed/user list.
	#[serde(default = "default_true")]
	pub enable_vi_profanity:                 bool,
	/// Enable the English profanity seed/user list.
	#[serde(default = "default_true")]
	pub enable_en_profanity:                 bool,
	/// Enable the allowlist of safe phrases that bypass keyword and ML false positives.
	#[serde(default = "default_true")]
	pub enable_allowlist:                    bool,
	/// Enable the user's custom denylist rules.
	#[serde(default = "default_true")]
	pub enable_denylist:                     bool,
	/// Default enforcement action for profanity keyword matches (defaults to `Hide`).
	#[serde(default = "default_profanity_action")]
	pub profanity_action:                    ModerationAction,
	/// Enforcement mode for sensitive political topics (defaults to `Strict`).
	#[serde(default)]
	pub sensitive_mode:                      SensitiveTopicMode,
	/// Independent toggles for each sensitive-topic group.
	#[serde(default)]
	pub topic_groups:                        TopicGroupsConfig,
	/// Auto-block an author for the session after this many hidden sensitive comments (`0` disables).
	#[serde(default = "default_auto_block_threshold")]
	pub auto_block_sensitive_threshold:      u32,
	/// Enable optional ML toxicity scoring when a scorer backend is attached.
	#[serde(default = "default_true")]
	pub ml_enabled:                          bool,
	/// ML toxicity probability at or above which ordinary messages are flagged.
	#[serde(default = "default_toxicity_flag_threshold")]
	pub toxicity_flag_threshold:             f32,
	/// ML toxicity probability at or above which ordinary messages are hidden.
	#[serde(default = "default_toxicity_hide_threshold")]
	pub toxicity_hide_threshold:             f32,
	/// ML toxicity probability that counts as an insult signal on sensitive-topic mentions.
	#[serde(default = "default_sensitive_insult_threshold")]
	pub sensitive_insult_toxicity_threshold: f32,
	/// Hide messages containing unauthorized URLs or domain links (exempts owner/mods).
	#[serde(default = "default_true")]
	pub hide_links:                          bool,
	/// Hide plain-text messages exceeding this character count (`0` disables; excludes emotes).
	#[serde(default = "default_max_message_chars")]
	pub max_message_chars:                   usize,
	/// Milliseconds the overlay holds a comment waiting for an async ML verdict (`0..=1500`).
	#[serde(default = "default_overlay_hold_ms")]
	pub overlay_hold_ms:                     u32,
}

impl ModerationConfig {
	/// Maximum permitted overlay hold window in milliseconds.
	pub const MAX_OVERLAY_HOLD_MS: u32 = 1_500;

	/// Returns [`Self::overlay_hold_ms`] clamped to `0..=1500`.
	#[must_use]
	pub fn clamped_overlay_hold_ms(&self) -> u32 {
		self.overlay_hold_ms.min(Self::MAX_OVERLAY_HOLD_MS)
	}
}

impl Default for ModerationConfig {
	fn default() -> Self {
		Self {
			enabled:                             true,
			enable_vi_profanity:                 true,
			enable_en_profanity:                 true,
			enable_allowlist:                    true,
			enable_denylist:                     true,
			profanity_action:                    ModerationAction::Hide,
			sensitive_mode:                      SensitiveTopicMode::Strict,
			topic_groups:                        TopicGroupsConfig::default(),
			auto_block_sensitive_threshold:      default_auto_block_threshold(),
			ml_enabled:                          true,
			toxicity_flag_threshold:             default_toxicity_flag_threshold(),
			toxicity_hide_threshold:             default_toxicity_hide_threshold(),
			sensitive_insult_toxicity_threshold: default_sensitive_insult_threshold(),
			hide_links:                          true,
			max_message_chars:                   default_max_message_chars(),
			overlay_hold_ms:                     default_overlay_hold_ms(),
		}
	}
}

/// Evaluates [`Findings`] into a final [`ModerationVerdict`] according to priority rules.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Policy {
	config: ModerationConfig,
}

impl Policy {
	/// Creates a policy backed by `config`.
	#[must_use]
	pub const fn new(config: ModerationConfig) -> Self { Self { config } }

	/// Returns the underlying configuration.
	#[must_use]
	pub const fn config(&self) -> &ModerationConfig { &self.config }

	/// Resolves `findings` into an optional [`ModerationVerdict`].
	///
	/// Returns `None` when moderation is disabled or no rule triggers a non-`Allow` action.
	///
	/// Priority order:
	/// 1. Blocked user -> `Hide`.
	/// 2. Profanity -> configured action (default `Hide`), unless a sensitive-topic rule requires
	///    a stricter `Hide`.
	/// 3. Sensitive topic -> `Strict` hides with `insult` flag; `BlockInsults` hides when an insult
	///    signal, profanity hit, or toxicity >= threshold fired, else flags; `Off` ignores.
	/// 4. Toxicity -> `>= hide_threshold` hides, `>= flag_threshold` flags.
	///
	/// For paid events (`is_paid == true`, such as Super Chats), any `Hide` action is downgraded
	/// to `Mask` so amount and author remain visible while the message body is masked and TTS is skipped.
	#[must_use]
	pub fn evaluate(&self, findings: &Findings, is_paid: bool) -> Option<ModerationVerdict> {
		if !self.config.enabled {
			return None;
		}

		// 1. Blocked user always has top priority.
		if findings.blocked_user {
			return Some(apply_paid_rule(
				ModerationVerdict {
					action: ModerationAction::Hide,
					reason: ModerationReason::BlockedUser,
					spans:  Vec::new(),
					score:  findings.toxicity,
				},
				is_paid,
			));
		}

		// 2. Profanity candidate.
		let profanity_candidate = if findings.has_profanity() {
			let action = findings
				.keyword_hits
				.iter()
				.map(|hit| hit.action.unwrap_or(self.config.profanity_action))
				.max_by_key(|&act| action_rank(act))
				.unwrap_or(self.config.profanity_action);
			if action == ModerationAction::Allow {
				None
			} else {
				Some(ModerationVerdict {
					action,
					reason: ModerationReason::Profanity,
					spans: findings.merged_keyword_spans(),
					score: findings.toxicity,
				})
			}
		} else {
			None
		};

		// 3. Sensitive-topic candidate.
		let sensitive_candidate =
			if self.config.sensitive_mode != SensitiveTopicMode::Off && findings.has_sensitive() {
				let group = primary_topic_group(findings);
				let insult = findings.has_insult_signal(self.config.sensitive_insult_toxicity_threshold);
				let action = match self.config.sensitive_mode {
					SensitiveTopicMode::Strict => ModerationAction::Hide,
					SensitiveTopicMode::BlockInsults => {
						if insult {
							ModerationAction::Hide
						} else {
							ModerationAction::Flag
						}
					}
					SensitiveTopicMode::Off => ModerationAction::Allow,
				};
				if action == ModerationAction::Allow {
					None
				} else {
					Some(ModerationVerdict {
						action,
						reason: ModerationReason::Sensitive { group, insult },
						spans: findings.merged_sensitive_spans(),
						score: findings.toxicity,
					})
				}
			} else {
				None
			};

		// 4. Link / wall-of-text spam candidate.
		let spam_candidate = if findings.has_spam() {
			let spam_kind = if findings.spam_hits.iter().any(|hit| hit.kind == SpamKind::Link) {
				SpamKind::Link
			} else {
				SpamKind::LongText
			};
			Some(ModerationVerdict {
				action: ModerationAction::Hide,
				reason: ModerationReason::Spam { spam_kind },
				spans:  findings.merged_spam_spans(),
				score:  findings.toxicity,
			})
		} else {
			None
		};

		// 5. ML toxicity candidate.
		let toxicity_candidate = findings.toxicity.and_then(|score| {
			let value = score.get();
			let action = if value >= self.config.toxicity_hide_threshold {
				ModerationAction::Hide
			} else if value >= self.config.toxicity_flag_threshold {
				ModerationAction::Flag
			} else {
				return None;
			};
			Some(ModerationVerdict {
				action,
				reason: ModerationReason::Toxicity,
				spans: Vec::new(),
				score: Some(score),
			})
		});

		// Resolve candidates by priority (Profanity > Sensitive > Spam > Toxicity), while ensuring
		// a lower-priority Hide is never weakened by a higher-priority Mask/Flag.
		let chosen =
			pick_verdict(profanity_candidate, sensitive_candidate, spam_candidate, toxicity_candidate)?;
		Some(apply_paid_rule(chosen, is_paid))
	}
}

const fn default_true() -> bool { true }
const fn default_profanity_action() -> ModerationAction { ModerationAction::Hide }
const fn default_auto_block_threshold() -> u32 { 2 }
const fn default_toxicity_flag_threshold() -> f32 { 0.55 }
const fn default_toxicity_hide_threshold() -> f32 { 0.80 }
const fn default_sensitive_insult_threshold() -> f32 { 0.5 }
const fn default_max_message_chars() -> usize { SpamFilter::DEFAULT_MAX_MESSAGE_CHARS }
const fn default_overlay_hold_ms() -> u32 { 400 }

const fn action_rank(action: ModerationAction) -> u8 {
	match action {
		ModerationAction::Allow => 0,
		ModerationAction::Flag => 1,
		ModerationAction::Mask => 2,
		ModerationAction::Hide => 3,
	}
}

const fn group_priority(group: TopicGroup) -> u8 {
	if matches!(group, TopicGroup::Leaders) { 2 } else { 1 }
}

fn primary_topic_group(findings: &Findings) -> TopicGroup {
	findings
		.sensitive_hits
		.iter()
		.map(|hit| hit.group)
		.max_by_key(|&group| group_priority(group))
		.unwrap_or(TopicGroup::Leaders)
}

fn pick_verdict(
	profanity: Option<ModerationVerdict>,
	sensitive: Option<ModerationVerdict>,
	spam: Option<ModerationVerdict>,
	toxicity: Option<ModerationVerdict>,
) -> Option<ModerationVerdict> {
	let mut best: Option<ModerationVerdict> = None;
	for candidate in [profanity, sensitive, spam, toxicity].into_iter().flatten() {
		let replace = match &best {
			None => true,
			Some(current) => action_rank(candidate.action) > action_rank(current.action),
		};
		if replace {
			best = Some(candidate);
		}
	}
	best
}

const fn apply_paid_rule(mut verdict: ModerationVerdict, is_paid: bool) -> ModerationVerdict {
	if is_paid && matches!(verdict.action, ModerationAction::Hide) {
		verdict.action = ModerationAction::Mask;
	}
	verdict
}
