# YLC Architecture

This document describes crate dependencies, Clean Architecture boundaries, session and resource lifetimes, replay memory budgets, and how to extend YLC with new chat sources.

## Workspace Layout & Dependency Direction

```text
apps/ylc                 Desktop composition root (tao tray, preferences, SQLite, Control API, single-instance probe)
 ├── crates/ylc-server   Clean Architecture HTTP/WebSocket/SSE server, ChatHub, SessionSupervisor, embedded web/dist
 ├── crates/ylc-youtube  YouTubeSource implementing ylc-core::ChatSource (InnerTube Live Chat polling)
 ├── crates/ylc-moderation Chain-of-responsibility comment filters + optional ONNX BatchWorker
 ├── crates/ylc-tts      TtsProvider trait, Translate/Cloud providers, Fallback/Cached/Chunked decorators, queue
 └── crates/ylc-core     Shared domain types, ChatSource/EventSink/RetryPolicy traits, ChatPipeline

web/                     React 19 + Vite 8 + TypeScript 7 MPA built with Bun into web/dist/
```

Dependencies strictly point inward:

- `ylc-core` has zero dependency on HTTP, axum, YouTube, storage, TTS, moderation ML, or GUI crates.
- `ylc-youtube`, `ylc-tts`, `ylc-moderation`, and `ylc-server` each depend on `ylc-core`, never on each other or on `apps/ylc`.
- `apps/ylc` is the sole composition root wiring concrete adapters (`YouTubeSource`, `ModerationPipeline`, `TtsQueue`, `PrefsStore`, `TrayController`) into `ylc-server` via `OverlayServer::with_routes`, `ModerationPort`, and `TtsPort`.

## Clean Architecture in `ylc-server`

`crates/ylc-server/src/` separates four concentric layers:

1. **`domain/`** (framework-free): `SessionId`, `SessionSnapshot`, `SequencedEvent`, `TtsCue`, `ResyncPayload`, `RetentionLimits`, `HistoryBounds`, `HistoryQuery`, `HistoryCursor`, `HistoryPage`, `HubMetrics`, and structured `ApiError` (`{ "code", "params" }`).
2. **`application/`** (framework-free): `ChatStore`, `ModerationPort`, `TtsPort`, `AssetStore` ports, `HistoryService` (4-permit concurrency cap), `StreamService` (32 shared WebSocket/SSE permits with snapshot and resume support), `RpcService` (state, history, and moderation dispatch), and `SessionSupervisor` (serialized single-session lifecycle).
3. **`infrastructure/`**: In-memory `ChatHub` (implements `ylc_core::EventSink` and `ChatStore`) and `WebAssets` (`rust-embed` over `web/dist/`).
4. **`controller/`**: Axum handlers (`StaticController`, `SseController`, `ApiController`), `AppState`, and `OverlayServer` builder.

## Data Flow

```text
YouTubeSource (Live Chat view, adaptive polling) ──▶ ChatPipeline
                                                      │
                                                      ▼
                                               SessionSinkBridge
                                ├── ModerationPipeline ──▶ SQLite audit writer
                                │     └── optional BatchWorker ──▶ verdict updates and audit writer
                                ├── SpeechComposer ──▶ TtsQueue ──▶ ephemeral tts cues
                                └── SessionScopedSink ──▶ ChatHub
                                                            ├── /api/ws ──▶ Control, Overlay, Reader
                                                            ├── /api/events (SSE)
                                                            └── /api/history (HTTP fallback)
```

`YouTubeSource` switches to YouTube’s unfiltered **Live Chat** view when a reload continuation is available. Invalidation polling starts at 1 second and backs off to 2.5 seconds for empty batches. Timed continuations use their own bounded delay. After a rate limit response, polling uses a temporary 2.5-second minimum.

Each tab opens its own `/api/ws` connection. Control subscribes to status. Overlay and Reader subscribe to status, chat, and TTS, with an initial recent chat snapshot. On reconnect they send the last received session and sequence. The server replays missed retained events, or sends a bounded snapshot if the cursor expired or the session changed. Overlay applies snapshot rows on the next animation frame and spreads live bursts across at most 850 ms. Same-session resync keeps visible rows on screen.

The WebSocket carries JSON-RPC requests and responses alongside `status`, `chat`, `tts`, and `resync` notifications. The method table lives in the [RPC dispatcher](../crates/ylc-server/src/application/rpc_service.rs), with subscription changes handled by the [WebSocket controller](../crates/ylc-server/src/controller/sse.rs). Existing HTTP history and moderation routes, SSE, and TTS audio remain available.

## Local Preferences and Moderation Data

`prefs.json` holds UI language, Reader settings, Overlay settings, TTS rules, and moderation settings. The Reader imports legacy browser settings once when its server preferences are still at defaults.

`ylc.db` uses SQLite WAL and stores explicit channel blocks and up to 500 recent `Hide`, `Mask`, and automatic block entries, including original text. Existing explicit channel blocks migrate from `prefs.json` on startup. Auto-block enforcement stays scoped to the current capture session and its audit entries persist. Resetting preferences leaves both database tables intact. Settings supports search, reveal, unblock, and log clearing.


## Resource Lifetimes & Shutdown Guarantees

| Scope | Owner & Resources |
|---|---|
| Process | `App` owns the `tao` main-thread event loop, background Tokio multi-thread runtime, `OverlayServer`, shared `reqwest::Client`, `PrefsStore`, and reusable ONNX `OrtScorer` when `moderation-ml` is enabled. |
| Capture session | `SessionSupervisor` owns a child `CancellationToken`, the poller `JoinHandle`, per-session `TtsQueue` & `AudioStore`, and session-scoped auto-block counters. |
| Replay window | `ChatHub` retains one session's bounded history. Natural `Ended` or `Failed` freezes the monotonic expiry clock so `/reader` can review the final window. Explicit `Stop`, next `Start`, or `Quit` clears retained history and rotates `SessionId`. |
| Connection | Each live WebSocket or SSE stream and each history page holds a semaphore permit until the stream closes or the page is sent. Disconnected sockets release permits immediately without blocking capture. |

Shutdown sequence:

- **`Stop`**: Halts event admission (`begin_stop`), cancels the session token, closes worker channels, and awaits tracked tasks up to a **5-second grace period**. Remaining cancellable async tasks are aborted and joined; blocking tasks finish cooperatively while staying in `stopping` so stale publications are discarded by `SessionScopedSink`.
- **`Quit`**: Rejects new `Start` requests, runs `Stop`, cancels the server token (closing live streams), and joins the server and runtime thread before leaving the `tao` event loop.

## Memory & Overload Budgets

| Surface | Bound |
|---|---|
| Upstream HTTP read (`ylc-youtube`) | 8 MiB live page, 4 MiB chat batch (post-decompression streaming cap) |
| Single normalized event (`ylc-core`, `ylc-server`) | 16 KiB serialized JSON; IDs ≤ 256 UTF-8 bytes; dedup cache 4,096 keys |
| Backend replay ring (`ChatHub`) | Whichever hits first: **10 minutes** (monotonic clock), **20,000 entries**, or **16 MiB** serialized payload |
| Live transport | 32 WebSocket/SSE clients, 2,048-slot chat broadcast, 256-frame buffer per client, 200-entry fallback snapshot, 64 KiB RPC payload limit and up to 4 outstanding RPCs per socket |
| History pages | 4 concurrent responses across HTTP and WebSocket, each capped at 200 events or 512 KiB |
| Moderation storage | Latest 500 log rows, bounded 256-entry writer queue with a warning when full |
| Timeline metadata (`/api/history/bounds`) | At most 120 five-second density buckets and 50 recent highlight markers |
| Moderation (`ylc-moderation`) | Session auto-block table capped at 4,096 channels; ML `BatchWorker` queue capped at 128 jobs (batch ≤ 16 or 150 ms, 1 batch in flight) |
| TTS (`ylc-tts`) | Backlog 20 utterances, dedup 256 IDs, clip cap 1 MiB, shared `AudioStore` budget 8 MiB |
| Reader browser tab (`web/src/entries/reader/`) | 40 visible DOM bubbles, 1,000 buffered entries, 2 MiB working-set payload, 50 paid cards, 1 in-flight history fetch |
| Overlay hold buffer (`web/src/entries/overlay/`) | 128 pending held entries when ML hold is enabled and 64 chat events in the live pacing queue |

## Adding Another `ChatSource` (e.g., Twitch or TikTok)

`ChatPipeline`, `ModerationPipeline`, `TtsQueue`, `ChatHub`, `SessionSupervisor`, and the entire web UI depend only on `ylc_core::ChatSource`:

1. Create a crate (for example `crates/ylc-twitch`) implementing `ylc_core::ChatSource`:
   - `connect(&mut self) -> impl Future<Output = Result<StreamInfo, Self::Error>> + Send`
   - `next_batch(&mut self) -> impl Future<Output = Result<Batch, Self::Error>> + Send`
   - `classify_error(&self, error: &Self::Error) -> SourceFailure`
2. Convert platform events into `ylc_core::ChatEvent` (`Message`, `SuperChat`, `SuperSticker`, `Membership`, `Removed`).
3. Parse the platform target in `apps/ylc/src/controller.rs` and hand the source to `DesktopController::start_custom_session(source, ExponentialBackoff)`. No changes to `ylc-server`, `ylc-moderation`, `ylc-tts`, or `web/` are needed.
