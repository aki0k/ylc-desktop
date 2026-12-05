use std::{convert::Infallible, future::{Ready, ready}, time::Duration};

use axum::{extract::{Query, State, ws::{Message, WebSocket, WebSocketUpgrade}}, http::{HeaderMap, HeaderValue, StatusCode, Uri, header}, response::{IntoResponse, Response, sse::{Event, KeepAlive, Sse}}};
use bytes::Bytes;
use futures::{StreamExt as _, stream::FuturesUnordered};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{application::{EventStream, StreamMessage, rpc_service::decode}, controller::AppState, domain::{ApiError, SessionId, SubscribeOptions, rpc::{MAX_RPC_BYTES, RpcRequest, RpcResponse}}, infrastructure::ChatHub};

/// Initial WebSocket subscription encoded in the request URL.
#[derive(Default, Deserialize)]
pub struct WsQuery {
	topics:    Option<String>,
	snapshot:  Option<String>,
	since_seq: Option<u64>,
	session:   Option<SessionId>,
}

impl WsQuery {
	fn options(self) -> Result<SubscribeOptions, ApiError> {
		let invalid = || ApiError::bad_request("rpc.invalid_params", json!({}));
		let mut opts = SubscribeOptions {
			since_seq: self.since_seq,
			session: self.session,
			..SubscribeOptions::default()
		};
		if let Some(topics) = self.topics {
			opts.topics = topics
				.split(',')
				.filter(|item| !item.is_empty())
				.map(|topic| decode(Value::String(topic.to_owned())))
				.collect::<Result<_, _>>()?;
		}
		if let Some(snapshot) = self.snapshot {
			opts.include_snapshot = match snapshot.as_str() {
				"1" | "true" => true,
				"0" | "false" => false,
				_ => return Err(invalid()),
			};
		}
		if !opts.valid() {
			return Err(invalid());
		}
		Ok(opts)
	}
}

fn allowed_origin(headers: &HeaderMap) -> bool {
	let Some(origin) = headers.get(header::ORIGIN) else { return true };
	let Some(uri) = origin.to_str().ok().and_then(|text| text.parse::<Uri>().ok()) else {
		return false;
	};
	let Some(authority) = uri.authority() else { return false };
	let host = authority.host().trim_matches(['[', ']']);
	let loopback = host.eq_ignore_ascii_case("localhost")
		|| host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
	loopback
		&& matches!(uri.scheme_str(), Some("http" | "https"))
		&& headers
			.get(header::HOST)
			.and_then(|value| value.to_str().ok())
			.is_some_and(|value| authority.as_str().eq_ignore_ascii_case(value))
}

fn request(raw: &str) -> Result<RpcRequest, (Value, ApiError)> {
	if raw.len() > MAX_RPC_BYTES {
		return Err((
			Value::Null,
			ApiError::new(
				StatusCode::PAYLOAD_TOO_LARGE,
				"rpc.payload_too_large",
				json!({ "limit": MAX_RPC_BYTES }),
			),
		));
	}
	let value = serde_json::from_str::<Value>(raw)
		.map_err(|_| (Value::Null, ApiError::bad_request("rpc.parse_error", json!({}))))?;
	let id = value.get("id").filter(|id| id.is_number() || id.is_string()).cloned();
	let null_id = value.get("id").is_some_and(Value::is_null);
	let valid_id = value.get("id").is_none() || null_id || id.is_some();
	let invalid =
		|| (id.clone().unwrap_or(Value::Null), ApiError::bad_request("rpc.invalid_request", json!({})));
	let mut req: RpcRequest = serde_json::from_value(value).map_err(|_| invalid())?;
	if req.jsonrpc != "2.0" || !valid_id {
		return Err(invalid());
	}
	// Explicit null IDs still receive a response, unlike notifications with no ID.
	if req.id.is_none() && null_id {
		req.id = Some(Value::Null);
	}
	if !req.params.is_object() {
		return Err((
			req.id.unwrap_or(Value::Null),
			ApiError::bad_request("rpc.invalid_params", json!({})),
		));
	}
	Ok(req)
}

/// Axum handler serving live event streams over SSE (`GET /api/events`) and WebSocket (`GET /api/ws`).
pub struct SseController;

impl SseController {
	/// Interval between keep-alive pings (`15s`).
	pub const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(15);

	/// Opens a bounded SSE stream whose concurrency permit is held until the response body drops.
	///
	/// # Errors
	///
	/// Returns `503 Service Unavailable` (`server.busy`) when all stream subscriber slots are occupied.
	pub fn events(State(state): State<AppState>) -> Ready<Result<Response, ApiError>> {
		ready(Self::open_events(&state))
	}

	/// Upgrades `GET /api/ws` to a live WebSocket stream backed by the same bounded [`crate::StreamService`].
	///
	/// Unlike HTTP/1.1 SSE, `WebSocket` connections use a separate browser socket pool so keeping
	/// many tabs open never starves normal HTTP API or page requests.
	///
	/// # Errors
	///
	/// Returns `503 Service Unavailable` (`server.busy`) when all stream subscriber slots are occupied.
	#[expect(clippy::needless_pass_by_value, reason = "Axum header extractor takes ownership")]
	pub fn ws(
		ws: WebSocketUpgrade,
		State(state): State<AppState>,
		headers: HeaderMap,
		query: Query<WsQuery>,
	) -> Ready<Result<Response, ApiError>> {
		ready(Self::upgrade(ws, state, &headers, query.0))
	}

	fn upgrade(
		ws: WebSocketUpgrade,
		state: AppState,
		headers: &HeaderMap,
		query: WsQuery,
	) -> Result<Response, ApiError> {
		if !allowed_origin(headers) {
			return Err(ApiError::new(StatusCode::FORBIDDEN, "rpc.invalid_origin", json!({})));
		}
		let (stream, _) =
			state.stream().open_stream_with(state.shutdown().clone(), query.options()?)?;
		Ok(
			ws.max_message_size(2 * MAX_RPC_BYTES)
				.max_frame_size(2 * MAX_RPC_BYTES)
				.on_upgrade(move |socket| Self::serve_ws(socket, stream, state)),
		)
	}

	fn open_events(state: &AppState) -> Result<Response, ApiError> {
		let stream = state.stream().open_stream(state.shutdown().clone())?;
		let sse_stream = stream.map(|msg| Ok::<Event, Infallible>(Self::encode_event(msg)));

		let mut response = Sse::new(sse_stream)
			.keep_alive(KeepAlive::new().interval(Self::KEEP_ALIVE_INTERVAL).text("ping"))
			.into_response();

		response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
		response
			.headers_mut()
			.insert(header::HeaderName::from_static("x-accel-buffering"), HeaderValue::from_static("no"));
		Ok(response)
	}

	async fn serve_ws(mut socket: WebSocket, mut stream: EventStream<ChatHub>, state: AppState) {
		let shutdown = state.shutdown();
		let write_timeout = state.stream().write_timeout();
		let mut calls = FuturesUnordered::new();
		let mut ping_interval = tokio::time::interval(Self::KEEP_ALIVE_INTERVAL);
		ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
		// Consume the immediate first tick so the first Ping fires after KEEP_ALIVE_INTERVAL.
		ping_interval.tick().await;

		loop {
			tokio::select! {
				() = shutdown.cancelled() => {
					let _ = Self::send_ws(&mut socket, Message::Close(None), write_timeout).await;
					break;
				}
				incoming = socket.recv(), if calls.len() < 4 => {
					match incoming {
						Some(Ok(Message::Ping(payload))) => {
							if !Self::send_ws(&mut socket, Message::Pong(payload), write_timeout).await {
								break;
							}
						}
						Some(Ok(Message::Text(raw))) => {
							let response = match request(raw.as_str()) {
								Ok(req) if req.method == "stream.subscribe" => {
									let result = decode::<SubscribeOptions>(req.params).and_then(|opts| {
										if !opts.valid() {
											return Err(ApiError::bad_request("rpc.invalid_params", json!({})));
										}
										let result = state.stream().replace_subscription(&mut stream, shutdown.clone(), opts);
										Ok(json!(result))
									});
									req.id.map(|id| RpcResponse::new(id, result))
								}
								Ok(req) => {
									let rpc = state.rpc();
									calls.push(async move {
										let mut req = req;
										let id = req.id.take();
										let (value, permit) = match rpc.dispatch(req).await {
											Ok((value, permit)) => (Ok(value), permit),
											Err(error) => (Err(error), None),
										};
										id.map(|id| (RpcResponse::new(id, value), permit))
									});
									None
								}
								Err((id, err)) => Some(RpcResponse::new(id, Err(err))),
							};
							if let Some(response) = response
								&& !Self::send_rpc(&mut socket, &response, write_timeout).await
							{
								break;
							}
						}
						Some(Ok(Message::Binary(_) | Message::Pong(_))) => {}
						Some(Ok(Message::Close(_)) | Err(_)) | None => break,
					}
				}
				response = calls.next(), if !calls.is_empty() => {
					if let Some(Some((response, _permit))) = response
						&& !Self::send_rpc(&mut socket, &response, write_timeout).await
					{
						break;
					}
				}
				maybe_msg = stream.next() => {
					let Some(msg) = maybe_msg else {
						let _ = Self::send_ws(&mut socket, Message::Close(None), write_timeout).await;
						break;
					};
					let frame = Self::encode_ws_frame(&msg);
					if !Self::send_ws(&mut socket, Message::text(frame), write_timeout).await {
						break;
					}
				}
				_ = ping_interval.tick() => {
					if !Self::send_ws(&mut socket, Message::Ping(Bytes::new()), write_timeout).await {
						break;
					}
				}
			}
		}
	}

	async fn send_ws(socket: &mut WebSocket, message: Message, timeout: Duration) -> bool {
		matches!(tokio::time::timeout(timeout, socket.send(message)).await, Ok(Ok(())))
	}

	async fn send_rpc(socket: &mut WebSocket, response: &RpcResponse, timeout: Duration) -> bool {
		let Ok(encoded) = serde_json::to_string(response) else { return false };
		Self::send_ws(socket, Message::text(encoded), timeout).await
	}

	fn encode_ws_frame(msg: &StreamMessage) -> String {
		match msg {
			StreamMessage::Status(snapshot) => {
				let data = serde_json::to_string(snapshot).unwrap_or_else(|_| "{}".to_owned());
				format!("{{\"event\":\"status\",\"data\":{data}}}")
			}
			StreamMessage::Chat(envelope) => {
				format!("{{\"event\":\"chat\",\"data\":{}}}", envelope.payload)
			}
			StreamMessage::Replay(envelope) => {
				format!("{{\"event\":\"chat\",\"replay\":true,\"data\":{}}}", envelope.payload)
			}
			StreamMessage::Tts(cue) => {
				let data = serde_json::to_string(cue).unwrap_or_else(|_| "{}".to_owned());
				format!("{{\"event\":\"tts\",\"data\":{data}}}")
			}
			StreamMessage::Resync(resync) => {
				let data = serde_json::to_string(resync).unwrap_or_else(|_| "{}".to_owned());
				format!("{{\"event\":\"resync\",\"data\":{data}}}")
			}
		}
	}

	fn encode_event(msg: StreamMessage) -> Event {
		match msg {
			StreamMessage::Status(snapshot) => {
				let data = serde_json::to_string(&snapshot).unwrap_or_else(|_| "{}".to_owned());
				Event::default().event("status").data(data)
			}
			StreamMessage::Chat(envelope) | StreamMessage::Replay(envelope) => {
				Event::default().event("chat").id(envelope.seq.to_string()).data(envelope.payload.as_ref())
			}
			StreamMessage::Tts(cue) => {
				let data = serde_json::to_string(&cue).unwrap_or_else(|_| "{}".to_owned());
				Event::default().event("tts").data(data)
			}
			StreamMessage::Resync(resync) => {
				let data = serde_json::to_string(&resync).unwrap_or_else(|_| "{}".to_owned());
				Event::default().event("resync").data(data)
			}
		}
	}
}
