# YLC — YouTube Live Chat Overlay & Slow-Mode Reader

YLC is a lightweight desktop application written in Rust (edition 2024) with an embedded React 19 + TypeScript UI. Double-clicking the binary starts a local loopback server (`127.0.0.1:7878`), places an icon in your system tray, and opens the control panel in your default browser — no terminal, no webview runtime, and no YouTube Data API key required.

## Demo

These previews use sample chat from the design prototypes. Click any preview to open it at its full 2560 × 1440 resolution.

### Home

[![The control panel connects to a sample stream, moves the overlay to the right, and copies the OBS URL.](./docs/media/ylc-home.webp)](./docs/media/ylc-home.webp)

### OBS Overlay

[![Chat bubbles slide into the overlay as a Super Chat triggers a celebration and a new member announcement appears.](./docs/media/ylc-overlay.webp)](./docs/media/ylc-overlay.webp)

### Slow-Mode Reader

[![The Reader scrubs backward on the timeline, switches to quarter-speed playback, and returns to live chat.](./docs/media/ylc-reader.webp)](./docs/media/ylc-reader.webp)

## Features

- **OBS Browser Source Overlay (`/overlay`)**: Transparent chat bubbles that fit the Browser Source, with self-hosted **Lexend Deca** typography (Latin + Vietnamese), custom channel emoji, role badges (Owner, Moderator, Verified, Member), Super Chat (API tier colors + WAAPI celebration), Super Sticker, and membership announcements (new member, milestone, gift purchase, gift redeemed).
- **Slow-Mode Timeline Reader (`/reader`)**: Built for busy streams — pause, scrub through the retained session window (up to 10 minutes), change playback speed (`0.1×` to `8×`), inspect the 5-second density histogram and paid markers, filter messages, merge repeated hype messages (`×N`), and keep an auto-collapsing Super Chat rail updated live even while behind live.
- **Super Chat & Gift Text-to-Speech (TTS)**: Sequential Vietnamese and English narration played through the OBS overlay, defaulting to Google Translate ("Chị Google") with optional Google Cloud Text-to-Speech fallback. Covers VND and 37+ international Super Chat currencies (THB, HKD, NZD, TWD, SGD, AUD, CAD, KRW, JPY, USD, EUR, GBP, etc.).
- **Comment Moderation & Spam Protection**:
  - Diacritic-aware Vietnamese & English keyword filtering (avoids false positives like `các bạn`, `lon nước`, `đi chơi`, catches teencode/obfuscations like `đ.m`, `d m`, `vcl`).
  - Sensitive political topic filter (Leaders & Party/State; default Strict, switchable to Block Insults or Off) with per-session auto-block.
  - Link & wall-of-text spam filter that exempts Owners/Moderators and preserves viewer hype chants (`gà, gà, gà`) and repeated emote chains.
  - Settings can review, reveal, and search recent filtered chat, and manage persistent channel blocks.
  - Optional local ONNX toxicity scoring (`Horizon-Labs/multilingual-toxicity-small`, Apache-2.0, via `ort` `load-dynamic`); degrades cleanly if the runtime or model is absent.
  - Paid Super Chats keep their amount and author visible with offending text masked (`•••`) and TTS skipped.
- **Bilingual UI (Vietnamese & English)**: Stable-key translations with automated key/placeholder parity checks; server returns structured error codes.

## User Guide

### 1. Download and Launch

- **macOS**: Download the `.dmg`, drag **YLC.app** to Applications, and double-click it. Because builds are unsigned, macOS Gatekeeper may warn on first launch — right-click `YLC.app` → **Open** → **Open** (or System Settings → Privacy & Security → **Open Anyway**).
- **Windows**: Run the NSIS/MSI installer and launch **YLC**. Because builds are unsigned, Windows SmartScreen may show a warning — click **More info** → **Run anyway**.

YLC runs as a tray icon (no Dock icon or console window) and opens `http://127.0.0.1:7878/control/` automatically. Launching YLC a second time reuses the running instance and opens the control panel.

### 2. Connect to a Live Stream

1. Paste a YouTube live URL (`youtube.com/watch?v=...`, `youtu.be/...`, `/live/...`), an 11-character video ID, `@handle`, or `UC...` channel ID.
2. Click **Start**. Status switches to **Live** and chat begins streaming within one poll cycle.

### 3. Add the Overlay to OBS

1. In the Control Panel, adjust the text and bubble scale and the maximum number of messages. The outlined preview shows sample chat arriving in a 420 × 300 Browser Source.
2. Click **Copy** to copy the generated `/overlay?...` URL.
3. In OBS Studio, add a **Browser** source and paste the URL. Start with `420 × 300`, then size and position the source in OBS. Tick **Control audio via OBS** to route Super Chat TTS into your audio mix.

### 4. Use the Slow-Mode Reader

Open **Reader** (`/reader/`) on a second monitor. Use `Space` to pause/resume, `←`/`→` to skip 10 seconds, `[`/`]` to adjust playback speed, `L` to jump back to live, and `S` to toggle the Super Chat rail. Reader settings are saved by the app and apply across browsers.

## Developer Guide

### Prerequisites

- **Rust** `1.98+` (edition 2024; see [`rust-toolchain.toml`](./rust-toolchain.toml))
- **Bun** `1.2+` (builds the React 19 + Vite 8 + TypeScript 7 frontend into `web/dist/` for `rust-embed`)
- Optional: `cargo-packager` (`cargo install cargo-packager --locked`) for `.app`/`.dmg`/NSIS/MSI bundles

### Build & Test Locally

```bash
# 1. Build and test the web UI (outputs to web/dist/ embedded by ylc-server)
cd web
bun install
bun run build
bun test
cd ..

# 2. Check, lint, document, and test the Rust workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
cargo test --workspace --doc

# 3. Run the desktop app (set YLC_HEADLESS=1 to run without a tray icon)
cargo run -p ylc

# 4. Build an optimized release binary (includes ML scoring; see below)
cargo build -p ylc --release
```

### Frontend Development with HMR

Run the Rust backend in one terminal (`YLC_HEADLESS=1 cargo run -p ylc`) and Vite in another (`cd web && bun run dev`). Vite proxies HTTP API requests and WebSocket upgrades to `http://127.0.0.1:7878`.

To work on the Reader without a live stream, open `http://localhost:5173/reader/?fixture` with only Vite running. The dev-only fixture in `web/src/dev/reader-fixture.ts` simulates the API and the chat socket in that tab: six minutes of seeded history, then a continuous stream with Super Chats, memberships, repeat bursts, long names, and hidden, flagged and masked messages (two channels start on the block list). It is excluded from production builds.

### ONNX Toxicity Model (`moderation-ml`, on by default)

The `ylc` app builds with the `moderation-ml` feature by default. The model is
`Horizon-Labs/multilingual-toxicity-small`, an int8 ONNX classifier fine-tuned from the
`jhu-clsp/mmBERT-small` backbone. Stage its files and the ONNX Runtime library before building or packaging:

```bash
# Fetch pinned model.onnx + tokenizer.json into apps/ylc/resources/model/
./tools/fetch-model.sh

# Also place the ONNX Runtime library in apps/ylc/resources/ (the script prints where to get it)
cargo build -p ylc --release

# Opt out of ML scoring (keyword, topic, and spam moderation stay active)
cargo build -p ylc --release --no-default-features
```

If the files are missing at runtime, the app keeps running and the Moderation panel shows the model as unavailable,
with the reason. `feature_disabled` means the binary was built without `moderation-ml`.

See [`THIRD_PARTY_NOTICES`](./THIRD_PARTY_NOTICES) for model and dataset licensing terms before redistributing weights.

### Packaging

```bash
cd web && bun run build && cd ..
cargo build -p ylc --release

# macOS: builds YLC.app, ad-hoc signs the whole bundle, and creates the .dmg
./tools/package-macos.sh

# Windows: NSIS and MSI installers
cargo packager --release --config apps/ylc/Packager.toml --formats nsis,wix
```

On macOS, always package with `tools/package-macos.sh`. Plain `cargo packager` leaves only the
executable signed, so a downloaded copy fails Gatekeeper with "YLC.app is damaged".

## Architecture & Credits

- Architecture, Clean Architecture boundaries, resource ownership, and replay limits: [`docs/architecture.md`](./docs/architecture.md).
- Credits and licenses: [`NOTICE`](./NOTICE), [`THIRD_PARTY_NOTICES`](./THIRD_PARTY_NOTICES), and [`LICENSE`](./LICENSE).
