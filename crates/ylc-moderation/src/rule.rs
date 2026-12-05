//! Keyword rule types, line-format parser, and editable list containers.

use regex::Regex;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use ylc_core::ModerationAction;

use crate::normalize::NormalizedText;

/// Normalization form or matcher used to evaluate a [`KeywordRule`].
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchMode {
	/// Match against NFC lowercase text with repeated letters collapsed (diacritic-sensitive).
	#[default]
	Exact,
	/// Match against diacritic-folded text (`đ` mapped to `d`).
	Folded,
	/// Match against squashed text (folded, leet-mapped, single-letter separators removed).
	Squashed,
	/// Match using a regular expression against `exact` normalized text.
	Regex,
}

/// Errors returned when parsing moderation rule or sensitive-topic list files.
#[derive(Debug, Error)]
pub enum RuleParseError {
	/// A rule prefix (`~`, `!`, or `//`) had no pattern after it.
	#[error("line {line}: empty rule pattern")]
	EmptyPattern {
		/// 1-based line number in the source list.
		line: usize,
	},
	/// A `/regex/` rule failed to compile.
	#[error("line {line}: invalid regex `{pattern}`: {source}")]
	InvalidRegex {
		/// 1-based line number in the source list.
		line:    usize,
		/// Raw regular expression pattern without surrounding slashes.
		pattern: String,
		/// Underlying `regex` crate error.
		#[source]
		source:  regex::Error,
	},
	/// An unrecognized `[section]` header appeared in a sensitive-topic list.
	#[error("line {line}: unknown sensitive-topic section `[{section}]`")]
	InvalidSection {
		/// 1-based line number in the source list.
		line:    usize,
		/// Section name inside brackets.
		section: String,
	},
}

/// A single profanity or keyword matching rule.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct KeywordRule {
	/// Raw or normalized pattern text.
	pub pattern: String,
	/// Matching form used to evaluate [`Self::pattern`].
	#[serde(default)]
	pub mode:    MatchMode,
	/// Optional action override; falls back to the policy's default profanity action when `None`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub action:  Option<ModerationAction>,
}

impl KeywordRule {
	/// Creates a rule with the default policy action.
	#[must_use]
	pub fn new(pattern: impl Into<String>, mode: MatchMode) -> Self {
		Self { pattern: pattern.into(), mode, action: None }
	}

	/// Creates a rule with an explicit per-rule action override.
	#[must_use]
	pub fn with_action(
		pattern: impl Into<String>,
		mode: MatchMode,
		action: ModerationAction,
	) -> Self {
		Self { pattern: pattern.into(), mode, action: Some(action) }
	}

	/// Returns the effective action, falling back to `default_action` when no override is set.
	#[must_use]
	pub const fn effective_action(&self, default_action: ModerationAction) -> ModerationAction {
		match self.action {
			Some(action) => action,
			None => default_action,
		}
	}

	/// Normalizes the rule pattern according to [`Self::mode`].
	///
	/// Regex patterns are returned unchanged.
	#[must_use]
	pub fn normalized_pattern(&self) -> String {
		match self.mode {
			MatchMode::Exact => NormalizedText::normalize_exact(&self.pattern),
			MatchMode::Folded => NormalizedText::normalize_folded(&self.pattern),
			MatchMode::Squashed => NormalizedText::normalize_squashed(&self.pattern),
			MatchMode::Regex => self.pattern.clone(),
		}
	}

	/// Parses a single line from a `.txt` rule list.
	///
	/// Blank lines and `#` comments return `Ok(None)`.
	/// Prefixes:
	/// - `~pattern` -> [`MatchMode::Folded`]
	/// - `!pattern` -> [`MatchMode::Squashed`]
	/// - `/pattern/` -> [`MatchMode::Regex`]
	/// - bare `pattern` -> [`MatchMode::Exact`]
	///
	/// # Errors
	/// Returns [`RuleParseError::EmptyPattern`] if a prefix has no pattern, or
	/// [`RuleParseError::InvalidRegex`] if a `/regex/` rule fails to compile.
	pub fn parse_line(line: &str) -> Result<Option<Self>, RuleParseError> {
		Self::parse_line_at(line, 1)
	}

	/// Parses a multi-line `.txt` rule list, reporting 1-based line numbers on error.
	///
	/// # Errors
	/// Returns [`RuleParseError`] on the first malformed rule line.
	pub fn parse_list(input: &str) -> Result<Vec<Self>, RuleParseError> {
		let mut rules = Vec::new();
		for (idx, line) in input.lines().enumerate() {
			if let Some(rule) = Self::parse_line_at(line, idx + 1)? {
				rules.push(rule);
			}
		}
		Ok(rules)
	}

	/// Parses an allowlist `.txt` file into trimmed non-empty phrases, skipping `#` comments.
	#[must_use]
	pub fn parse_allowlist(input: &str) -> Vec<String> {
		input
			.lines()
			.map(str::trim)
			.filter(|line| !line.is_empty() && !line.starts_with('#'))
			.map(str::to_owned)
			.collect()
	}

	/// Formats this rule back into the `.txt` line syntax.
	#[must_use]
	pub fn to_line(&self) -> String {
		match self.mode {
			MatchMode::Exact => self.pattern.clone(),
			MatchMode::Folded => format!("~{}", self.pattern),
			MatchMode::Squashed => format!("!{}", self.pattern),
			MatchMode::Regex => format!("/{}/", self.pattern),
		}
	}

	fn parse_line_at(line: &str, line_no: usize) -> Result<Option<Self>, RuleParseError> {
		let trimmed = line.trim();
		if trimmed.is_empty() || trimmed.starts_with('#') {
			return Ok(None);
		}

		if let Some(rest) = trimmed.strip_prefix('~') {
			let pattern = rest.trim();
			if pattern.is_empty() {
				return Err(RuleParseError::EmptyPattern { line: line_no });
			}
			return Ok(Some(Self::new(pattern, MatchMode::Folded)));
		}

		if let Some(rest) = trimmed.strip_prefix('!') {
			let pattern = rest.trim();
			if pattern.is_empty() {
				return Err(RuleParseError::EmptyPattern { line: line_no });
			}
			return Ok(Some(Self::new(pattern, MatchMode::Squashed)));
		}

		if trimmed.starts_with('/') && trimmed.ends_with('/') && trimmed.len() >= 2 {
			let pattern = &trimmed[1..trimmed.len() - 1];
			if pattern.is_empty() {
				return Err(RuleParseError::EmptyPattern { line: line_no });
			}
			Regex::new(pattern).map_err(|source| RuleParseError::InvalidRegex {
				line: line_no,
				pattern: pattern.to_owned(),
				source,
			})?;
			return Ok(Some(Self::new(pattern, MatchMode::Regex)));
		}

		Ok(Some(Self::new(trimmed, MatchMode::Exact)))
	}
}

/// Editable moderation lists persisted in user settings and hot-reloaded into the pipeline.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModerationLists {
	/// Vietnamese profanity and teencode list in `.txt` rule syntax.
	pub vi_profanity:     String,
	/// English profanity list in `.txt` rule syntax.
	pub en_profanity:     String,
	/// Vietnamese sensitive-topic list sectioned by `[leaders]`, `[party_state]`,
	/// and `[insults]`.
	pub vi_sensitive:     String,
	/// Vietnamese safe-phrase allowlist in `.txt` format.
	pub allowlist_vi:     String,
	/// Optional structured custom rules with explicit modes and per-rule actions.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub custom_rules:     Vec<KeywordRule>,
	/// Optional additional user allowlist phrases.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub custom_allowlist: Vec<String>,
}

impl Default for ModerationLists {
	fn default() -> Self { Self::default_seeded() }
}
