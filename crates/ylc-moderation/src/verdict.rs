//! Moderation findings and the synchronous [`CommentFilter`] trait.

use ylc_core::{Author, ModerationAction, SpamKind, TextSpan, TopicGroup, ToxicityScore};

use crate::{normalize::NormalizedText, rule::MatchMode};

/// A single profanity or keyword rule match produced by [`crate::KeywordFilter`].
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct KeywordHit {
	/// Original pattern string from the matching rule.
	pub pattern: String,
	/// Normalization mode that produced the hit.
	pub mode:    MatchMode,
	/// Optional per-rule action override.
	pub action:  Option<ModerationAction>,
	/// Corresponding UTF-8 byte span in the original comment text.
	pub span:    TextSpan,
}

/// A sensitive-topic entity match produced by [`crate::TopicFilter`].
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SensitiveHit {
	/// Sensitive topic category that matched.
	pub group: TopicGroup,
	/// Matched entity or phrase descriptor.
	pub term:  String,
	/// Optional UTF-8 byte span in the original comment text.
	pub span:  Option<TextSpan>,
}

/// A link or wall-of-text spam match produced by [`crate::SpamFilter`].
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SpamHit {
	/// Category of spam that matched.
	pub kind: SpamKind,
	/// Corresponding UTF-8 byte span in the original comment text.
	pub span: TextSpan,
}

/// Aggregated signals gathered by all filter stages before [`crate::Policy`] evaluation.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Findings {
	/// Whether the author's channel is blocked (explicitly or via session auto-block).
	pub blocked_user:   bool,
	/// Profanity or keyword matches that survived allowlist filtering.
	pub keyword_hits:   Vec<KeywordHit>,
	/// Sensitive political matches.
	pub sensitive_hits: Vec<SensitiveHit>,
	/// Link or wall-of-text spam matches.
	pub spam_hits:      Vec<SpamHit>,
	/// Whether an insult keyword signal fired alongside the text.
	pub insult_signal:  bool,
	/// Optional ML toxicity probability attached asynchronously or during testing.
	pub toxicity:       Option<ToxicityScore>,
}

impl Findings {
	/// Returns whether at least one profanity or keyword rule matched.
	#[must_use]
	pub fn has_profanity(&self) -> bool { !self.keyword_hits.is_empty() }

	/// Returns whether at least one sensitive-topic entity matched.
	#[must_use]
	pub fn has_sensitive(&self) -> bool { !self.sensitive_hits.is_empty() }

	/// Returns whether at least one link or long-text spam rule matched.
	#[must_use]
	pub fn has_spam(&self) -> bool { !self.spam_hits.is_empty() }

	/// Returns whether an insult signal fired via an insult keyword, a profanity hit,
	/// or a toxicity score at or above `toxicity_threshold`.
	#[must_use]
	pub fn has_insult_signal(&self, toxicity_threshold: f32) -> bool {
		self.insult_signal
			|| self.has_profanity()
			|| self.toxicity.is_some_and(|score| score.get() >= toxicity_threshold)
	}

	/// Collects sorted, merged non-overlapping byte spans from all keyword hits.
	#[must_use]
	pub fn merged_keyword_spans(&self) -> Vec<TextSpan> {
		merge_spans(self.keyword_hits.iter().map(|hit| hit.span))
	}

	/// Collects sorted, merged non-overlapping byte spans from sensitive-topic hits.
	#[must_use]
	pub fn merged_sensitive_spans(&self) -> Vec<TextSpan> {
		merge_spans(self.sensitive_hits.iter().filter_map(|hit| hit.span))
	}

	/// Collects sorted, merged non-overlapping byte spans from spam hits.
	#[must_use]
	pub fn merged_spam_spans(&self) -> Vec<TextSpan> {
		merge_spans(self.spam_hits.iter().map(|hit| hit.span))
	}
}

/// Synchronous filter stage in the comment moderation chain of responsibility.
pub trait CommentFilter: Send + Sync + 'static {
	/// Inspects `text` and `author`, recording any matches into `out`.
	fn check(&self, text: &NormalizedText, author: &Author, out: &mut Findings);
}

fn merge_spans(iter: impl Iterator<Item = TextSpan>) -> Vec<TextSpan> {
	let mut spans: Vec<TextSpan> = iter.filter(|span| span.start < span.end).collect();
	spans.sort_unstable_by_key(|span| (span.start, span.end));
	let mut merged: Vec<TextSpan> = Vec::with_capacity(spans.len());
	for span in spans {
		if let Some(last) = merged.last_mut()
			&& span.start <= last.end
		{
			last.end = last.end.max(span.end);
		} else {
			merged.push(span);
		}
	}
	merged
}
