//! Tests for rule parsing, keyword matching, allowlist suppression, and `YouTube` Studio export.

use ylc_core::{Author, ModerationAction, Roles};
use ylc_moderation::{CommentFilter, Findings, KeywordFilter, KeywordRule, MatchMode, ModerationLists, NormalizedText, RuleParseError};

fn anonymous_author() -> Author {
	Author {
		name:       "Viewer".to_owned(),
		channel_id: None,
		avatar:     None,
		roles:      Roles::default(),
		member:     None,
	}
}

fn check_default(text: &str) -> Findings {
	let lists = ModerationLists::default_seeded();
	let filter = KeywordFilter::from_lists(&lists, true, true).expect("seed lists must compile");
	let norm = NormalizedText::new(text);
	let mut findings = Findings::default();
	filter.check(&norm, &anonymous_author(), &mut findings);
	findings
}

#[test]
fn default_seed_list_avoids_vietnamese_diacritic_false_positives() {
	for safe in [
		"các bạn ơi chơi tiếp đi",
		"lon nước ngọt này ngon",
		"đi chơi không mọi người",
		"chủ tịch xã mình hiền lắm",
		"làm cccd ở đâu vậy",
		"admin ơi ghim tin nhắn",
		"class này khó quá",
	] {
		let findings = check_default(safe);
		assert!(
			findings.keyword_hits.is_empty(),
			"expected no keyword hit for `{safe}`, got {:?}",
			findings.keyword_hits
		);
	}
}

#[test]
fn default_seed_list_catches_vietnamese_teencode_and_english_profanity() {
	for bad in [
		"đ.m",
		"d m",
		"đ-m mày",
		"vcl",
		"v.c.l",
		"dm",
		"đmm",
		"cặc",
		"cặcccc",
		"lồn",
		"con đĩ",
		"óc chó",
		"oc cho",
		"đồ ngu",
		"do nguuuu",
		"fuck this",
		"f.u.c.k",
		"$h1t",
	] {
		let findings = check_default(bad);
		assert!(!findings.keyword_hits.is_empty(), "expected keyword hit for `{bad}`");
	}
}

#[test]
fn allowlist_suppresses_overlapping_folded_rule_hits() {
	let rules = vec![KeywordRule::new("cac", MatchMode::Folded)];
	let allowlist = vec!["các bạn".to_owned()];
	let filter = KeywordFilter::from_rules(&rules, &allowlist).expect("rules compile");

	let safe = NormalizedText::new("các bạn khỏe không");
	let mut safe_findings = Findings::default();
	filter.check(&safe, &anonymous_author(), &mut safe_findings);
	assert!(safe_findings.keyword_hits.is_empty());

	let bad = NormalizedText::new("cặc quá");
	let mut bad_findings = Findings::default();
	filter.check(&bad, &anonymous_author(), &mut bad_findings);
	assert_eq!(bad_findings.keyword_hits.len(), 1);
}

#[test]
fn parses_line_prefixes_regex_rules_and_rejects_invalid_syntax() {
	let raw = "\
# Comment line
cặc
~óc chó
!d.m
/sp+a+m+\\d+/
";
	let rules = KeywordRule::parse_list(raw).expect("valid rule list");
	assert_eq!(rules.len(), 4);
	assert_eq!(rules[0], KeywordRule::new("cặc", MatchMode::Exact));
	assert_eq!(rules[1], KeywordRule::new("óc chó", MatchMode::Folded));
	assert_eq!(rules[2], KeywordRule::new("d.m", MatchMode::Squashed));
	assert_eq!(rules[3], KeywordRule::new(r"sp+a+m+\d+", MatchMode::Regex));
	assert_eq!(rules[1].to_line(), "~óc chó");
	assert_eq!(rules[2].to_line(), "!d.m");
	assert_eq!(rules[3].to_line(), r"/sp+a+m+\d+/");

	let filter = KeywordFilter::from_rules(&rules, &[]).expect("regex compiles");
	let text = NormalizedText::new("SPAM123");
	let mut findings = Findings::default();
	filter.check(&text, &anonymous_author(), &mut findings);
	assert_eq!(findings.keyword_hits.len(), 1);
	assert_eq!(findings.keyword_hits[0].mode, MatchMode::Regex);

	assert!(matches!(KeywordRule::parse_line("~"), Err(RuleParseError::EmptyPattern { line: 1 })));
	assert!(matches!(
		KeywordRule::parse_line("/[unclosed/"),
		Err(RuleParseError::InvalidRegex { line: 1, .. })
	));
}

#[test]
fn exports_youtube_studio_blocked_words_cleanly() {
	let mut lists = ModerationLists::default_seeded();
	lists.custom_rules.push(KeywordRule::with_action(
		"spam\\d+",
		MatchMode::Regex,
		ModerationAction::Hide,
	));
	lists.custom_rules.push(KeywordRule::with_action(
		"custombad",
		MatchMode::Exact,
		ModerationAction::Mask,
	));

	let exported = lists.export_youtube_studio_blocked_words();
	assert!(exported.contains("cặc"));
	assert!(exported.contains("vcl"));
	assert!(exported.contains("custombad"));
	assert!(exported.contains("hồ chí minh"));
	assert!(exported.contains("đảng cộng sản"));
	assert!(!exported.contains("spam\\d+"));
	assert!(!exported.contains('~'));
	assert!(!exported.contains('!'));
	assert!(!exported.contains("title:"));
	assert!(!exported.contains("fullname:"));
}
