//! Embedded seed moderation lists and `YouTube` Studio export helpers.

use std::collections::HashSet;

use crate::{normalize::NormalizedText, rule::{KeywordRule, MatchMode, ModerationLists}};

/// Embedded default moderation rule files shipped inside `ylc-moderation`.
#[derive(Clone, Copy, Debug)]
pub struct SeedLists;

impl SeedLists {
	/// Default Vietnamese allowlist of known safe phrases.
	pub const ALLOWLIST_VI: &'static str = include_str!("../lists/allowlist-vi.txt");
	/// Default English profanity and slur rules.
	pub const EN_PROFANITY: &'static str = include_str!("../lists/en-profanity.txt");
	/// Default Vietnamese profanity and teencode rules.
	pub const VI_PROFANITY: &'static str = include_str!("../lists/vi-profanity.txt");
	/// Default Vietnamese sensitive-topic rules (`[leaders]`, `[party_state]`, `[insults]`).
	pub const VI_SENSITIVE: &'static str = include_str!("../lists/vi-sensitive.txt");
}

impl ModerationLists {
	/// Builds a [`ModerationLists`] instance pre-populated with the embedded seed files.
	#[must_use]
	pub fn default_seeded() -> Self {
		Self {
			vi_profanity:     SeedLists::VI_PROFANITY.to_owned(),
			en_profanity:     SeedLists::EN_PROFANITY.to_owned(),
			vi_sensitive:     SeedLists::VI_SENSITIVE.to_owned(),
			allowlist_vi:     SeedLists::ALLOWLIST_VI.to_owned(),
			custom_rules:     Vec::new(),
			custom_allowlist: Vec::new(),
		}
	}

	/// Exports plain blocked words and phrases as a comma-separated string ready to paste
	/// into `YouTube` Studio (`Settings -> Community -> Blocked words`).
	///
	/// Regular-expression rules, bare office titles, short given names, and standalone
	/// insult signals are omitted to avoid false positives on `YouTube`'s substring matcher.
	#[must_use]
	pub fn export_youtube_studio_blocked_words(&self) -> String {
		let mut seen = HashSet::new();
		let mut terms = Vec::new();

		let mut push_term = |raw: &str| {
			let cleaned = raw.trim();
			if cleaned.is_empty() {
				return;
			}
			let key = NormalizedText::normalize_exact(cleaned);
			if !key.is_empty() && seen.insert(key) {
				terms.push(cleaned.to_owned());
			}
		};

		for source in [&self.vi_profanity, &self.en_profanity] {
			for line in source.lines() {
				if let Ok(Some(rule)) = KeywordRule::parse_line(line)
					&& rule.mode != MatchMode::Regex
				{
					push_term(&rule.pattern);
				}
			}
		}

		for rule in &self.custom_rules {
			if rule.mode != MatchMode::Regex {
				push_term(&rule.pattern);
			}
		}

		let mut current_section: Option<&str> = None;
		for line in self.vi_sensitive.lines() {
			let trimmed = line.trim();
			if trimmed.is_empty() || trimmed.starts_with('#') {
				continue;
			}
			if let Some(section) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
				current_section = Some(section.trim());
				continue;
			}
			match current_section {
				Some("leaders") => {
					if let Some(full) = trimmed.strip_prefix("fullname:") {
						push_term(full);
					} else if let Some(nick) = trimmed.strip_prefix("nickname:") {
						push_term(nick);
					}
				}
				Some("party_state") => {
					let plain = trimmed.trim_start_matches(['~', '!']);
					push_term(plain);
				}
				_ => {}
			}
		}

		terms.join(", ")
	}
}
