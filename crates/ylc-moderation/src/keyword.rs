//! Multi-form Aho-Corasick keyword matcher with word boundaries, allowlist, and regex support.

use std::collections::HashMap;

use aho_corasick::{AhoCorasick, MatchKind};
use regex::Regex;
use ylc_core::{Author, ModerationAction, TextSpan};

use crate::{normalize::NormalizedText, rule::{KeywordRule, MatchMode, ModerationLists, RuleParseError}, verdict::{CommentFilter, Findings, KeywordHit}};

#[derive(Clone, Debug)]
struct FormEntry {
	pattern: String,
	action:  Option<ModerationAction>,
}

#[derive(Debug)]
struct FormMatcher {
	automaton: AhoCorasick,
	entries:   Vec<FormEntry>,
}

impl FormMatcher {
	fn build(rules: &[&KeywordRule], mode: MatchMode) -> Option<Self> {
		let mut index_by_norm: HashMap<String, usize> = HashMap::new();
		let mut norm_patterns: Vec<String> = Vec::new();
		let mut entries: Vec<FormEntry> = Vec::new();

		for rule in rules {
			let normalized = rule.normalized_pattern();
			if normalized.is_empty() {
				continue;
			}
			if let Some(&existing_idx) = index_by_norm.get(&normalized) {
				entries[existing_idx].action =
					stricter_optional_action(entries[existing_idx].action, rule.action);
			} else {
				let idx = norm_patterns.len();
				index_by_norm.insert(normalized.clone(), idx);
				norm_patterns.push(normalized);
				entries.push(FormEntry { pattern: rule.pattern.clone(), action: rule.action });
			}
		}

		if norm_patterns.is_empty() {
			return None;
		}

		let _ = mode;
		let automaton =
			AhoCorasick::builder().match_kind(MatchKind::LeftmostLongest).build(&norm_patterns).ok()?;

		Some(Self { automaton, entries })
	}

	fn find_hits(
		&self,
		haystack: &str,
		mode: MatchMode,
		map_span: impl Fn(usize, usize) -> Option<TextSpan>,
		allow_spans: &[TextSpan],
		out: &mut Vec<KeywordHit>,
	) {
		for mat in self.automaton.find_iter(haystack) {
			let start = mat.start();
			let end = mat.end();
			if !NormalizedText::is_word_boundary(haystack, start, end) {
				continue;
			}
			let Some(raw_span) = map_span(start, end) else {
				continue;
			};
			if overlaps_any(raw_span, allow_spans) {
				continue;
			}
			let entry = &self.entries[mat.pattern().as_usize()];
			out.push(KeywordHit {
				pattern: entry.pattern.clone(),
				mode,
				action: entry.action,
				span: raw_span,
			});
		}
	}
}

#[derive(Debug)]
struct CompiledRegexRule {
	pattern: String,
	regex:   Regex,
	action:  Option<ModerationAction>,
}

/// Profanity and keyword filter backed by per-form Aho-Corasick automata and optional regexes.
#[derive(Debug, Default)]
pub struct KeywordFilter {
	exact:            Option<FormMatcher>,
	folded:           Option<FormMatcher>,
	squashed:         Option<FormMatcher>,
	regexes:          Vec<CompiledRegexRule>,
	allowlist_exact:  Option<AhoCorasick>,
	allowlist_folded: Option<AhoCorasick>,
	rule_count:       usize,
}

impl KeywordFilter {
	/// Creates an empty filter that never matches.
	#[must_use]
	pub fn empty() -> Self { Self::default() }

	/// Compiles a keyword filter from explicit rules and allowlist phrases.
	///
	/// # Errors
	/// Returns [`RuleParseError::InvalidRegex`] if any [`MatchMode::Regex`] rule has an invalid pattern.
	pub fn from_rules(rules: &[KeywordRule], allowlist: &[String]) -> Result<Self, RuleParseError> {
		let mut exact_rules = Vec::new();
		let mut folded_rules = Vec::new();
		let mut squashed_rules = Vec::new();
		let mut regexes = Vec::new();

		for (idx, rule) in rules.iter().enumerate() {
			match rule.mode {
				MatchMode::Exact => exact_rules.push(rule),
				MatchMode::Folded => folded_rules.push(rule),
				MatchMode::Squashed => squashed_rules.push(rule),
				MatchMode::Regex => {
					let regex = Regex::new(&rule.pattern).map_err(|source| RuleParseError::InvalidRegex {
						line: idx + 1,
						pattern: rule.pattern.clone(),
						source,
					})?;
					regexes.push(CompiledRegexRule {
						pattern: rule.pattern.clone(),
						regex,
						action: rule.action,
					});
				}
			}
		}

		let exact = FormMatcher::build(&exact_rules, MatchMode::Exact);
		let folded = FormMatcher::build(&folded_rules, MatchMode::Folded);
		let squashed = FormMatcher::build(&squashed_rules, MatchMode::Squashed);

		let allow_exact_patterns: Vec<String> = allowlist
			.iter()
			.map(|phrase| NormalizedText::normalize_exact(phrase))
			.filter(|phrase| !phrase.is_empty())
			.collect();
		let allow_folded_patterns: Vec<String> = allowlist
			.iter()
			.map(|phrase| NormalizedText::normalize_exact(phrase))
			.filter(|phrase| !phrase.is_empty() && (phrase.contains(' ') || phrase.is_ascii()))
			.map(|phrase| NormalizedText::normalize_folded(&phrase))
			.filter(|phrase| !phrase.is_empty())
			.collect();

		let allowlist_exact = if allow_exact_patterns.is_empty() {
			None
		} else {
			AhoCorasick::builder()
				.match_kind(MatchKind::LeftmostLongest)
				.build(&allow_exact_patterns)
				.ok()
		};
		let allowlist_folded = if allow_folded_patterns.is_empty() {
			None
		} else {
			AhoCorasick::builder()
				.match_kind(MatchKind::LeftmostLongest)
				.build(&allow_folded_patterns)
				.ok()
		};

		Ok(Self {
			exact,
			folded,
			squashed,
			regexes,
			allowlist_exact,
			allowlist_folded,
			rule_count: rules.len(),
		})
	}

	/// Compiles a keyword filter from [`ModerationLists`], honoring per-language toggles.
	///
	/// # Errors
	/// Returns [`RuleParseError`] if any rule line or regex is malformed.
	pub fn from_lists(
		lists: &ModerationLists,
		enable_vi: bool,
		enable_en: bool,
	) -> Result<Self, RuleParseError> {
		Self::from_lists_with_toggles(lists, enable_vi, enable_en, true, true)
	}

	/// Compiles a keyword filter from [`ModerationLists`], honoring language, allowlist, and denylist toggles.
	///
	/// # Errors
	/// Returns [`RuleParseError`] if any rule line or regex is malformed.
	#[expect(clippy::fn_params_excessive_bools, reason = "independent boolean list toggles")]
	pub fn from_lists_with_toggles(
		lists: &ModerationLists,
		enable_vi: bool,
		enable_en: bool,
		enable_allowlist: bool,
		enable_denylist: bool,
	) -> Result<Self, RuleParseError> {
		let mut rules = Vec::new();
		if enable_vi {
			rules.extend(KeywordRule::parse_list(&lists.vi_profanity)?);
		}
		if enable_en {
			rules.extend(KeywordRule::parse_list(&lists.en_profanity)?);
		}
		if enable_denylist {
			rules.extend(lists.custom_rules.iter().cloned());
		}

		let mut allowlist = Vec::new();
		if enable_allowlist {
			allowlist.extend(KeywordRule::parse_allowlist(&lists.allowlist_vi));
			allowlist.extend(lists.custom_allowlist.iter().cloned());
		}

		Self::from_rules(&rules, &allowlist)
	}

	/// Returns the number of configured keyword rules.
	#[must_use]
	pub const fn rule_count(&self) -> usize { self.rule_count }

	/// Returns `true` when the entire trimmed exact normalized message matches an explicit
	/// allowlist entry (used to suppress ML toxicity false positives on benign short phrases
	/// without weakening protection when extra profanity is appended).
	#[must_use]
	pub fn is_allowlisted_message(&self, text: &NormalizedText) -> bool {
		let Some(ac) = &self.allowlist_exact else {
			return false;
		};
		let trimmed = text.exact().trim_matches(|ch: char| !ch.is_alphanumeric());
		if trimmed.is_empty() {
			return false;
		}
		ac.find_iter(trimmed).any(|mat| mat.start() == 0 && mat.end() == trimmed.len())
	}

	fn collect_allow_spans(&self, text: &NormalizedText) -> Vec<TextSpan> {
		let mut spans = Vec::new();
		if let Some(ac) = &self.allowlist_exact {
			let haystack = text.exact();
			for mat in ac.find_iter(haystack) {
				if NormalizedText::is_word_boundary(haystack, mat.start(), mat.end())
					&& let Some(raw_span) = text.exact_span_to_raw(mat.start(), mat.end())
				{
					spans.push(raw_span);
				}
			}
		}
		if let Some(ac) = &self.allowlist_folded {
			let haystack = text.folded();
			for mat in ac.find_iter(haystack) {
				if NormalizedText::is_word_boundary(haystack, mat.start(), mat.end())
					&& let Some(raw_span) = text.folded_span_to_raw(mat.start(), mat.end())
				{
					spans.push(raw_span);
				}
			}
		}
		spans
	}
}

impl CommentFilter for KeywordFilter {
	fn check(&self, text: &NormalizedText, _author: &Author, out: &mut Findings) {
		let allow_spans = self.collect_allow_spans(text);

		if let Some(matcher) = &self.exact {
			matcher.find_hits(
				text.exact(),
				MatchMode::Exact,
				|s, e| text.exact_span_to_raw(s, e),
				&allow_spans,
				&mut out.keyword_hits,
			);
		}
		if let Some(matcher) = &self.folded {
			matcher.find_hits(
				text.folded(),
				MatchMode::Folded,
				|s, e| text.folded_span_to_raw(s, e),
				&allow_spans,
				&mut out.keyword_hits,
			);
		}
		if let Some(matcher) = &self.squashed {
			matcher.find_hits(
				text.squashed(),
				MatchMode::Squashed,
				|s, e| text.squashed_span_to_raw(s, e),
				&allow_spans,
				&mut out.keyword_hits,
			);
		}

		let exact = text.exact();
		for compiled in &self.regexes {
			for mat in compiled.regex.find_iter(exact) {
				if let Some(raw_span) = text.exact_span_to_raw(mat.start(), mat.end())
					&& !overlaps_any(raw_span, &allow_spans)
				{
					out.keyword_hits.push(KeywordHit {
						pattern: compiled.pattern.clone(),
						mode:    MatchMode::Regex,
						action:  compiled.action,
						span:    raw_span,
					});
				}
			}
		}
	}
}

const fn overlaps_any(span: TextSpan, allow_spans: &[TextSpan]) -> bool {
	let mut idx = 0;
	while idx < allow_spans.len() {
		let allow = allow_spans[idx];
		if span.start < allow.end && allow.start < span.end {
			return true;
		}
		idx += 1;
	}
	false
}

const fn action_rank(action: ModerationAction) -> u8 {
	match action {
		ModerationAction::Allow => 0,
		ModerationAction::Flag => 1,
		ModerationAction::Mask => 2,
		ModerationAction::Hide => 3,
	}
}

const fn stricter_optional_action(
	left: Option<ModerationAction>,
	right: Option<ModerationAction>,
) -> Option<ModerationAction> {
	match (left, right) {
		(Some(a), Some(b)) => {
			if action_rank(a) >= action_rank(b) {
				Some(a)
			} else {
				Some(b)
			}
		}
		(Some(a), None) => Some(a),
		(None, Some(b)) => Some(b),
		(None, None) => None,
	}
}
