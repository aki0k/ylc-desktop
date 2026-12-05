//! Vietnamese-aware multi-form text normalization for comment moderation.

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
use ylc_core::TextSpan;

/// A single alphanumeric token extracted from normalized text alongside its raw byte span.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct NormalizedToken {
	/// Token in `exact` (NFC lowercase, diacritic-preserving) form.
	pub exact:  String,
	/// Token in `folded` (diacritic-stripped, `đ` mapped to `d`) form.
	pub folded: String,
	/// Corresponding UTF-8 byte span in the original input text.
	pub span:   TextSpan,
}

/// Three normalized forms of a comment text plus word tokens and raw span mappings.
///
/// Matching mode is selected per rule because stripping Vietnamese diacritics globally
/// collides with common safe words (`các`/`cặc`, `lon`/`lồn`, `đi`/`đĩ`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NormalizedText {
	raw:            String,
	exact:          String,
	exact_spans:    Vec<(usize, TextSpan)>,
	folded:         String,
	folded_spans:   Vec<(usize, TextSpan)>,
	squashed:       String,
	squashed_spans: Vec<(usize, TextSpan)>,
	tokens:         Vec<NormalizedToken>,
}

impl NormalizedText {
	/// Computes the `exact`, `folded`, and `squashed` representations and word tokens for `input`.
	#[must_use]
	pub fn new(input: &str) -> Self {
		let exact_chars = build_exact_chars(input);
		let (exact, exact_spans) = materialize_chars(&exact_chars);

		let folded_chars = build_folded_chars(&exact_chars);
		let (folded, folded_spans) = materialize_chars(&folded_chars);

		let squashed_chars = build_squashed_chars(&folded_chars);
		let (squashed, squashed_spans) = materialize_chars(&squashed_chars);

		let tokens = extract_tokens(&exact_chars);

		Self {
			raw: input.to_owned(),
			exact,
			exact_spans,
			folded,
			folded_spans,
			squashed,
			squashed_spans,
			tokens,
		}
	}

	/// Normalizes `input` into the `exact` form (NFC lowercase with runs of 3+ repeated letters collapsed).
	#[must_use]
	pub fn normalize_exact(input: &str) -> String {
		let exact_chars = build_exact_chars(input);
		exact_chars.into_iter().map(|(ch, _)| ch).collect()
	}

	/// Normalizes `input` into the `folded` form (`exact` with diacritics removed and `đ` mapped to `d`).
	#[must_use]
	pub fn normalize_folded(input: &str) -> String {
		let exact_chars = build_exact_chars(input);
		let folded_chars = build_folded_chars(&exact_chars);
		folded_chars.into_iter().map(|(ch, _)| ch).collect()
	}

	/// Normalizes `input` into the `squashed` form (`folded` with leet substitutions and
	/// separators between single alphanumeric characters removed).
	#[must_use]
	pub fn normalize_squashed(input: &str) -> String {
		let exact_chars = build_exact_chars(input);
		let folded_chars = build_folded_chars(&exact_chars);
		let squashed_chars = build_squashed_chars(&folded_chars);
		squashed_chars.into_iter().map(|(ch, _)| ch).collect()
	}

	/// Returns whether byte range `start..end` inside `haystack` begins and ends on word boundaries.
	#[must_use]
	pub fn is_word_boundary(haystack: &str, start: usize, end: usize) -> bool {
		if start > end
			|| end > haystack.len()
			|| !haystack.is_char_boundary(start)
			|| !haystack.is_char_boundary(end)
		{
			return false;
		}
		let before_ok =
			start == 0 || haystack[..start].chars().next_back().is_none_or(|ch| !ch.is_alphanumeric());
		let after_ok = end == haystack.len()
			|| haystack[end..].chars().next().is_none_or(|ch| !ch.is_alphanumeric());
		before_ok && after_ok
	}

	/// Returns the original unmodified input string.
	#[must_use]
	pub fn raw(&self) -> &str { &self.raw }

	/// Returns the `exact` form (NFC lowercase, repeated letters collapsed).
	#[must_use]
	pub fn exact(&self) -> &str { &self.exact }

	/// Returns the `folded` form (`exact` with diacritics stripped and `đ` mapped to `d`).
	#[must_use]
	pub fn folded(&self) -> &str { &self.folded }

	/// Returns the `squashed` form (`folded` with leet map applied and single-letter separators removed).
	#[must_use]
	pub fn squashed(&self) -> &str { &self.squashed }

	/// Returns the extracted alphanumeric tokens in original order.
	#[must_use]
	pub fn tokens(&self) -> &[NormalizedToken] { &self.tokens }

	/// Maps a byte span in [`Self::exact`] back to the corresponding UTF-8 byte span in [`Self::raw`].
	#[must_use]
	pub fn exact_span_to_raw(&self, start: usize, end: usize) -> Option<TextSpan> {
		map_span_to_raw(&self.exact_spans, start, end)
	}

	/// Maps a byte span in [`Self::folded`] back to the corresponding UTF-8 byte span in [`Self::raw`].
	#[must_use]
	pub fn folded_span_to_raw(&self, start: usize, end: usize) -> Option<TextSpan> {
		map_span_to_raw(&self.folded_spans, start, end)
	}

	/// Maps a byte span in [`Self::squashed`] back to the corresponding UTF-8 byte span in [`Self::raw`].
	#[must_use]
	pub fn squashed_span_to_raw(&self, start: usize, end: usize) -> Option<TextSpan> {
		map_span_to_raw(&self.squashed_spans, start, end)
	}
}

fn build_exact_chars(input: &str) -> Vec<(char, TextSpan)> {
	let mut clusters: Vec<(char, TextSpan)> = Vec::with_capacity(input.len());
	let mut iter = input.char_indices().peekable();

	while let Some((start, first)) = iter.next() {
		let mut end = start + first.len_utf8();
		while let Some(&(next_idx, next_ch)) = iter.peek() {
			if is_combining_mark(next_ch) {
				end = next_idx + next_ch.len_utf8();
				iter.next();
			} else {
				break;
			}
		}

		let cluster = &input[start..end];
		let span = TextSpan { start, end };
		for nfc_ch in cluster.nfc() {
			for lower_ch in nfc_ch.to_lowercase() {
				clusters.push((lower_ch, span));
			}
		}
	}

	collapse_repeated_letters(&clusters)
}

fn base_letter(ch: char) -> char {
	if ch == 'đ' || ch == 'Đ' {
		return ch;
	}
	let mut decomposed = ch.to_string();
	// NFD puts the base scalar value first.
	decomposed = decomposed.nfd().collect();
	decomposed.chars().next().unwrap_or(ch)
}

fn collapse_repeated_letters(chars: &[(char, TextSpan)]) -> Vec<(char, TextSpan)> {
	let mut out = Vec::with_capacity(chars.len());
	let mut idx = 0;

	while idx < chars.len() {
		let (ch, span) = chars[idx];
		if !ch.is_alphabetic() {
			out.push((ch, span));
			idx += 1;
			continue;
		}

		let mut same_end = idx + 1;
		while same_end < chars.len() && chars[same_end].0 == ch {
			same_end += 1;
		}

		if same_end - idx >= 3 {
			let merged = TextSpan { start: span.start, end: chars[same_end - 1].1.end };
			out.push((ch, merged));
			idx = same_end;
			continue;
		}

		// Handle Vietnamese vowel elongation typed with a leading toned vowel followed by
		// plain base vowels (for example, "quáaaaa" -> "quá").
		let base = base_letter(ch);
		if base != ch {
			let mut ext_end = same_end;
			while ext_end < chars.len() && chars[ext_end].0 == base {
				ext_end += 1;
			}
			if ext_end - idx >= 3 {
				let merged = TextSpan { start: span.start, end: chars[ext_end - 1].1.end };
				out.push((ch, merged));
				idx = ext_end;
				continue;
			}
		}

		out.extend_from_slice(&chars[idx..same_end]);
		idx = same_end;
	}

	out
}

fn fold_char(ch: char, out: &mut Vec<char>) {
	if ch == 'đ' || ch == 'Đ' {
		out.push('d');
		return;
	}
	for decomposed in ch.to_string().nfd() {
		if !is_combining_mark(decomposed) {
			out.push(decomposed);
		}
	}
}

fn build_folded_chars(exact_chars: &[(char, TextSpan)]) -> Vec<(char, TextSpan)> {
	let mut out = Vec::with_capacity(exact_chars.len());
	let mut scratch = Vec::with_capacity(4);
	for &(ch, span) in exact_chars {
		scratch.clear();
		fold_char(ch, &mut scratch);
		for &folded_ch in &scratch {
			out.push((folded_ch, span));
		}
	}
	out
}

const fn map_leet(ch: char) -> char {
	match ch {
		'0' => 'o',
		'1' => 'i',
		'3' => 'e',
		'4' | '@' => 'a',
		'$' | '5' => 's',
		'7' => 't',
		other => other,
	}
}

enum Segment {
	Alnum(Vec<(char, TextSpan)>),
	Sep(Vec<(char, TextSpan)>),
}

fn build_squashed_chars(folded_chars: &[(char, TextSpan)]) -> Vec<(char, TextSpan)> {
	let mut segments: Vec<Segment> = Vec::new();
	for &(ch, span) in folded_chars {
		let mapped = map_leet(ch);
		if mapped.is_alphanumeric() {
			if let Some(Segment::Alnum(buf)) = segments.last_mut() {
				buf.push((mapped, span));
			} else {
				segments.push(Segment::Alnum(vec![(mapped, span)]));
			}
		} else if let Some(Segment::Sep(buf)) = segments.last_mut() {
			buf.push((mapped, span));
		} else {
			segments.push(Segment::Sep(vec![(mapped, span)]));
		}
	}

	let mut squashed = Vec::with_capacity(folded_chars.len());
	for (idx, segment) in segments.iter().enumerate() {
		match segment {
			Segment::Alnum(chars) => squashed.extend_from_slice(chars),
			Segment::Sep(chars) => {
				let between_single_alnum = idx > 0
					&& idx + 1 < segments.len()
					&& matches!(&segments[idx - 1], Segment::Alnum(prev) if prev.len() == 1)
					&& matches!(&segments[idx + 1], Segment::Alnum(next) if next.len() == 1);
				if !between_single_alnum {
					squashed.extend_from_slice(chars);
				}
			}
		}
	}

	collapse_repeated_letters(&squashed)
}

fn extract_tokens(exact_chars: &[(char, TextSpan)]) -> Vec<NormalizedToken> {
	let mut tokens = Vec::new();
	let mut idx = 0;
	let mut scratch = Vec::with_capacity(4);

	while idx < exact_chars.len() {
		if !exact_chars[idx].0.is_alphanumeric() {
			idx += 1;
			continue;
		}
		let start_idx = idx;
		while idx < exact_chars.len() && exact_chars[idx].0.is_alphanumeric() {
			idx += 1;
		}
		let slice = &exact_chars[start_idx..idx];
		let mut exact = String::with_capacity(slice.len());
		let mut folded = String::with_capacity(slice.len());
		for &(ch, _) in slice {
			exact.push(ch);
			scratch.clear();
			fold_char(ch, &mut scratch);
			for &fch in &scratch {
				folded.push(fch);
			}
		}
		let span = TextSpan { start: slice[0].1.start, end: slice[slice.len() - 1].1.end };
		tokens.push(NormalizedToken { exact, folded, span });
	}

	tokens
}

fn materialize_chars(chars: &[(char, TextSpan)]) -> (String, Vec<(usize, TextSpan)>) {
	let mut text = String::with_capacity(chars.len());
	let mut spans = Vec::with_capacity(chars.len());
	for &(ch, span) in chars {
		spans.push((text.len(), span));
		text.push(ch);
	}
	(text, spans)
}

fn map_span_to_raw(map: &[(usize, TextSpan)], start: usize, end: usize) -> Option<TextSpan> {
	if start >= end {
		return None;
	}
	let first_idx = map.partition_point(|&(off, _)| off < start);
	let last_exclusive = map.partition_point(|&(off, _)| off < end);
	if first_idx >= last_exclusive {
		return None;
	}
	Some(TextSpan { start: map[first_idx].1.start, end: map[last_exclusive - 1].1.end })
}
