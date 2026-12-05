//! Integration tests for text chunking and MPEG concatenation.

use std::{fmt, sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}}};

use bytes::Bytes;
use ylc_tts::{Audio, ChunkError, Chunked, TextChunker, TtsProvider};

#[derive(Debug)]
struct DummyError(&'static str);

impl fmt::Display for DummyError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(self.0) }
}

impl std::error::Error for DummyError {}

type Responder = Box<dyn Fn(&str, usize) -> Result<Audio, DummyError> + Send + Sync>;

struct RecordingProvider {
	max_chars: usize,
	calls:     AtomicUsize,
	received:  Mutex<Vec<String>>,
	responder: Responder,
}

impl RecordingProvider {
	fn new<F>(max_chars: usize, responder: F) -> Arc<Self>
	where
		F: Fn(&str, usize) -> Result<Audio, DummyError> + Send + Sync + 'static,
	{
		Arc::new(Self {
			max_chars,
			calls: AtomicUsize::new(0),
			received: Mutex::new(Vec::new()),
			responder: Box::new(responder),
		})
	}

	fn received(&self) -> Vec<String> { self.received.lock().unwrap().clone() }
}

impl TtsProvider for RecordingProvider {
	type Error = DummyError;

	fn max_chars(&self) -> usize { self.max_chars }

	fn synthesize(
		&self,
		text: &str,
	) -> impl std::future::Future<Output = Result<Audio, Self::Error>> + Send {
		let idx = self.calls.fetch_add(1, Ordering::SeqCst);
		self.received.lock().unwrap().push(text.to_owned());
		std::future::ready((self.responder)(text, idx))
	}
}

fn id3v2_tag(payload: &[u8]) -> Vec<u8> {
	let len = payload.len();
	let mut out = vec![
		b'I',
		b'D',
		b'3',
		3,
		0,
		0,
		u8::try_from((len >> 21) & 0x7f).unwrap(),
		u8::try_from((len >> 14) & 0x7f).unwrap(),
		u8::try_from((len >> 7) & 0x7f).unwrap(),
		u8::try_from(len & 0x7f).unwrap(),
	];
	out.extend_from_slice(payload);
	out
}

#[test]
fn splits_at_sentence_clause_word_and_char_boundaries() {
	let sentence_text = "Xin chào mọi người. Cảm ơn bạn rất nhiều! Hẹn gặp lại nhé?";
	let sentence_chunks = TextChunker::new(25).split(sentence_text);
	assert_eq!(sentence_chunks, vec![
		"Xin chào mọi người.",
		"Cảm ơn bạn rất nhiều!",
		"Hẹn gặp lại nhé?"
	]);
	assert!(sentence_chunks.iter().all(|c| c.chars().count() <= 25));

	let clause_text = "một hai ba, bốn năm sáu; bảy tám chín";
	let clause_chunks = TextChunker::new(15).split(clause_text);
	assert_eq!(clause_chunks, vec!["một hai ba,", "bốn năm sáu;", "bảy tám chín"]);
	assert!(clause_chunks.iter().all(|c| c.chars().count() <= 15));

	let word_text = "alpha beta gamma delta epsilon";
	let word_chunks = TextChunker::new(11).split(word_text);
	assert_eq!(word_chunks, vec!["alpha beta", "gamma delta", "epsilon"]);
	assert!(word_chunks.iter().all(|c| c.chars().count() <= 11));

	// Multibyte UTF-8 Vietnamese word longer than max_chars.
	let long_word = "nghiêngngảđôngtâynam";
	let char_chunks = TextChunker::new(6).split(long_word);
	assert!(char_chunks.len() > 1);
	assert!(char_chunks.iter().all(|c| c.chars().count() <= 6));
	assert_eq!(char_chunks.concat(), long_word);
}

#[tokio::test]
async fn chunked_provider_concatenates_mpeg_and_strips_secondary_id3v2() {
	let provider = RecordingProvider::new(15, |_text, idx| {
		let mut bytes = id3v2_tag(b"META");
		let frame = format!("FRAME-{idx}");
		bytes.extend_from_slice(frame.as_bytes());
		Ok(Audio::mpeg(bytes).unwrap())
	});

	let chunked = Chunked::new(Arc::clone(&provider));
	let audio = chunked.synthesize("Một hai ba. Bốn năm sáu. Bảy tám chín.").await.unwrap();

	assert_eq!(provider.received(), vec!["Một hai ba.", "Bốn năm sáu.", "Bảy tám chín."]);

	let mut expected = id3v2_tag(b"META");
	expected.extend_from_slice(b"FRAME-0FRAME-1FRAME-2");
	assert_eq!(audio.bytes().as_ref(), expected.as_slice());
	assert_eq!(audio.mime(), Audio::MPEG_MIME);
}

#[tokio::test]
async fn chunked_provider_rejects_empty_and_oversized_concatenation() {
	let provider = RecordingProvider::new(10, |_text, _idx| {
		// Each chunk returns 600 KiB; two chunks exceed the 1 MiB clip limit.
		Ok(Audio::mpeg(Bytes::from(vec![0xff; 600 * 1024])).unwrap())
	});
	let chunked = Chunked::new(provider);

	assert!(matches!(chunked.synthesize("   ").await, Err(ChunkError::EmptyText)));

	let err = chunked.synthesize("First sentence. Second sentence.").await.unwrap_err();
	assert!(matches!(err, ChunkError::ClipTooLarge { limit: Audio::MAX_CLIP_BYTES }));
	assert_eq!(chunked.error_code(&err), "tts.clip_too_large");
}
