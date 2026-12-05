use serde::{Deserialize, Serialize};
use ylc_core::{ChatEvent, MembershipKind};

use crate::{AmountSpeech, CloudVoice, TtsLang};

/// Preferred speech synthesis backend configured by the user.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TtsProviderChoice {
	/// Unofficial Google Translate TTS endpoint (no API key required).
	#[default]
	GoogleTranslate,
	/// Official Google Cloud Text-to-Speech API (requires user API key).
	GoogleCloud,
}

/// Configuration controlling which events are read aloud and how they are phrased.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)]
pub struct TtsRules {
	/// Master switch enabling or disabling text-to-speech composition.
	pub enabled:               bool,
	/// Spoken output language for templates and currency amounts.
	pub lang:                  TtsLang,
	/// Primary synthesis provider choice.
	pub provider:              TtsProviderChoice,
	/// Whether Google Cloud TTS falls back to Google Translate TTS on failure.
	pub fallback_to_translate: bool,
	/// Preferred Google Cloud voice name.
	pub voice:                 String,
	/// Whether paid Super Chat messages are eligible for TTS.
	pub read_super_chat:       bool,
	/// Whether gift membership purchases are eligible for TTS.
	pub read_gift_purchase:    bool,
	/// Minimum Super Chat amount in VND; non-VND currencies bypass this threshold.
	pub min_amount_vnd:        u64,
	/// Maximum cleaned characters kept from a viewer's Super Chat message.
	pub max_message_chars:     usize,
	/// Overlay playback volume in `[0.0, 1.0]`.
	pub volume:                f32,
	/// Speaking rate multiplier passed to the provider or player.
	pub rate:                  f32,
	/// Template for Super Chat utterances (`{name}`, `{amount}`, `{message}`).
	pub super_chat_template:   String,
	/// Template for gift membership utterances (`{name}`, `{count}`).
	pub gift_template:         String,
	/// Case-insensitive substrings that prevent an utterance from being spoken.
	pub blocked_words:         Vec<String>,
}

impl TtsRules {
	/// Default character limit for cleaned Super Chat messages.
	pub const DEFAULT_MAX_MESSAGE_CHARS: usize = 150;
	/// Default minimum Super Chat amount in VND (`₫20.000`).
	pub const DEFAULT_MIN_AMOUNT_VND: u64 = 20_000;
	/// Default speaking rate multiplier.
	pub const DEFAULT_RATE: f32 = 1.0;
	/// Default overlay playback volume.
	pub const DEFAULT_VOLUME: f32 = 0.9;

	/// Returns the built-in Super Chat template for `lang`.
	#[must_use]
	pub const fn default_super_chat_template(lang: TtsLang) -> &'static str {
		match lang {
			TtsLang::Vi => "{name} donate {amount}. {message}",
			TtsLang::En => "{name} donated {amount}. {message}",
		}
	}

	/// Returns the built-in gift membership template for `lang`.
	#[must_use]
	pub const fn default_gift_template(lang: TtsLang) -> &'static str {
		match lang {
			TtsLang::Vi => "{name} tặng {count} gói hội viên",
			TtsLang::En => "{name} gifted {count} memberships",
		}
	}

	/// Builds default rules tuned for the given spoken language.
	#[must_use]
	pub fn for_lang(lang: TtsLang) -> Self {
		Self {
			enabled: true,
			lang,
			provider: TtsProviderChoice::GoogleTranslate,
			fallback_to_translate: true,
			voice: CloudVoice::default_for(lang).as_str().to_owned(),
			read_super_chat: true,
			read_gift_purchase: true,
			min_amount_vnd: Self::DEFAULT_MIN_AMOUNT_VND,
			max_message_chars: Self::DEFAULT_MAX_MESSAGE_CHARS,
			volume: Self::DEFAULT_VOLUME,
			rate: Self::DEFAULT_RATE,
			super_chat_template: Self::default_super_chat_template(lang).to_owned(),
			gift_template: Self::default_gift_template(lang).to_owned(),
			blocked_words: Vec::new(),
		}
	}
}

impl Default for TtsRules {
	fn default() -> Self { Self::for_lang(TtsLang::Vi) }
}

/// Composed speech request ready to be queued for synthesis.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct Utterance {
	/// Identifier of the source chat event (or synthetic test identifier).
	pub event_id: String,
	/// Final spoken text ready for synthesis.
	pub text:     String,
	/// Language of the spoken text.
	pub lang:     TtsLang,
}

/// Converts eligible [`ChatEvent`] items into spoken [`Utterance`] values.
#[derive(Clone, Debug, PartialEq)]
pub struct SpeechComposer {
	rules: TtsRules,
}

impl SpeechComposer {
	/// Creates a composer using the supplied rules.
	#[must_use]
	pub const fn new(rules: TtsRules) -> Self { Self { rules } }

	/// Returns the active rules for this composer.
	#[must_use]
	pub const fn rules(&self) -> &TtsRules { &self.rules }

	/// Composes a spoken utterance for eligible Super Chat and gift purchase events.
	///
	/// Returns `None` when TTS is disabled, the event type is ineligible, moderation
	/// denies TTS, a VND amount is below the configured threshold, or a blocked word
	/// matches the author or message.
	#[must_use]
	pub fn compose(&self, event: &ChatEvent) -> Option<Utterance> {
		if !self.rules.enabled {
			return None;
		}
		if event.moderation().is_some_and(|verdict| !verdict.allows_tts()) {
			return None;
		}

		match event {
			ChatEvent::SuperChat(paid) if self.rules.read_super_chat => {
				let amount = AmountSpeech::new(&paid.amount);
				if amount.vnd_value().is_some_and(|vnd| vnd < self.rules.min_amount_vnd) {
					return None;
				}
				let raw_message = paid.inner.plain_text();
				let name = Self::normalize_name(&paid.inner.author.name);
				let message = Self::clean_message(&raw_message, self.rules.max_message_chars);

				if self.contains_blocked_word(&paid.inner.author.name)
					|| self.contains_blocked_word(&name)
					|| self.contains_blocked_word(&raw_message)
					|| self.contains_blocked_word(&message)
				{
					return None;
				}

				let spoken_amount = amount.speak(self.rules.lang);
				let text =
					Self::render_super_chat(&self.rules.super_chat_template, &name, &spoken_amount, &message);
				(!text.is_empty()).then(|| Utterance {
					event_id: paid.inner.id.as_str().to_owned(),
					text,
					lang: self.rules.lang,
				})
			}
			ChatEvent::Membership(membership) if self.rules.read_gift_purchase => {
				let MembershipKind::GiftPurchase { count } = membership.membership else {
					return None;
				};
				let name = Self::normalize_name(&membership.author.name);
				if self.contains_blocked_word(&membership.author.name)
					|| self.contains_blocked_word(&name)
					|| self.contains_blocked_word(&membership.headline)
				{
					return None;
				}
				let count_text = count.unwrap_or(1).to_string();
				let rendered =
					self.rules.gift_template.replace("{name}", &name).replace("{count}", &count_text);
				let text = Self::collapse_spaces(&rendered);
				(!text.is_empty()).then(|| Utterance {
					event_id: membership.id.as_str().to_owned(),
					text,
					lang: self.rules.lang,
				})
			}
			_ => None,
		}
	}

	/// Builds a sample utterance for the control panel test button.
	#[must_use]
	pub fn sample_utterance(&self) -> Utterance {
		let (amount_raw, message) = match self.rules.lang {
			TtsLang::Vi => ("₫50.000", "Donate ly trà sữa"),
			TtsLang::En => ("$5.00", "Thanks for the stream"),
		};
		let amount = AmountSpeech::new(amount_raw).speak(self.rules.lang);
		let text =
			Self::render_super_chat(&self.rules.super_chat_template, "an nguyen", &amount, message);
		Utterance { event_id: "tts-test".to_owned(), text, lang: self.rules.lang }
	}

	/// Normalizes an author handle for speech by dropping leading `@` and turning `.` and `_` into spaces.
	#[must_use]
	pub fn normalize_name(raw: &str) -> String {
		let stripped = raw.trim().trim_start_matches('@');
		let replaced: String =
			stripped.chars().map(|ch| if matches!(ch, '.' | '_') { ' ' } else { ch }).collect();
		Self::collapse_spaces(&replaced)
	}

	/// Cleans a Super Chat message for speech synthesis.
	///
	/// Strips URLs (`http://`, `https://`, `www.`), removes custom emoji shortcodes
	/// (`:word:`), collapses runs of 3 or more repeated characters, normalizes whitespace,
	/// and caps the result to `max_chars` Unicode characters.
	#[must_use]
	pub fn clean_message(raw: &str, max_chars: usize) -> String {
		if max_chars == 0 {
			return String::new();
		}
		let without_urls = Self::strip_urls(raw);
		let without_shortcodes = Self::strip_shortcodes(&without_urls);
		let collapsed_repeats = Self::collapse_repeated_chars(&without_shortcodes);
		let normalized = Self::collapse_spaces(&collapsed_repeats);
		Self::truncate_chars(&normalized, max_chars)
	}

	fn contains_blocked_word(&self, text: &str) -> bool {
		if self.rules.blocked_words.is_empty() || text.is_empty() {
			return false;
		}
		let haystack = text.to_lowercase();
		self.rules.blocked_words.iter().any(|word| {
			let needle = word.trim().to_lowercase();
			!needle.is_empty() && haystack.contains(&needle)
		})
	}

	fn render_super_chat(template: &str, name: &str, amount: &str, message: &str) -> String {
		let filled = if message.is_empty() {
			let without_sep = template
				.replace(". {message}", "")
				.replace(": {message}", "")
				.replace(" - {message}", "")
				.replace(", {message}", "")
				.replace("{message}", "");
			let trimmed = without_sep.trim_end();
			trimmed.strip_suffix('.').unwrap_or(trimmed).to_owned()
		} else {
			template.replace("{message}", message)
		};
		let rendered = filled.replace("{name}", name).replace("{amount}", amount);
		Self::collapse_spaces(&rendered)
	}

	fn strip_urls(input: &str) -> String {
		let mut out = String::with_capacity(input.len());
		let lower = input.to_ascii_lowercase();
		let bytes = lower.as_bytes();
		let mut i = 0;

		while i < input.len() {
			let rest = &lower[i..];
			let at_boundary = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
			let is_url = at_boundary
				&& (rest.starts_with("http://")
					|| rest.starts_with("https://")
					|| rest.starts_with("www."));
			if is_url {
				while i < input.len() {
					let ch = input[i..].chars().next().unwrap_or(' ');
					if ch.is_whitespace() {
						break;
					}
					i += ch.len_utf8();
				}
				out.push(' ');
			} else {
				let ch = input[i..].chars().next().unwrap_or(' ');
				out.push(ch);
				i += ch.len_utf8();
			}
		}

		out
	}

	fn strip_shortcodes(input: &str) -> String {
		let mut out = String::with_capacity(input.len());
		let bytes = input.as_bytes();
		let mut i = 0;

		while i < input.len() {
			if bytes[i] == b':' {
				let prev_is_alnum = i > 0 && bytes[i - 1].is_ascii_alphanumeric();
				if !prev_is_alnum && let Some(end) = Self::match_shortcode(&input[i..]) {
					i += end;
					out.push(' ');
					continue;
				}
			}
			let ch = input[i..].chars().next().unwrap_or(' ');
			out.push(ch);
			i += ch.len_utf8();
		}

		out
	}

	fn match_shortcode(slice: &str) -> Option<usize> {
		let rest = slice.strip_prefix(':')?;
		let close = rest.find(':')?;
		if close == 0 || close > 64 {
			return None;
		}
		let body = &rest[..close];
		let valid_chars = body.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
		let has_letter_or_underscore = body.bytes().any(|b| b.is_ascii_alphabetic() || b == b'_');
		(valid_chars && has_letter_or_underscore).then_some(close + 2)
	}

	fn collapse_repeated_chars(input: &str) -> String {
		let mut out = String::with_capacity(input.len());
		let mut chars = input.chars().peekable();

		while let Some(first) = chars.next() {
			if first.is_ascii_digit() || first.is_whitespace() {
				out.push(first);
				continue;
			}
			let key = Self::repeat_key(first);
			let mut run = vec![first];
			while let Some(&next) = chars.peek() {
				if !next.is_ascii_digit() && !next.is_whitespace() && Self::repeat_key(next) == key {
					run.push(next);
					chars.next();
				} else {
					break;
				}
			}
			if run.len() >= 3 {
				out.push(first);
			} else {
				for ch in run {
					out.push(ch);
				}
			}
		}

		out
	}

	fn repeat_key(ch: char) -> char {
		match ch {
			'a' | 'A' | 'á' | 'Á' | 'à' | 'À' | 'ả' | 'Ả' | 'ã' | 'Ã' | 'ạ' | 'Ạ' | 'ă' | 'Ă' | 'ắ'
			| 'Ắ' | 'ằ' | 'Ằ' | 'ẳ' | 'Ẳ' | 'ẵ' | 'Ẵ' | 'ặ' | 'Ặ' | 'â' | 'Â' | 'ấ' | 'Ấ' | 'ầ' | 'Ầ'
			| 'ẩ' | 'Ẩ' | 'ẫ' | 'Ẫ' | 'ậ' | 'Ậ' => 'a',
			'e' | 'E' | 'é' | 'É' | 'è' | 'È' | 'ẻ' | 'Ẻ' | 'ẽ' | 'Ẽ' | 'ẹ' | 'Ẹ' | 'ê' | 'Ê' | 'ế'
			| 'Ế' | 'ề' | 'Ề' | 'ể' | 'Ể' | 'ễ' | 'Ễ' | 'ệ' | 'Ệ' => 'e',
			'i' | 'I' | 'í' | 'Í' | 'ì' | 'Ì' | 'ỉ' | 'Ỉ' | 'ĩ' | 'Ĩ' | 'ị' | 'Ị' => 'i',
			'o' | 'O' | 'ó' | 'Ó' | 'ò' | 'Ò' | 'ỏ' | 'Ỏ' | 'õ' | 'Õ' | 'ọ' | 'Ọ' | 'ô' | 'Ô' | 'ố'
			| 'Ố' | 'ồ' | 'Ồ' | 'ổ' | 'Ổ' | 'ỗ' | 'Ỗ' | 'ộ' | 'Ộ' | 'ơ' | 'Ơ' | 'ớ' | 'Ớ' | 'ờ' | 'Ờ'
			| 'ở' | 'Ở' | 'ỡ' | 'Ỡ' | 'ợ' | 'Ợ' => 'o',
			'u' | 'U' | 'ú' | 'Ú' | 'ù' | 'Ù' | 'ủ' | 'Ủ' | 'ũ' | 'Ũ' | 'ụ' | 'Ụ' | 'ư' | 'Ư' | 'ứ'
			| 'Ứ' | 'ừ' | 'Ừ' | 'ử' | 'Ử' | 'ữ' | 'Ữ' | 'ự' | 'Ự' => 'u',
			'y' | 'Y' | 'ý' | 'Ý' | 'ỳ' | 'Ỳ' | 'ỷ' | 'Ỷ' | 'ỹ' | 'Ỹ' | 'ỵ' | 'Ỵ' => {
				'y'
			}
			other => other.to_lowercase().next().unwrap_or(other),
		}
	}

	fn collapse_spaces(input: &str) -> String {
		let mut out = String::with_capacity(input.len());
		for part in input.split_whitespace() {
			if !out.is_empty() {
				out.push(' ');
			}
			out.push_str(part);
		}
		out
	}

	fn truncate_chars(input: &str, max_chars: usize) -> String {
		match input.char_indices().nth(max_chars) {
			Some((idx, _)) => input[..idx].trim_end().to_owned(),
			None => input.to_owned(),
		}
	}
}
