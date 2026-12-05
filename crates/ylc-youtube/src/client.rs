use std::time::Duration;

use reqwest::{Client, Request, Response, StatusCode};
use serde::Serialize;
use url::Url;

use crate::{LiveTarget, YouTubeError, page::LivePage};

/// Clonable client that shares one HTTP connection pool for page and chat requests.
#[derive(Clone)]
pub struct InnertubeClient {
	http: Client,
}

#[derive(Serialize)]
struct ChatRequest<'a> {
	context:      Context<'a>,
	continuation: &'a str,
}

#[derive(Serialize)]
struct Context<'a> {
	client: WebClient<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebClient<'a> {
	client_version: &'a str,
	client_name:    &'static str,
}

impl InnertubeClient {
	const MAX_CHAT_BYTES: usize = 4 * 1024 * 1024;
	const MAX_PAGE_BYTES: usize = 8 * 1024 * 1024;

	/// Creates a shared connection pool for watch-page and chat requests.
	///
	/// # Errors
	///
	/// Returns a request error if the HTTP client cannot initialize.
	pub fn new() -> Result<Self, YouTubeError> {
		Ok(Self {
			http: Client::builder()
				.user_agent("Mozilla/5.0 (compatible; YLC/0.1)")
				.timeout(Duration::from_secs(15))
				.redirect(reqwest::redirect::Policy::limited(5))
				.build()?,
		})
	}

	pub(crate) async fn fetch_live_page(
		&self,
		target: &LiveTarget,
	) -> Result<LivePage, YouTubeError> {
		let mut url = target.live_url();
		url.query_pairs_mut().append_pair("hl", "en");
		let response = self.http.get(url).send().await?;
		if !response.status().is_success() {
			return Err(YouTubeError::Http(response.status()));
		}
		LivePage::try_from(Self::read_body(response, Self::MAX_PAGE_BYTES).await?.as_str())
	}

	fn chat_request(&self, page: &LivePage) -> Result<Request, YouTubeError> {
		let mut url = Url::parse(LiveTarget::ORIGIN).expect("valid YouTube URL");
		url.set_path("/youtubei/v1/live_chat/get_live_chat");
		url.query_pairs_mut().append_pair("key", &page.api_key);
		Ok(
			self
				.http
				.post(url)
				.json(&ChatRequest {
					context:      Context {
						client: WebClient { client_version: &page.client_version, client_name: "WEB" },
					},
					continuation: &page.continuation,
				})
				.build()?,
		)
	}

	pub(crate) async fn fetch_chat(&self, page: &LivePage) -> Result<String, YouTubeError> {
		let response = self.http.execute(self.chat_request(page)?).await?;
		match response.status() {
			StatusCode::BAD_REQUEST | StatusCode::GONE => Err(YouTubeError::ExpiredContinuation),
			status if !status.is_success() => Err(YouTubeError::Http(status)),
			_ => Self::read_body(response, Self::MAX_CHAT_BYTES).await,
		}
	}

	async fn read_body(mut response: Response, limit: usize) -> Result<String, YouTubeError> {
		if response.content_length().is_some_and(|len| len > limit as u64) {
			return Err(YouTubeError::ResponseTooLarge { limit });
		}
		let mut bytes = Vec::new();
		while let Some(chunk) = response.chunk().await? {
			if chunk.len() > limit - bytes.len() {
				return Err(YouTubeError::ResponseTooLarge { limit });
			}
			bytes.extend_from_slice(&chunk);
		}
		String::from_utf8(bytes).map_err(|_| YouTubeError::InvalidEncoding)
	}
}

#[cfg(test)]
mod tests {
	use ylc_core::VideoId;

	use super::*;

	#[test]
	fn request_matches_upstream() {
		let client = InnertubeClient::new().unwrap();
		let page = LivePage {
			video_id:       VideoId::parse("abcdefghijk").unwrap(),
			title:          None,
			channel:        None,
			api_key:        "test-key".into(),
			client_version: "2.20261204.01.00".into(),
			continuation:   "test-continuation".into(),
		};
		let request = client.chat_request(&page).unwrap();
		assert_eq!(request.method(), reqwest::Method::POST);
		assert_eq!(
			request.url().as_str(),
			"https://www.youtube.com/youtubei/v1/live_chat/get_live_chat?key=test-key"
		);
		assert_eq!(
            request.body().and_then(reqwest::Body::as_bytes).unwrap(),
            br#"{"context":{"client":{"clientVersion":"2.20261204.01.00","clientName":"WEB"}},"continuation":"test-continuation"}"#,
        );
	}
	#[tokio::test]
	async fn rejects_oversized_fixed_and_chunked_responses() {
		for response in [
			"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\nabcdefgh",
			"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\nabcd\r\n4\r\nefgh\r\n0\r\n\r\n",
			"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nabcdefgh",
		] {
			let body = request_fixture(response.as_bytes()).await;
			assert!(matches!(
				InnertubeClient::read_body(body, 5).await,
				Err(YouTubeError::ResponseTooLarge { limit: 5 })
			));
		}
	}

	#[tokio::test]
	async fn accepts_chunked_response_at_the_limit() {
		let body = request_fixture(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n",
        ).await;
		assert_eq!(InnertubeClient::read_body(body, 5).await.unwrap(), "abcde");
	}

	#[tokio::test]
	async fn applies_the_limit_after_decompression() {
		// Gzip encoding of 1 KiB of x bytes.
		let gzip = [
			31, 139, 8, 0, 0, 0, 0, 0, 0, 255, 171, 168, 24, 5, 163, 96, 20, 140, 84, 0, 0, 99, 240, 215,
			72, 0, 4, 0, 0,
		];
		let mut reply = format!(
			"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
			gzip.len()
		)
		.into_bytes();
		reply.extend(gzip);

		let body = request_fixture(&reply).await;
		assert!(matches!(
			InnertubeClient::read_body(body, 64).await,
			Err(YouTubeError::ResponseTooLarge { limit: 64 })
		));
	}

	async fn request_fixture(response: &[u8]) -> Response {
		use std::{io::{BufRead, BufReader, Write}, net::TcpListener, thread};

		let listener = TcpListener::bind("127.0.0.1:0").unwrap();
		let address = listener.local_addr().unwrap();
		let response = response.to_vec();
		let server = thread::spawn(move || {
			let (mut stream, _) = listener.accept().unwrap();
			stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
			for line in BufReader::new(&mut stream).lines() {
				if line.unwrap().is_empty() {
					break;
				}
			}
			stream.write_all(&response).unwrap();
		});

		let client = InnertubeClient::new().unwrap();
		let response = client.http.get(format!("http://{address}/")).send().await.unwrap();
		server.join().unwrap();
		response
	}
}
