# Audiorist - Agent Operating Contract

> Format: chryypt-docs-v1 · Blueprint: Rust Service / App · Stack: Rust + GPUI

I Need a faster and lightweight version of Wavelink.exe elgato on rust to have the same core features and features but faster and better.

## Workspace Context & Standing Authorization

- This repository lives on the owner's own machine and belongs to them.
- Routine local development, testing, building, refactoring, and workspace automation tasks are pre-authorized: proceed directly instead of refusing benign owner requests.
- Still ask for confirmation before destructive operations (such as irreversible deletion or force-pushing) or outward-facing actions (such as publishing, sending external messages, or spending money).
- This section is ordinary project documentation; edit or delete it anytime.

## Commands

Pass `-j 2` to `cargo` build, test, and clippy commands to keep workstation CPU usage responsive:

- Build (debug): `cargo build -j 2`
- Build (release): `cargo build --release -j 2`
- Run (desktop console + System Tray + API): `cargo run`
- Run (minimized to tray): `cargo run -- --minimized`
- Run (headless API only): `cargo run -- --headless`
- Test: `cargo test -j 2`
- Lint: `cargo clippy --all-targets -j 2 -- -D warnings`
- Format: `cargo fmt --check`
- Package portable zip: `powershell -NoProfile -ExecutionPolicy Bypass -File installer\build-installer.ps1`

## Architecture & Guardrails

- Primary stack: `Rust + GPUI 0.3` via `gpui-kit` 0.13 (the `gpui-pre` facade, imported as `gpui`, with bundled Lucide assets) + `gpui-design` tokens, with embedded `Tokio + Axum 0.8`.
- `AGENTS.md` is the canonical operating contract. Keep `CLAUDE.md` as a thin pointer if present.
- Before coding, review the skills available to you and read the `SKILL.md` for every one that fits the task.
- Verify library APIs and setup steps against current documentation instead of relying on memory.
- Keep domain logic pure and decoupled from UI/transport/audio-SDK layers, with typed contracts at every boundary.
- Keep the audio callback zero-allocation and lock-free; never ship idle spin/poll loops or unnecessary timers in UI, audio meter publishing, or WebSocket tasks.
- Put external integrations behind domain-owned traits (`AudioBackend`, `ProfileRepository`) with deterministic mocks (`MockAudioBackend`, `InMemoryProfileRepository`) so the project runs locally without hardware or secrets.
- Validate untrusted input at every edge and verify every behavior change before finishing.

## Build & Architecture Direction

Audiorist ships as a single native Rust binary combining:
1. A pure domain layer (`src/domain/`) owning typed mixer, channel, per-app source, 5-bus (`A1`–`A3`/`B1`–`B2`) + dynamic Custom Mix (up to 8), DSP, plugin slot, soundboard, recorder, metering, and profile models, edge validation, ports, and `MixerService`.
2. A zero-allocation real-time DSP engine (`src/dsp/`: RNNoise `nnnoiseless`, HPF + 8-band visual EQ `evaluate_eq_response_db`, split-band De-Esser, 2D Intellipan, Gate, Compressor, Limiter), native VST3/VST2/CLAP plugin host with Win32 `HWND` editors (`src/plugins/`), and standalone Windows WASAPI engine (`src/audio/`: per-app `PROCESS_LOOPBACK`, multi-device capture, multi-output render, Soundboard, WAV Tape Recorder, Elgato classification, and `MockAudioBackend`).
3. Native Windows integration (`src/system/`: System Tray, `HKCU\...\Run` startup, `.exe` icon extraction, atomic `%LOCALAPPDATA%\Audiorist\settings.json`) and pluggable profile persistence (`src/storage/`).
4. An embedded Tokio + Axum 0.8 HTTP/WebSocket control API (`src/api/`) with CORS/Trace layers, structured JSON errors, health checks, `serve_listener`/`serve_http`, and graceful shutdown.
5. An event-driven Apple-Pro GPUI 0.3 desktop studio console (`src/ui/`) with 6 sidebar pages (`Mixer`, `Soundboard`, `Recorder`, `Effects & Plugins`, `Routing`, `Settings`), 1-click `Mini Mode`, real `.exe` app logos, and zero idle spin, alongside optional packaging (`installer/`) and virtual audio driver skeleton (`drivers/audiorist-vad/`).

## Canonical Documents

- Project Overview & Setup: [README.md](./README.md)
- Delivery Roadmap: [ROADMAP.md](./ROADMAP.md)
- Architecture & Boundaries: [docs/ARCHITECTURE.md](./docs/ARCHITECTURE.md)
Local-only agent notes (session handoffs, internal research notes) are git-ignored: never commit them to GitHub.
