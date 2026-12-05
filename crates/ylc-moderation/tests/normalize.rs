//! Tests for Vietnamese multi-form text normalization.

use unicode_normalization::UnicodeNormalization;
use ylc_moderation::NormalizedText;

#[test]
fn normalizes_nfc_lowercase_and_repeated_letters() {
	let nfd = "CẶC".nfd().collect::<String>();
	let norm = NormalizedText::new(&nfd);
	assert_eq!(norm.exact(), "cặc");
	assert_eq!(norm.folded(), "cac");

	assert_eq!(NormalizedText::normalize_exact("nguuuu"), "ngu");
	assert_eq!(NormalizedText::normalize_exact("quáaaaa"), "quá");
	assert_eq!(NormalizedText::normalize_exact("quáááá"), "quá");
	assert_eq!(NormalizedText::normalize_exact("đmm"), "đmm");
	assert_eq!(NormalizedText::normalize_exact("book"), "book");
	assert_eq!(NormalizedText::normalize_exact("cứu"), "cứu");
	assert_eq!(NormalizedText::normalize_exact("666"), "666");
}

#[test]
fn folds_vietnamese_diacritics_and_d_stroke() {
	let norm = NormalizedText::new("Đà Nẵng — Các Bạn Đi Chơi");
	assert_eq!(norm.exact(), "đà nẵng — các bạn đi chơi");
	assert_eq!(norm.folded(), "da nang — cac ban di choi");
}

#[test]
fn squashes_single_letter_separators_and_leet_substitutions() {
	assert_eq!(NormalizedText::normalize_squashed("đ.m"), "dm");
	assert_eq!(NormalizedText::normalize_squashed("d m"), "dm");
	assert_eq!(NormalizedText::normalize_squashed("đ-m"), "dm");
	assert_eq!(NormalizedText::normalize_squashed("d_m"), "dm");
	assert_eq!(NormalizedText::normalize_squashed("đ.m mày"), "dm may");
	assert_eq!(NormalizedText::normalize_squashed("v.c.l luôn"), "vcl luon");
	assert_eq!(NormalizedText::normalize_squashed("f.u.c.k"), "fuck");
	assert_eq!(NormalizedText::normalize_squashed("$h1t"), "shit");
	assert_eq!(NormalizedText::normalize_squashed("0134@$57"), "oieaasst");
	assert_eq!(NormalizedText::normalize_squashed("các bạn đi chơi"), "cac ban di choi");
}

#[test]
fn maps_normalized_spans_back_to_valid_raw_substrings() {
	let raw = "Anh Đ.M mày quáaaaa!";
	let norm = NormalizedText::new(raw);

	let dm_pos = norm.squashed().find("dm").expect("squashed should contain dm");
	let dm_span = norm.squashed_span_to_raw(dm_pos, dm_pos + 2).expect("span should map");
	assert_eq!(&raw[dm_span.start..dm_span.end], "Đ.M");

	let qua_pos = norm.exact().find("quá").expect("exact should contain quá");
	let qua_span = norm.exact_span_to_raw(qua_pos, qua_pos + "quá".len()).expect("span should map");
	assert_eq!(&raw[qua_span.start..qua_span.end], "quáaaaa");
}

#[test]
fn checks_word_boundaries_and_extracts_tokens() {
	assert!(NormalizedText::is_word_boundary("dm may", 0, 2));
	assert!(NormalizedText::is_word_boundary("hey dm!", 4, 6));
	assert!(!NormalizedText::is_word_boundary("admin", 1, 3));
	assert!(!NormalizedText::is_word_boundary("class", 2, 5));

	let norm = NormalizedText::new("Thủ tướng, Phạm Minh Chính!");
	let folded: Vec<&str> = norm.tokens().iter().map(|tok| tok.folded.as_str()).collect();
	assert_eq!(folded, vec!["thu", "tuong", "pham", "minh", "chinh"]);
}
