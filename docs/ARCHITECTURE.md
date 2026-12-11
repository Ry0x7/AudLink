# AudLink - Architecture

> Format: chryypt-docs-v1 · Blueprint: Rust Service / App · Stack: Rust + GPUI

## System Overview

AudLink is a 100% standalone, native Windows desktop audio mixer and multi-bus routing engine built in Rust + GPUI 0.3 (`gpui` + `gpui_platform = "0.3.0"`) as a lightweight replacement for Elgato Wave Link, paired with an embedded Tokio + Axum 0.8 local HTTP/WebSocket control API for Stream Deck, hotkeys, and automation.

### Core Performance & Reliability Principles

- **Real-Time Audio Safety**: Zero heap allocations, zero blocking mutexes, zero syscalls, and zero logging inside the audio processing path. State snapshots reach the WASAPI worker over a lock-free SPSC ring buffer (`rtrb`), plugins enter via non-blocking `PluginRack::try_process()` (`try_lock`), and every sample is sanitized against `NaN`, `±Inf`, and subnormals.
- **Zero-Idle-Spin Event-Driven Delivery**: `WasapiAudioBackend` publishes meter & 32-band FFT spectrum updates through `tokio::sync::watch::Sender::send_if_modified`, suppressing notifications when readings stay below the `-60 dBFS` meter floor / `-64 dBFS` spectrum floor or shift by less than visual resolution (`0.5 dB` level / `0.25 dB` GR / `1.0 dB` spectrum). `MixerView` and `/api/v1/ws` await domain `MixerEvent` broadcasts and `watch::Receiver<MeterSnapshot>::changed()`, and `MixerView` further skips `cx.notify()` on meter ticks while onboarding or non-meter pages (`Soundboard`, `Routing`, `Settings`) are active. The only periodic UI timer is a 1 s clock running strictly while WAV recording is active.
- **Minimal Footprint**: Single native binary (`opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = true`, `panic = "abort"`): `14.80 MB` release exe, `62.58 MB` settled desktop working set, `0.0469 s` / 2 s true silent idle CPU delta (`0.0156 s` UI thread).
- **Strict Inward Dependencies**: Domain types, validation rules, and service invariants depend on zero UI, transport, or OS audio SDK crates. External adapters implement domain-owned traits (`AudioBackend`, `ProfileRepository`) with deterministic mocks for headless execution and tests.

## Crate & Module Layout

```text
AudLink/
├── Cargo.toml                    # Rust + GPUI 0.3, Axum 0.8, wasapi 0.28, windows 0.62, nnnoiseless, tray-icon, libloading
├── docs/
│   ├── ARCHITECTURE.md           # Canonical architecture, contracts, and invariants (this file)
│   └── REA_WAVELINK_FINDINGS.md  # Read-only REA analysis of installed Elgato WaveLinkDriver stack
├── drivers/audlink-vad/          # Optional root-enumerated WDK WaveRT 9-endpoint virtual audio driver (ROOT\AUDLINK_VAD)
├── installer/                    # Per-user PowerShell install/uninstall, portable zip bundler, Inno Setup script
├── src/
│   ├── lib.rs                    # Public crate root exporting domain, dsp, audio, plugins, storage, system, api, ui
│   ├── main.rs                   # Entrypoint: CLI flags (--headless/--minimized), settings, audio, Axum API, GPUI app
│   ├── config.rs                 # Environment-driven AUDLINK_* runtime configuration & validation
│   ├── error.rs                  # Structured AudLinkError (thiserror) + HTTP status / error_code mapping
│   ├── domain/
│   │   ├── mod.rs                # Re-exports domain models, presets, validation, ports, and MixerService
│   │   ├── models.rs             # Channels, AudioSource (per-app/device/loopback), 5 buses, CustomMix (<=8), DSP, plugins, soundboard, recorder
│   │   ├── presets.rs            # Pure deterministic 5 Voice Presets & 1-knob Comp/Gate macros
│   │   ├── validation.rs         # Edge validation (finite floats, dB/Hz/Q/ratio/Intellipan bounds, names, path safety)
│   │   ├── ports.rs              # AudioBackend & ProfileRepository traits
│   │   └── service.rs            # MixerService pure domain coordinator, plugin/mix/soundboard/recorder & event broadcaster
│   ├── dsp/
│   │   ├── mod.rs                # Per-channel ChannelDspProcessor (zero-alloc process_block) & evaluate_eq_response_db
│   │   ├── noise_suppressor.rs   # Real-time RNNoise wrapper (nnnoiseless, 48 kHz 480-sample framing)
│   │   ├── biquad.rs             # Biquad filters (HPF + 8-band parametric EQ) & sample sanitization
│   │   ├── de_esser.rs           # Split-band sibilance de-esser
│   │   ├── intellipan.rs         # Voicemeeter Banana 2D Intellipan (Color/Position pad) & Mono downmix
│   │   ├── gate.rs               # Envelope noise gate with attack/hold/release
│   │   ├── compressor.rs         # Feed-forward compressor with makeup gain & GR telemetry
│   │   ├── limiter.rs            # Stereo-linked brickwall peak limiter for output protection
│   │   ├── meter.rs              # Stereo peak/RMS/clipping/gate/GR meter accumulator
│   │   └── spectrum.rs           # Zero-alloc 1024-pt FFT 32-band logarithmic spectrum analyzer (20 Hz–20 kHz)
│   ├── plugins/
│   │   ├── mod.rs                # PluginInstance/PluginEditor traits, non-blocking PluginRack, output sanitization
│   │   ├── scanner.rs            # Multi-format plugin scanner (VST3 bundles, VST2 DLLs, CLAP)
│   │   ├── vst3.rs               # Native Windows x64 VST3 COM host & parameter change queues
│   │   ├── vst2.rs               # Native Windows x64 VST2 host
│   │   ├── clap.rs               # Native CLAP plugin host
│   │   └── editor_window.rs      # Dedicated STA Win32 HWND host thread for plugin GUIs
│   ├── audio/
│   │   ├── mod.rs                # Backend exports, app discovery, loopback, soundboard, recorder & factory
│   │   ├── app_discovery.rs      # Live Windows process + active WASAPI audio session enumeration
│   │   ├── app_routing.rs        # WinRT AudioPolicyConfig per-app virtual sink auto-isolation (MTA helper)
│   │   ├── process_loopback.rs   # Windows PROCESS_LOOPBACK_MODE_INCLUDE/EXCLUDE_TARGET_PROCESS_TREE capture
│   │   ├── elgato.rs             # REA-aligned Elgato Wave Link / Wave hardware endpoint classification
│   │   ├── mixer_engine.rs       # Zero-alloc 5-bus + 8-Custom-Mix AudioMixerEngine (solo, audition, dual-out, FFT, limiters)
│   │   ├── extras.rs             # Shared backend extras (PluginRack + Soundboard engine attachment)
│   │   ├── soundboard.rs         # 6 built-in synths + WAV file soundboard & recording playback/management
│   │   ├── recorder.rs           # Lock-free rtrb 16-bit WAV Tape Recorder (.audlink-data/recordings/)
│   │   ├── mock.rs               # Deterministic MockAudioBackend for headless runs & automated tests
│   │   └── wasapi_backend.rs     # Multi-device/per-app WASAPI capture (20 ms JitterQueue) + dual/multi-output render + change-gated metering
│   ├── system/
│   │   ├── mod.rs                # Windows desktop integration exports
│   │   ├── settings.rs           # Atomic %LOCALAPPDATA%\AudLink\settings.json persistence
│   │   ├── tray.rs               # Event-driven Windows System Tray (tray-icon, procedural 32x32 RGBA icon, zero polling)
│   │   ├── startup.rs            # HKCU\Software\Microsoft\Windows\CurrentVersion\Run logon startup toggle
│   │   └── app_icons.rs          # Real Win32 .exe icon extraction & 32x32 BGRA downsampling
│   ├── storage/
│   │   ├── mod.rs                # ProfileRepository exports & factory
│   │   ├── memory.rs             # InMemoryProfileRepository (deterministic, zero I/O, optional defaults)
│   │   └── json_file.rs          # JsonFileProfileRepository (atomic temp-file + rename persistence)
│   ├── api/
│   │   ├── mod.rs                # Axum Router builder (build_router), serve_listener, serve_http, CORS/Trace
│   │   ├── dto.rs                # Wire DTOs (channels, mixes, plugins, soundboard, recorder, profiles, WebSocket)
│   │   ├── routes.rs             # REST handlers for all /health and /api/v1/* endpoints
│   │   └── ws.rs                 # Event-driven WebSocket state/meter push & command dispatch (/api/v1/ws)
│   └── ui/
│       ├── mod.rs                # GPUI 0.3 bootstrap (gpui_platform::application), System Tray & Win32 Maximize/Minimize/hide lifecycle
│       ├── theme.rs              # Apple Dark/Light palettes, NavPage (6 pages), UiPrefs, fader taper, shortcuts
│       ├── icons.rs              # 24x24 Lucide/Phosphor-grade embedded duotone line SVGs
│       ├── controls.rs           # Reusable Apple-Pro buttons, pills, segmented controls, switches, sliders
│       ├── app_logo.rs           # Cached gpui::RenderImage renderer for extracted 32x32 BGRA .exe app icons
│       ├── sidebar.rs            # Collapsible Sequoia sidebar (196px / 56px rail) across 6 studio pages
│       ├── mixer_view.rs         # Root MixerView: 52px frameless titlebar, Vertical/Horizontal layout, page router, event/meter bridge
│       ├── mini_mode.rs          # 1-click compact 400x560 Mini Mode mixer
│       ├── channel_strip.rs      # Channel strips with real app logos, source picker, Isolated/Loopback badges, dual faders & meters
│       ├── master_section.rs     # Single-row Master Dock (Hearing: My Mix|Stream|Both, Out: IEM|Speakers|Both, mini FFT, opt-in Voicemeeter)
│       ├── fx_sheet.rs           # Floating Sound FX sheet (5 Voice Presets, Easy FX / Advanced DSP, 2D Intellipan)
│       ├── effects_page.rs       # Dedicated Effects & Plugins page: interactive 8-band EQ + live FFT backdrop, RNNoise, De-Esser, VST/CLAP rack
│       ├── soundboard_page.rs    # Soundboard pad grid & live bus trigger controls
│       ├── recorder_page.rs      # WAV Tape Recorder deck, live bus meters & recording library with preview/delete
│       ├── routing_page.rs       # Dynamic Custom Mixes (up to 8), multi-output device assignment & virtual driver status
│       ├── settings_page.rs      # Audio engine config, Audiophile/Voicemeeter toggles, VST paths, tray/startup & UserSettings
│       ├── onboarding.rs         # 3-step Setup Wizard (Dual-Output Headset/IEM + Speakers, Audiophile Mode, XLR Ch 1, Workspace Mode)
│       ├── overlays.rs           # Anchored dropdown popovers, searchable app/device pickers & Sonner toasts
│       ├── meter_bar.rs          # Stereo peak/RMS vertical/horizontal meter bars & compressor GR meter
│       └── spectrum_view.rs      # Event-driven 32-band logarithmic FFT spectrum visualizer (Master Dock & EQ backdrop)
└── tests/
    ├── api_integration.rs        # End-to-end Axum HTTP, JSON persistence, apps/mixes & live WebSocket tests
    ├── adversarial_invariants.rs # DSP extreme abuse/determinism, REA parity, multi-thread & storage resilience tests
    ├── banana_backend.rs         # Multi-bus A1-A3/B1-B2, Voice Preset & end-to-end WAV Tape Recorder tests
    ├── plugins_and_dsp_live.rs   # RNNoise, 8-band EQ, De-Esser, real VST3/VST2 scan+process, Soundboard, icons, tray, settings, startup
    └── wasapi_live_capture.rs    # Live Windows app discovery, process-loopback, multi-output & hot-rebind smoke test
```

## Typed Domain Contracts & Invariants

All domain contracts live under `src/domain/` and derive `Serialize`/`Deserialize` so transport, storage, audio, and UI share a single source of truth.

### 1. Channels & Standalone Sources (`ChannelId`, `ChannelKind`, `AudioSource`, `ChannelState`)

- `ChannelId`: Newtype wrapper around `Uuid` (`#[serde(transparent)]`).
- `ChannelKind`: `system | game | music | voice_chat | browser | sfx | mic | aux | custom`.
- `AudioSource`:
  - `None` (silent strip)
  - `DefaultInput` (Windows default microphone)
  - `DefaultSystemLoopback` (Windows exclude-self process loopback — avoids monitor feedback loops)
  - `InputDevice { device_id }` / `LoopbackDevice { device_id }` (explicit WASAPI endpoint)
  - `Application { process_name, pid, isolated_device_id, isolated_device_name }` (per-app Windows `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE` with Wave Link-style `AudioPolicyConfig` virtual-sink auto-isolation & live PID re-resolution)
- `ChannelState`: Identity/layout (`id`, `name`, `kind`, `order`, `color_accent`, `source`, `input_device_id`, `input_mode` — `Mic` defaults to `MonoLeft` for Focusrite/XLR Ch 1, `hidden`), independent dual-bus levels (`monitor_gain_db`/`stream_gain_db`), routing flags (`monitor_muted`, `stream_muted`, `linked_faders`, `solo`, `mono`, 5-bus `bus_routes`: `a1`/`a2`/`a3`/`b1`/`b2`, per-mix `custom_sends`), `dsp_chain`, `intellipan`, `simple_fx`, and ordered `plugins: Vec<PluginSlotState>`. Echo-safe defaults keep `System` and `Mic` unrouted from `A1`.
- **Linked-Faders & Solo Invariants**: Updating either Monitor or Stream gain with `linked_faders == true` applies the exact delta to the opposite bus (clamped to `[-96.0, +12.0]` dB), preserving offset. `solo == true` isolates the Monitor bus while protecting Stream broadcast output.

### 2. Multi-Bus Outputs, Dynamic Custom Mixes & Recorder

- **Fixed Buses (`BananaBus`), 3-Way Audition & Dual Physical Output**: `A1` (`Monitor`), `A2`, `A3` (hardware outputs), `B1` (`Stream`), `B2` (virtual/secondary output), with 3-way `audition_mode` (`Monitor` / `Stream` / non-doubling `Both`), Dual Physical Output (`dual_output_mode`: `Primary` [IEM/Headset] / `Secondary` [Speakers] / `Both`, optional `dual_output_mirror_audition`), and opt-in Voicemeeter Bus Mode (`voicemeeter_mode`).
- **Dynamic Custom Mixes (`CustomMixState`, `MAX_CUSTOM_MIXES = 8`)**: Independent user-named hardware or virtual mixes with dedicated output device assignment, master gain/mute, and per-channel send levels. Secondary outputs sharing a target device ID are deduplicated against primary `A1`.
- **Soundboard & WAV Tape Recorder**: Lock-free `rtrb` 16-bit PCM WAV recorder writing `.audlink-data/recordings/` (writer thread runs only while recording) plus a lock-free Soundboard mixing 6 built-in synths and WAV previews directly into Monitor/Stream buses.

### 3. Real-Time DSP Chain & Native Plugin Rack

Each channel executes a fixed-topology, zero-allocation `ChannelDspProcessor` followed by its non-blocking `PluginRack` slots:

1. **RNNoise (`NoiseSuppressor`)**: `nnnoiseless` AI denoiser operating in exact 480-sample frames at 48 kHz (transparent pass-through off 48 kHz).
2. **HPF + 8-Band Parametric EQ (`EqConfig`, `EQ_BAND_COUNT = 8`)**: Dedicated rumble HPF + 8 configurable biquad bands (`HighPass`, `LowShelf`, `Peak`, `HighShelf`) sharing exact coefficients with `evaluate_eq_response_db` for the interactive visual EQ graph.
3. **Split-Band De-Esser (`DeEsser`)**: High-band sibilance detector/attenuator preserving vocal fundamentals.
4. **2D Intellipan (`Color`/`Position`) & Mono Downmix**: Tone shaping and constant-power stereo placement.
5. **Noise Gate, Feed-Forward Compressor & Brickwall Peak Limiter**: Full envelope dynamics + gain-reduction telemetry, driven directly or via 5 Voice Presets and 1-knob `comp_amount`/`gate_amount` macros.
6. **Native VST3 / VST2 / CLAP Rack (`src/plugins/`)**: Non-blocking `try_process()` audio execution with `±4.0` (`+12 dBFS`) NaN/Inf/subnormal output clamping and a dedicated STA Win32 `HWND` thread for native plugin UIs.

### 4. Edge Validation Invariants (`src/domain/validation.rs`)

Every untrusted boundary (REST payloads, WebSocket frames, UI edits, loaded profile/settings JSON) is validated before state mutation:

- Reject `NaN`, `+inf`, and `-inf` on all floating-point fields.
- Bounds: gain `-96.0..=+12.0` dB (`-96.0` = exact `0.0` linear silence); EQ `20..=20_000` Hz, `-24..=+24` dB, Q `0.1..=20.0`; gate/compressor/limiter/de-esser/Intellipan parameters clamped/validated to safe ranges.
- Names: trimmed, non-empty, `<= 48` chars, no control characters; profile and recording filenames reject path separators (`/`, `\`, `..`).
- Caps: `MAX_CHANNELS = 16`, `MAX_CUSTOM_MIXES = 8`, unique IDs, strict `#RRGGBB` color accents, supported sample rates (`44100`, `48000`, `88200`, `96000`, `192000` Hz), buffer frames `32..=4096`.

### 5. Embedded Axum HTTP + WebSocket API Contract

Bound locally by default (`127.0.0.1:1824`, configurable via `AUDLINK_BIND_ADDR`) using `serve_listener` / `serve_http` with graceful shutdown. All errors serialize as `{ "error": { "code": "...", "message": "...", "field": "..." } }`.

- Core & discovery: `GET /health`, `GET /api/v1/state`, `GET /api/v1/devices`, `GET /api/v1/apps`
- Channels & sources: `GET/POST /api/v1/channels`, `POST /api/v1/channels/from-app`, `POST /api/v1/channels/reorder`, `GET/PATCH/DELETE /api/v1/channels/{id}`, `PUT /api/v1/channels/{id}/source`, `PUT /api/v1/channels/{id}/dsp`, `POST /api/v1/channels/{id}/preset`, `PUT /api/v1/channels/{id}/mixes/{mix_id}`
- Mixes & buses: `GET/POST /api/v1/mixes`, `PATCH/DELETE /api/v1/mixes/{id}`, `PATCH /api/v1/buses/{bus}`, `PUT /api/v1/master/audition`, `PUT /api/v1/master/dual-output`, `PUT /api/v1/engine/config`
- Plugins: `GET /api/v1/plugins`, `POST /api/v1/plugins/scan`, `POST /api/v1/channels/{id}/plugins`, `PATCH/DELETE /api/v1/channels/{id}/plugins/{slot_id}`, `POST /api/v1/channels/{id}/plugins/{slot_id}/editor`
- Soundboard & Recorder: `GET /api/v1/soundboard/pads`, `POST /api/v1/soundboard/trigger/{id}`, `POST /api/v1/soundboard/stop`, `GET /api/v1/recorder`, `POST /api/v1/recorder/start`, `POST /api/v1/recorder/stop`, `GET /api/v1/recorder/files`, `DELETE /api/v1/recorder/files/{name}`, `POST /api/v1/recorder/play`
- Profiles & WebSocket: `GET/POST /api/v1/profiles`, `PUT/DELETE /api/v1/profiles/{name}`, `POST /api/v1/profiles/{name}/activate`, `GET /api/v1/ws`

## Packaging & Optional Kernel Driver

- **Per-User Windows Installer (`installer/`)**: `install-audlink.ps1` / `uninstall-audlink.ps1` (no admin required, safe `LOCALAPPDATA`/`APPDATA`/`Desktop` fallbacks, Start Menu + optional Desktop shortcut, Apps & Features registration, optional `--minimized` startup entry), `build-installer.ps1` producing `installer/dist/AudLink-0.1.0-win64-portable.zip`, and `AudLinkSetup.iss` for Inno Setup 6.
- **Optional Virtual Audio Driver (`drivers/audlink-vad/`)**: Root-enumerated WDK WaveRT miniport skeleton (`ROOT\AUDLINK_VAD`, 9 AudLink-owned endpoints with clean GUIDs per `docs/REA_WAVELINK_FINDINGS.md`). Not required for standalone per-app loopback; intended only if exposing AudLink mixes as system-wide Windows Sound endpoints (requires WDK build + test-signing or WHQL attestation signing).

## Verification Strategy

Run the full verification suite with `-j 2`:

- Format check: `cargo fmt --check`
- Lint: `cargo clippy --all-targets -j 2 -- -D warnings`
- Tests: `cargo test -j 2` (unit, API/WS integration, adversarial invariants, Banana backend, live DSP/VST3/VST2, live WASAPI process-loopback)
- Release build: `cargo build --release -j 2`
- Portable package: `powershell -NoProfile -ExecutionPolicy Bypass -File installer\build-installer.ps1`
