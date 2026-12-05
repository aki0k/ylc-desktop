//! Sensitive-topic filter for Vietnamese leaders, Party/State terms, and insult signals.

use aho_corasick::{AhoCorasick, MatchKind};
use serde::{Deserialize, Serialize};
use ylc_core::{Author, TextSpan, TopicGroup};

use crate::{normalize::{NormalizedText, NormalizedToken}, rule::{KeywordRule, MatchMode, RuleParseError}, verdict::{CommentFilter, Findings, SensitiveHit}};

/// Per-group enable flags for [`TopicFilter`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct TopicGroupsConfig {
	/// Detect mentions of national leaders and high offices.
	#[serde(default = "default_true")]
	pub leaders:     bool,
	/// Detect mentions of Party and State institutions and political terms.
	#[serde(default = "default_true")]
	pub party_state: bool,
}

const fn default_true() -> bool { true }

impl Default for TopicGroupsConfig {
	fn default() -> Self { Self { leaders: true, party_state: true } }
}

#[derive(Clone, Debug)]
struct TokenPhrase {
	raw:    String,
	exact:  Vec<String>,
	folded: Vec<String>,
}

impl TokenPhrase {
	fn from_str(raw: &str) -> Option<Self> {
		let normalized = NormalizedText::new(raw);
		let tokens = normalized.tokens();
		if tokens.is_empty() {
			return None;
		}
		let exact = tokens.iter().map(|tok| tok.exact.clone()).collect();
		let folded = tokens.iter().map(|tok| tok.folded.clone()).collect();
		Some(Self { raw: raw.trim().to_owned(), exact, folded })
	}

	fn find_all(&self, haystack: &[NormalizedToken]) -> Vec<(usize, usize, TextSpan)> {
		let len = self.exact.len();
		if len == 0 || haystack.len() < len {
			return Vec::new();
		}
		let mut matches = Vec::new();
		for start in 0..=(haystack.len() - len) {
			let mut is_match = true;
			for offset in 0..len {
				if !token_matches(&haystack[start + offset], &self.exact[offset], &self.folded[offset]) {
					is_match = false;
					break;
				}
			}
			if is_match {
				let end = start + len;
				let span =
					TextSpan { start: haystack[start].span.start, end: haystack[end - 1].span.end };
				matches.push((start, end, span));
			}
		}
		matches
	}
}

#[derive(Debug)]
struct SquashedSet {
	automaton: AhoCorasick,
	terms:     Vec<String>,
}

impl SquashedSet {
	fn build(raw_terms: &[String]) -> Option<Self> {
		let mut patterns = Vec::new();
		let mut terms = Vec::new();
		for raw in raw_terms {
			let squashed = NormalizedText::normalize_squashed(raw);
			if !squashed.is_empty() {
				patterns.push(squashed);
				terms.push(raw.clone());
			}
		}
		if patterns.is_empty() {
			return None;
		}
		let automaton =
			AhoCorasick::builder().match_kind(MatchKind::LeftmostLongest).build(&patterns).ok()?;
		Some(Self { automaton, terms })
	}
}

#[derive(Debug, Default)]
struct InsultMatcher {
	exact:    Option<AhoCorasick>,
	folded:   Option<AhoCorasick>,
	squashed: Option<AhoCorasick>,
}

impl InsultMatcher {
	fn build(rules: &[KeywordRule]) -> Self {
		let mut exact_patterns = Vec::new();
		let mut folded_patterns = Vec::new();
		let mut squashed_patterns = Vec::new();

		for rule in rules {
			let normalized = rule.normalized_pattern();
			if normalized.is_empty() {
				continue;
			}
			match rule.mode {
				MatchMode::Exact | MatchMode::Regex => exact_patterns.push(normalized),
				MatchMode::Folded => folded_patterns.push(normalized),
				MatchMode::Squashed => squashed_patterns.push(normalized),
			}
		}

		Self {
			exact:    build_ac(&exact_patterns),
			folded:   build_ac(&folded_patterns),
			squashed: build_ac(&squashed_patterns),
		}
	}

	fn matches(&self, text: &NormalizedText) -> bool {
		if let Some(ac) = &self.exact
			&& ac
				.find_iter(text.exact())
				.any(|m| NormalizedText::is_word_boundary(text.exact(), m.start(), m.end()))
		{
			return true;
		}
		if let Some(ac) = &self.folded
			&& ac
				.find_iter(text.folded())
				.any(|m| NormalizedText::is_word_boundary(text.folded(), m.start(), m.end()))
		{
			return true;
		}
		if let Some(ac) = &self.squashed
			&& ac
				.find_iter(text.squashed())
				.any(|m| NormalizedText::is_word_boundary(text.squashed(), m.start(), m.end()))
		{
			return true;
		}
		false
	}
}

/// Sensitive-topic filter detecting Vietnamese leaders, Party/State terms,
/// and companion insult signals.
#[derive(Debug, Default)]
pub struct TopicFilter {
	groups:               TopicGroupsConfig,
	leader_titles:        Vec<TokenPhrase>,
	leader_fullnames:     Vec<TokenPhrase>,
	leader_names:         Vec<TokenPhrase>,
	leader_nicknames:     Option<SquashedSet>,
	party_state_phrases:  Vec<TokenPhrase>,
	party_state_squashed: Option<SquashedSet>,
	insults:              InsultMatcher,
}

impl TopicFilter {
	/// Maximum number of intervening tokens allowed between a `title:` and a `name:` match.
	pub const MAX_TITLE_NAME_GAP: usize = 3;

	/// Parses a sectioned `vi-sensitive.txt` document and compiles the filter.
	///
	/// Supported sections: `[leaders]`, `[party_state]`, and `[insults]`.
	///
	/// # Errors
	/// Returns [`RuleParseError`] on unknown section headers or malformed lines.
	pub fn parse(input: &str, groups: TopicGroupsConfig) -> Result<Self, RuleParseError> {
		let mut section: Option<Section> = None;
		let mut leader_titles = Vec::new();
		let mut leader_fullnames = Vec::new();
		let mut leader_names = Vec::new();
		let mut leader_nickname_raw = Vec::new();
		let mut party_state_phrases = Vec::new();
		let mut party_state_squashed_raw = Vec::new();
		let mut insult_rules = Vec::new();

		for (idx, line) in input.lines().enumerate() {
			let line_no = idx + 1;
			let trimmed = line.trim();
			if trimmed.is_empty() || trimmed.starts_with('#') {
				continue;
			}

			if let Some(header) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
				section = Some(Section::parse(header.trim(), line_no)?);
				continue;
			}

			let Some(active) = section else {
				continue;
			};

			match active {
				Section::Leaders => {
					if let Some(rest) = trimmed.strip_prefix("title:") {
						if let Some(phrase) = TokenPhrase::from_str(rest) {
							leader_titles.push(phrase);
						}
					} else if let Some(rest) = trimmed.strip_prefix("fullname:") {
						if let Some(phrase) = TokenPhrase::from_str(rest) {
							leader_fullnames.push(phrase);
						}
					} else if let Some(rest) = trimmed.strip_prefix("name:") {
						if let Some(phrase) = TokenPhrase::from_str(rest) {
							leader_names.push(phrase);
						}
					} else if let Some(rest) = trimmed.strip_prefix("nickname:") {
						let cleaned = rest.trim();
						if !cleaned.is_empty() {
							leader_nickname_raw.push(cleaned.to_owned());
						}
					} else if let Some(phrase) = TokenPhrase::from_str(trimmed) {
						leader_fullnames.push(phrase);
					}
				}
				Section::PartyState => {
					if let Some(rest) = trimmed.strip_prefix('!') {
						let cleaned = rest.trim();
						if !cleaned.is_empty() {
							party_state_squashed_raw.push(cleaned.to_owned());
						}
					} else if let Some(phrase) = TokenPhrase::from_str(trimmed.trim_start_matches('~')) {
						party_state_phrases.push(phrase);
					}
				}
				Section::Insults => {
					if let Some(rule) = KeywordRule::parse_line(trimmed)? {
						insult_rules.push(rule);
					}
				}
			}
		}

		Ok(Self {
			groups,
			leader_titles,
			leader_fullnames,
			leader_names,
			leader_nicknames: SquashedSet::build(&leader_nickname_raw),
			party_state_phrases,
			party_state_squashed: SquashedSet::build(&party_state_squashed_raw),
			insults: InsultMatcher::build(&insult_rules),
		})
	}

	/// Returns the active topic group toggles.
	#[must_use]
	pub const fn groups(&self) -> TopicGroupsConfig { self.groups }

	fn check_leaders(&self, text: &NormalizedText, out: &mut Findings) {
		let tokens = text.tokens();

		for phrase in &self.leader_fullnames {
			for (_, _, span) in phrase.find_all(tokens) {
				out.sensitive_hits.push(SensitiveHit {
					group: TopicGroup::Leaders,
					term:  phrase.raw.clone(),
					span:  Some(span),
				});
			}
		}

		let mut title_hits: Vec<(&TokenPhrase, usize, usize, TextSpan)> = Vec::new();
		for title in &self.leader_titles {
			for (ts, te, span) in title.find_all(tokens) {
				title_hits.push((title, ts, te, span));
			}
		}

		if !title_hits.is_empty() {
			for name in &self.leader_names {
				for (ns, ne, name_span) in name.find_all(tokens) {
					for &(title, ts, te, title_span) in &title_hits {
						let within_window = (ns >= te && ns - te <= Self::MAX_TITLE_NAME_GAP)
							|| (ts >= ne && ts - ne <= Self::MAX_TITLE_NAME_GAP);
						if within_window {
							let combined = TextSpan {
								start: title_span.start.min(name_span.start),
								end:   title_span.end.max(name_span.end),
							};
							out.sensitive_hits.push(SensitiveHit {
								group: TopicGroup::Leaders,
								term:  format!("{} {}", title.raw, name.raw),
								span:  Some(combined),
							});
						}
					}
				}
			}
		}

		if let Some(nicknames) = &self.leader_nicknames {
			check_squashed_set(nicknames, TopicGroup::Leaders, text, out);
		}
	}

	fn check_group_phrases(
		phrases: &[TokenPhrase],
		squashed: Option<&SquashedSet>,
		group: TopicGroup,
		text: &NormalizedText,
		out: &mut Findings,
	) {
		let tokens = text.tokens();
		for phrase in phrases {
			for (_, _, span) in phrase.find_all(tokens) {
				out.sensitive_hits.push(SensitiveHit { group, term: phrase.raw.clone(), span: Some(span) });
			}
		}
		if let Some(set) = squashed {
			check_squashed_set(set, group, text, out);
		}
	}
}

impl CommentFilter for TopicFilter {
	fn check(&self, text: &NormalizedText, _author: &Author, out: &mut Findings) {
		if self.groups.leaders {
			self.check_leaders(text, out);
		}
		if self.groups.party_state {
			Self::check_group_phrases(
				&self.party_state_phrases,
				self.party_state_squashed.as_ref(),
				TopicGroup::PartyState,
				text,
				out,
			);
		}
		if self.insults.matches(text) {
			out.insult_signal = true;
		}
	}
}

#[derive(Clone, Copy, Debug)]
enum Section {
	Leaders,
	PartyState,
	Insults,
}

impl Section {
	fn parse(name: &str, line: usize) -> Result<Self, RuleParseError> {
		match name {
			"leaders" => Ok(Self::Leaders),
			"party_state" => Ok(Self::PartyState),
			"insults" => Ok(Self::Insults),
			other => Err(RuleParseError::InvalidSection { line, section: other.to_owned() }),
		}
	}
}

/// Diacritic-aware token comparison: if the input token carries non-ASCII Vietnamese diacritics,
/// require an exact match so words like `mình`/`lắm`/`làm` never collide with `minh`/`lâm`;
/// if the input token is plain ASCII, match against the folded target so unaccented Vietnamese
/// (such as `thu tuong chinh` or `to lam`) is still detected.
fn token_matches(token: &NormalizedToken, target_exact: &str, target_folded: &str) -> bool {
	if token.exact == target_exact {
		return true;
	}
	token.exact.is_ascii() && token.folded == target_folded
}

fn check_squashed_set(
	set: &SquashedSet,
	group: TopicGroup,
	text: &NormalizedText,
	out: &mut Findings,
) {
	let haystack = text.squashed();
	for mat in set.automaton.find_iter(haystack) {
		if NormalizedText::is_word_boundary(haystack, mat.start(), mat.end()) {
			let term = set.terms[mat.pattern().as_usize()].clone();
			let span = text.squashed_span_to_raw(mat.start(), mat.end());
			out.sensitive_hits.push(SensitiveHit { group, term, span });
		}
	}
}

fn build_ac(patterns: &[String]) -> Option<AhoCorasick> {
	if patterns.is_empty() {
		return None;
	}
	AhoCorasick::builder().match_kind(MatchKind::LeftmostLongest).build(patterns).ok()
}
