# AudTato - Architecture

> Format: chryypt-docs-v1 · Blueprint: Rust Service / App · Stack: Rust + GPUI

## System Overview

AudTato is a 100% standalone, native Windows desktop audio mixer and multi-bus routing engine built in Rust + GPUI 0.3 (via the `gpui-kit` facade, renamed to `gpui` in `Cargo.toml`: GPUI core `gpui-pre 0.3.16`, `gpui::platform` native platform, `gpui::assets` Lucide icons) plus the pure `gpui-design` token schema as a lightweight replacement for Elgato Wave Link, paired with an embedded Tokio + Axum 0.8 local HTTP/WebSocket control API for Stream Deck, hotkeys, and automation.

### Core Performance & Reliability Principles

- **Real-Time Audio Safety & OS Scheduling**: Zero heap allocations, zero blocking mutexes, zero syscalls, and zero logging inside the audio processing path. `src/system/realtime.rs` lifts the process out of Windows 11 Efficiency Mode / EcoQoS throttling (`ProcessPowerThrottling`), promotes audio threads via MMCSS (`"Pro Audio"`, `AVRT_PRIORITY_CRITICAL`), and enables x86_64 SSE Flush-To-Zero / Denormals-Are-Zero (`FTZ` + `DAZ`). State snapshots reach the WASAPI worker over a lock-free SPSC ring buffer (`rtrb`), plugins enter via non-blocking `PluginRack::try_process()` (`try_lock`), and every sample is sanitized against `NaN`, `±Inf`, and subnormals. Heavy DSP modules (`NoiseSuppressor`, `AntiFeedbackProcessor`, `SpatialProcessor`, `selected_spectrum`) and per-capture `JitterQueue` buffers are lazily allocated on demand and released when inactive, silent channels and unused buses short-circuit DSP cleanly once filter tails decay, slot-ID swaps reset stateful DSP/mix buffers to prevent cross-profile bleed, and mode switches crossfade click-free over 64 samples.
- **Zero-Idle-Spin Event-Driven Delivery, 60 Hz Leaf Meters & Eco Mode**: `WasapiAudioBackend` publishes meter & 32-band FFT spectrum updates through `tokio::sync::watch::Sender::send_if_modified`, suppressing notifications when readings stay below the `-60 dBFS` meter floor / `-64 dBFS` spectrum floor or shift by less than visual resolution (`0.5 dB` level / `0.25 dB` GR / `1.0 dB` spectrum). Incoming 60 Hz snapshots update only `MeterStore` and its decoupled leaf canvas entities (`src/ui/components/live_meters.rs`) so `MixerView::render` is never rebuilt on meter ticks. Hidden/minimized windows (`--minimized` or tray-hidden) gate FFT spectrum computation completely via `set_telemetry_power_mode`, while **Settings → Low-Resource / Eco Laptop Mode** (`low_resource_mode`) throttles meter cadence to `~15 Hz` with a low-cost static spectrum floor. `MixerView` and `/api/v1/ws` await domain `MixerEvent` broadcasts and `watch::Receiver<MeterSnapshot>::changed()`. The only periodic UI timer is a 1 s clock running strictly while WAV recording is active.
- **Self-Healing Disconnect Recovery**: A zero-busy-spin WASAPI supervisor loop detects USB DAC unplugs, HDMI/sleep-wake transitions, `AUDCLNT_E_DEVICE_INVALIDATED`, and 3-second hung-clock stalls, falling back and recovering cleanly while automatically re-attaching preferred devices when they reconnect.
- **Minimal Footprint**: Single native binary (`opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = true`, `panic = "abort"`): `18.0 MB` (`18,870,784` B) `v0.2.3` release baseline, `~65 MB` settled desktop working set (`62.58 MB` measured baseline, `0.0469 s` / 2 s silent idle CPU delta), and `353` automated unit & integration tests.
- **Strict Inward Dependencies**: Domain types, validation rules, and service invariants depend on zero UI, transport, or OS audio SDK crates. External adapters implement domain-owned traits (`AudioBackend`, `ProfileRepository`) with deterministic mocks for headless execution and tests.

## Crate & Module Layout

```text
AudTato/
├── Cargo.toml                    # Rust + GPUI 0.3 (gpui-kit + gpui-design), Axum 0.8, wasapi 0.28, windows 0.62, nnnoiseless, tray-icon, libloading
├── docs/
│   └── ARCHITECTURE.md           # Canonical architecture, contracts, and invariants (this file)
├── drivers/audtato-vad/          # Optional root-enumerated WDK WaveRT 9-endpoint virtual audio driver (ROOT\AUDTATO_VAD)
├── installer/                    # Per-user PowerShell install/uninstall, portable zip bundler, Inno Setup script
├── src/
│   ├── lib.rs                    # Public crate root exporting domain, dsp, audio, plugins, storage, system, api, ui
│   ├── main.rs                   # Entrypoint: CLI flags (--headless/--minimized), settings, audio, Axum API, GPUI app
│   ├── config.rs                 # Environment-driven AUDTATO_* runtime configuration & validation
│   ├── error.rs                  # Structured AudTatoError (thiserror) + HTTP status / error_code mapping
│   ├── domain/
│   │   ├── mod.rs                # Re-exports domain models, presets, importers, validation, ports, and MixerService
│   │   ├── models.rs             # Channels, AudioSource (per-app/device/loopback), 5 buses, CustomMix (<=8), DSP, plugins, soundboard, recorder
│   │   ├── presets.rs            # Pure deterministic 7 Voice Presets, AudioEnhancer & EQ presets & 1-knob Comp/Gate macros
│   │   ├── routing_guard.rs      # Discord Stream Safe routing guard (isolated-app feedback & whole-screen voice leak protection)
│   │   ├── validation.rs         # Edge validation (finite floats, dB/Hz/Q/ratio/AGC/enhancer/duck bounds, names, path safety)
│   │   ├── voicemeeter_import.rs # Pure Voicemeeter / Banana / Potato (.xml) preset & VAIO endpoint importer
│   │   ├── vst_chain_import.rs   # Pure plugin-chain importer (Cantabile, Wave Link, Light Host JSON/XML)
│   │   ├── ports.rs              # AudioBackend & ProfileRepository traits
│   │   └── service.rs            # MixerService pure domain coordinator, plugin/mix/soundboard/recorder & event broadcaster
│   ├── dsp/
│   │   ├── mod.rs                # Per-channel ChannelDspProcessor (zero-alloc process_block) & evaluate_eq_response_db
│   │   ├── auto_gain.rs          # K-weighted speech leveller (Auto-Gain / AGC) with noise-floor freeze
│   │   ├── voice_enhancer.rs     # Plosive pop reducer, breath control, chest warmth & upper-mid presence
│   │   ├── audio_enhancer.rs     # General audio enhancer (Bass Boost, Clarity Exciter, <120 Hz bass-mono widener, Night Mode, FPS Footsteps)
│   │   ├── anti_feedback.rs      # 85 Hz HPF, 0.0 ms PBFDAF Acoustic Echo Canceller, 8-notch Feedback Destroyer & Hilbert SSB shifter
│   │   ├── noise_suppressor.rs   # Real-time RNNoise wrapper (nnnoiseless, 48 kHz 480-sample & anti-aliased 96 kHz framing)
│   │   ├── biquad.rs             # Biquad filters (HPF + 8-band parametric EQ) & sample sanitization
│   │   ├── de_esser.rs           # Split-band sibilance de-esser
│   │   ├── intellipan.rs         # Voicemeeter Banana 2D Intellipan (Color/Position pad) & Mono downmix
│   │   ├── gate.rs               # Envelope noise gate with attack/hold/release, Schmitt hysteresis, range floor & 120 Hz sidechain HPF
│   │   ├── compressor.rs         # Feed-forward compressor with soft knee, makeup gain & GR telemetry
│   │   ├── limiter.rs            # Stereo-linked brickwall peak limiter for output protection
│   │   ├── meter.rs              # Stereo peak/RMS/clipping/gate/GR meter accumulator
│   │   ├── spatial.rs            # Real-time 3D binaural spatializer (ITD/ILD/room taps), crossfeed, <120 Hz bass mono & 8D orbit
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
│   │   ├── process_loopback.rs   # Windows PROCESS_LOOPBACK_MODE_INCLUDE/EXCLUDE_TARGET_PROCESS_TREE capture & native mono-first mic capture
│   │   ├── jitter.rs             # Adaptive JitterQueue, combo/laptop codec buffer heuristics & glitchless pacer crossfades
│   │   ├── routing_plan.rs       # Pure WASAPI capture deduplication, loopback exclusion & dual-output routing plans
│   │   ├── elgato.rs             # Elgato Wave Link / Wave hardware endpoint classification
│   │   ├── mixer_engine.rs       # Zero-alloc 5-bus + 8-Custom-Mix AudioMixerEngine (0ms mic sidechain ducking, solo, audition, dual-out, FFT, limiters)
│   │   ├── extras.rs             # Shared backend extras (PluginRack + Soundboard engine attachment)
│   │   ├── soundboard.rs         # 6 built-in synths + WAV file soundboard & recording playback/management
│   │   ├── recorder.rs           # Lock-free rtrb 16/24/32-bit float WAV Tape Recorder (.audtato-data/recordings/)
│   │   ├── mock.rs               # Deterministic MockAudioBackend for headless runs & automated tests
│   │   └── wasapi_backend.rs     # Multi-device/per-app WASAPI capture (adaptive JitterQueue, 60 ms capture ring) + dual/multi-output render + change-gated metering
│   ├── system/
│   │   ├── mod.rs                # Windows desktop integration exports
│   │   ├── app_icons.rs          # Real Win32 .exe icon extraction & 32x32 BGRA downsampling
│   │   ├── hotkeys.rs            # Zero-polling Win32 RegisterHotKey global hotkey thread & GPUI VK mapper
│   │   ├── realtime.rs           # MMCSS "Pro Audio" scheduling, Windows 11 EcoQoS opt-out & SSE FTZ/DAZ
│   │   ├── settings.rs           # Atomic %LOCALAPPDATA%\AudTato\settings.json persistence (17 themes, 9 accents, workspace prefs, support prompt schedule)
│   │   ├── single_instance.rs    # Named Win32 mutex + event activation guard bringing existing instance forward
│   │   ├── startup.rs            # HKCU\Software\Microsoft\Windows\CurrentVersion\Run logon startup toggle
│   │   ├── state_store.rs        # Event-driven debounced atomic persistence for state.json & isolated workspace snapshots
│   │   ├── tray.rs               # Event-driven Windows System Tray (tray-icon, procedural 32x32 RGBA icon, zero polling)
│   │   ├── updater.rs            # Opt-in WinHTTP GitHub Releases check, SHA-256 verification & silent/portable upgrade
│   │   └── voicemeeter.rs        # Lazy, zero-polling discovery of existing Voicemeeter .xml exports on Windows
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
│       ├── mod.rs                # GPUI bootstrap (gpui::platform::application + Lucide AppIcons), System Tray & Win32 window lifecycle
│       ├── model.rs              # Pure view-model helpers: NavPage (6 pages), UiPrefs, fader/meter taper, formatters, shortcuts
│       ├── state.rs              # MixerView state & controller: event/meter bridge (zero idle polling), actions, persistence, keyboard
│       ├── design/               # Design system
│       │   ├── theme.rs          # 60-30-10 color roles for 17 themes + 9 accents, WCAG-checked ink_on, elevation shadows
│       │   ├── tokens.rs         # Spacing grid, radii, control heights, window sizes derived from a gpui-design DesignSystem
│       │   ├── typography.rs     # UI / numeric-readout font families and the 5-step type scale
│       │   └── icons.rs          # Embedded Lucide stroke icons from the gpui-kit asset bundle (only listed glyphs ship)
│       ├── components/           # Reusable RenderOnce controls
│       │   ├── app_avatar.rs     # Cached gpui::RenderImage .exe app logos + fallback studio badges
│       │   ├── capsule_fader.rs  # Wave Link 3.0-style horizontal capsule fader with embedded live meter & unity tick
│       │   ├── controls.rs       # Pill sliders, switches, segmented controls, buttons, menu rows
│       │   ├── live_meters.rs    # Decoupled MeterStore & 60 Hz leaf canvas entities (zero MixerView DOM rebuilds)
│       │   ├── meter_bar.rs      # Anti-aliased canvas stereo peak/RMS meters & compressor GR bar
│       │   └── spectrum_view.rs  # Event-driven 32-band logarithmic FFT spectrum (Bars/Curve/Mirror dock, Master & EQ backdrop)
│       ├── layout/               # Root studio shell
│       │   ├── mod.rs            # Titlebar + sidebar + active page, overlays (incl. Apps Modal), toasts, Mini Mode routing
│       │   ├── titlebar.rs       # 50px frameless header: brand mark, live engine status pill, actions, window controls
│       │   ├── sidebar.rs        # Collapsible sidebar (224px / 56px rail) across 6 pages + borderless Profiles menu
│       │   ├── master_dock.rs    # Uniform 3-col HARDWARE OUT + unified 8-bus Potato Master Section & Console Master Rack
│       │   └── studio_dock.rs    # Auto-showing Potato Bottom Studio Dock (3-mode FFT spectrum, Quick FX, Soundboard, Recorder)
│       ├── pages/                # The six sidebar pages
│       │   ├── mixer.rs          # Wave Link | Potato switcher, Apps Inline|Compact toggle, responsive Potato desk
│       │   ├── matrix_mixer.rs   # Ultra-calm minimalist Wave Link routing matrix with pinned mix headers & source captions
│       │   ├── channel_card.rs   # Ruler-aligned Potato strips (locked header/source/upper-bay/bus/fader/footer bands) & Console cards
│       │   ├── effects.rs        # 8-band EQ (live response curve + FFT backdrop), voice & dynamics chain, VST/CLAP rack
│       │   ├── soundboard.rs     # Soundboard pad grid & live bus trigger controls
│       │   ├── recorder.rs       # WAV Tape Recorder deck, wrapping Source Mix selector, live bus meters & recording library
│       │   ├── routing.rs        # Mode-scoped Custom Mixes / Bus Routing (up to 8), Channel x Mix matrix, virtual driver status
│       │   └── settings.rs       # Engine config, themes & accents, workspace-scoped audio, Potato Apps Display & Support & About (UserSettings)
│       └── overlays/             # Modal and floating layers
│           ├── apps_modal.rs     # Priority-3 per-app volume/mute modal for Potato Virtual strips (Reset 100%, Unmute All, icons)
│           ├── help_guide.rs     # ? / F1 Guide: feature cards + keyboard map
│           ├── onboarding.rs     # 4-step Setup Wizard (Wave Link / Voicemeeter / Fresh, Dual-Output, Audiophile Mode, universal mic mode)
│           ├── fx_sheet.rs       # Floating Sound FX sheet (Voice Presets, Easy FX / Advanced DSP, 2D Intellipan)
│           ├── popovers.rs       # Anchored dropdowns, Support popover, smart hardware/app tabbed source pickers & Sonner-style toasts
│           ├── support_banner.rs # Non-blocking 3-launch GitHub Sponsors + Ko-fi + version support card
│           └── mini_mode.rs      # 1-click compact 400x560 hairline Mini Mode (hidden-by-default empty placeholders + reveal toggle)
└── tests/
    ├── api_integration.rs        # End-to-end Axum HTTP, JSON persistence, apps/mixes & live WebSocket tests
    ├── adversarial_invariants.rs # DSP extreme abuse/determinism, endpoint parity, multi-thread & storage resilience tests
    ├── banana_backend.rs         # Multi-bus A1-A3/B1-B2, Voice Preset & end-to-end WAV Tape Recorder tests
    ├── icon_format.rs            # Windows .ico DIB/PNG frame format verification tests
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
- `ChannelState`: Identity/layout (`id`, `name`, `kind`, `order`, `color_accent`, `source`, `input_device_id`, `input_mode` — defaults universally to `Stereo` with automatic `MonoLeft` recommendation only on explicit 2-ch XLR audio interfaces via `recommended_mic_input_mode`, `hidden`), independent dual-bus levels (`monitor_gain_db`/`stream_gain_db`), routing flags (`monitor_muted`, `stream_muted`, `linked_faders`, `solo`, `mono`, 5-bus `bus_routes`: `a1`/`a2`/`a3`/`b1`/`b2`, per-mix `custom_sends`), `dsp_chain`, `intellipan`, `simple_fx`, and ordered `plugins: Vec<PluginSlotState>`. Echo-safe defaults keep `System` and `Mic` unrouted from `A1`.
- **Single-Interface Duplicate/Echo Guards, Discord Stream Safe & Auto-Separate Apps**: Domain and WASAPI capture deduplication blocks or suppresses repeated audio when a single playback interface/driver is assigned across multiple channels or overlaps an active output; un-isolated per-app sources route echo-safely (`B1`/Stream without `A1` speaker doubling) alongside a `System` overlap guard, 1-click **Discord Stream Safe** (`src/domain/routing_guard.rs`, `POST /api/v1/presets/discord-stream-safe`) protecting voice chat channels from `B1`/isolated-game feedback and whole-screen capture voice leaks, inline diagnostic banners with 1-click **Fix Overlap** (`GET /api/v1/diagnostics/routing`), and **Auto-Separate Running Apps** (`POST /api/v1/channels/auto-separate`, plus opt-in `auto_separate_apps_on_launch`).
- **Linked-Faders & Solo Invariants**: Updating either Monitor or Stream gain with `linked_faders == true` applies the exact delta to the opposite bus (clamped to `[-96.0, +12.0]` dB), preserving offset. `solo == true` isolates the Monitor bus while protecting Stream broadcast output.

### 2. Multi-Bus Outputs, Dynamic Custom Mixes & Recorder

- **Fixed Buses (`BananaBus`), Voicemeeter Potato, 3-Way Audition & Dual Physical Output**: `A1` (`Monitor`), `A2`, `A3` (hardware outputs), `B1` (`Stream`), `B2` (virtual/secondary output), with 3-way `audition_mode` (`Monitor` / `Stream` / non-doubling `Both`), Dual Physical Output (`dual_output_mode`: `Primary` [IEM/Headset] / `Secondary` [Speakers] / `Both`, optional `dual_output_mirror_audition`), and opt-in Voicemeeter Bus Mode (`voicemeeter_mode`). The 1-click Voicemeeter Potato preset (`POST /api/v1/presets/voicemeeter-potato`) configures `A1`–`A5` hardware + `B1`–`B3` virtual buses in canonical order, and Voicemeeter `.xml` import binds VAIO / VAIO Aux / VAIO 3 endpoints and enables `voicemeeter_mode`.
- **Dual-Workspace Isolation & 1-Screen Potato Console**: Wave Link and Voicemeeter Potato maintain isolated workspace snapshots (`workspace_wavelink.json` and `workspace_voicemeeter.json` alongside `state.json`), independent Simple/Pro mode memory (`wavelink_pro_mode` / `voicemeeter_pro_mode`), and automatic startup workspace alignment (`align_startup_workspace` in `src/main.rs`), backed by slot-ID DSP resets and click-free 64-sample mode crossfades. In the UI, a unified frameless titlebar displays a live engine status pill (without the legacy Simple/Pro toggle), a single `Wave Link | Potato` switcher toggles between the Wave Link Matrix (with pinned non-clipping mix column headers) and the 1-screen Voicemeeter Potato Console (6 default strips: 3 Hardware Inputs + 3 VAIO Virtual Inputs with smart hardware/app default source picker tabs, inline per-app Windows session volume & mute sub-mixer via `IAudioSessionManager2` / `ISimpleAudioVolume` inside Virtual strips, top-right `HARDWARE OUT` `A1–A5` slots, and all 8 slim `A1–A5 | B1–B3` master bus faders visible simultaneously), and Studio Recorder uses a wrapping `Source Mix` selector.
- **Dynamic Custom Mixes (`CustomMixState`, `MAX_CUSTOM_MIXES = 8`)**: Independent user-named hardware or virtual mixes with dedicated output device assignment, master gain/mute, and per-channel send levels. Secondary outputs sharing a target device ID are deduplicated against primary `A1`.
- **Soundboard & Multi-Depth WAV Tape Recorder**: Lock-free `rtrb` WAV recorder (`WavBitDepth`: 16-bit PCM, 24-bit PCM, or 32-bit float) writing `.audtato-data/recordings/` (writer thread runs only while recording) plus a lock-free Soundboard mixing 6 built-in synths and WAV previews directly into Monitor/Stream buses.

### 3. Real-Time DSP Chain & Native Plugin Rack

Each channel executes a fixed-topology, zero-allocation `ChannelDspProcessor` followed by its non-blocking `PluginRack` slots:

1. **RNNoise (`NoiseSuppressor`)**: `nnnoiseless` AI denoiser operating in exact 480-sample frames at 48 kHz and anti-aliased 2:1 resampled framing at 96 kHz.
2. **Anti-Feedback & Karaoke Shield (`AntiFeedbackProcessor`)**: 85 Hz rumble HPF, 1-frame-causal PBFDAF Acoustic Echo Canceller (`0.0 ms` added mic latency), adaptive 8-notch Feedback Destroyer (`1024-pt` Hann FFT), and zero-latency Hilbert SSB Frequency Shifter (`+4.0 Hz` default).
3. **HPF + 8-Band Parametric EQ (`EqConfig`, `EQ_BAND_COUNT = 8`)**: Dedicated rumble HPF + 8 configurable biquad bands (`HighPass`, `LowShelf`, `Peak`, `HighShelf`, including `FpsFootsteps`) sharing exact coefficients with `evaluate_eq_response_db` for the interactive visual EQ graph.
4. **Mic Auto-Gain & Voice Enhancer (`AutoGainProcessor`, `VoiceEnhancerProcessor`)**: K-weighted speech leveller with noise-floor freeze plus dynamic plosive pop guard, breath control, chest warmth, and presence stages.
5. **Split-Band De-Esser (`DeEsser`)**: High-band sibilance detector/attenuator preserving vocal fundamentals.
6. **2D Intellipan (`Color`/`Position`) & Mono Downmix**: Tone shaping and constant-power stereo placement.
7. **3D Binaural Spatializer, Crossfeed & 8D Orbit (`SpatialProcessor`)**: Fractional ITD delay lines, far-ear head-shadow ILD + LPF, early room reflections, `<120 Hz` bass mono preservation, audiophile crossfeed, and continuous 360° 8D orbit.
8. **Audio Enhancer (`AudioEnhancerProcessor`)**: 5 profiles (`Warm Bass`, `Music Clarity`, `Cinema Wide`, `Night Mode`, `FPS Footsteps`) combining bass punch, harmonic clarity exciter, `<120 Hz` bass-mono M/S widener, and night loudness levelling.
9. **Noise Gate, Soft-Knee Compressor, Brickwall Peak Limiter & 0 ms Mic Sidechain Auto-Ducking**: Full envelope dynamics (Schmitt hysteresis + 120 Hz sidechain-HPF gate, quadratic soft-knee compressor, 2-pass zero-latency mic-to-channel auto-ducking in `MixerEngine`), driven directly or via 7 Voice Presets and 1-knob `comp_amount`/`gate_amount` macros.
10. **Native VST3 / VST2 / CLAP Rack (`src/plugins/`)**: Non-blocking `try_process()` audio execution with `±4.0` (`+12 dBFS`) NaN/Inf/subnormal output clamping, crash Safe-Boot, plugin-chain import (`src/domain/vst_chain_import.rs`), and a dedicated STA Win32 `HWND` thread for native plugin UIs.

### 4. Edge Validation Invariants (`src/domain/validation.rs`)

Every untrusted boundary (REST payloads, WebSocket frames, UI edits, loaded profile/settings JSON) is validated before state mutation:

- Reject `NaN`, `+inf`, and `-inf` on all floating-point fields.
- Bounds: gain `-96.0..=+12.0` dB (`-96.0` = exact `0.0` linear silence); EQ `20..=20_000` Hz, `-24..=+24` dB, Q `0.1..=20.0`; gate/compressor/limiter/de-esser/Intellipan parameters clamped/validated to safe ranges.
- Names: trimmed, non-empty, `<= 48` chars, no control characters; profile and recording filenames reject path separators (`/`, `\`, `..`).
- Caps: `MAX_CHANNELS = 16`, `MAX_CUSTOM_MIXES = 8`, unique IDs, strict `#RRGGBB` color accents, supported sample rates (`44100`, `48000`, `88200`, `96000`, `192000` Hz), buffer frames `32..=4096`.

### 5. Embedded Axum HTTP + WebSocket API Contract

Bound locally by default (`127.0.0.1:1824`, configurable via `AUDTATO_BIND_ADDR`) using `serve_listener` / `serve_http` with graceful shutdown. All errors serialize as `{ "error": { "code": "...", "message": "...", "field": "..." } }`.

- Core & discovery: `GET /health`, `GET /api/v1/state`, `GET /api/v1/devices`, `GET /api/v1/apps`, `GET /api/v1/sessions`, `PATCH /api/v1/sessions/volume`, `PATCH /api/v1/sessions/mute`, `GET /api/v1/diagnostics/routing`
- Channels & sources: `GET/POST /api/v1/channels`, `POST /api/v1/channels/from-app`, `POST /api/v1/channels/auto-separate`, `POST /api/v1/channels/reorder`, `GET/PATCH/DELETE /api/v1/channels/{id}`, `PUT /api/v1/channels/{id}/source`, `PUT /api/v1/channels/{id}/dsp`, `PUT /api/v1/channels/{id}/spatial`, `PUT /api/v1/channels/{id}/anti-feedback`, `POST /api/v1/channels/{id}/preset`, `PUT /api/v1/channels/{id}/mixes/{mix_id}`
- Mixes, buses & presets: `GET/POST /api/v1/mixes`, `PATCH/DELETE /api/v1/mixes/{id}`, `PATCH /api/v1/buses/{bus}`, `PUT /api/v1/master/audition`, `PUT /api/v1/master/dual-output`, `POST /api/v1/presets/voicemeeter-potato`, `POST /api/v1/presets/discord-stream-safe`, `PUT /api/v1/engine/config`
- Plugins: `GET /api/v1/plugins`, `POST /api/v1/plugins/scan`, `POST /api/v1/channels/{id}/plugins`, `PATCH/DELETE /api/v1/channels/{id}/plugins/{slot_id}`, `POST /api/v1/channels/{id}/plugins/{slot_id}/editor`
- Soundboard & Recorder: `GET /api/v1/soundboard/pads`, `POST /api/v1/soundboard/trigger/{id}`, `POST /api/v1/soundboard/stop`, `GET /api/v1/recorder`, `POST /api/v1/recorder/start`, `POST /api/v1/recorder/stop`, `GET /api/v1/recorder/files`, `DELETE /api/v1/recorder/files/{name}`, `POST /api/v1/recorder/play`
- Profiles & WebSocket: `GET/POST /api/v1/profiles`, `PUT/DELETE /api/v1/profiles/{name}`, `POST /api/v1/profiles/{name}/activate`, `GET /api/v1/ws`

## Packaging & Optional Kernel Driver

- **Per-User Windows Installer (`installer/`)**: `install-audtato.ps1` / `uninstall-audtato.ps1` (no admin required, safe `LOCALAPPDATA`/`APPDATA`/`Desktop` fallbacks, Start Menu + optional Desktop shortcut, Apps & Features registration, optional `--minimized` startup entry), `build-installer.ps1` producing `installer/dist/AudTato-<version>-win64-portable.zip`, and `AudTatoSetup.iss` for Inno Setup 6.
- **Optional Virtual Audio Driver (`drivers/audtato-vad/`)**: Root-enumerated WDK WaveRT miniport skeleton (`ROOT\AUDTATO_VAD`, 9 AudTato-owned endpoints with fresh AudTato-owned GUIDs). Not required for standalone per-app loopback; intended only if exposing AudTato mixes as system-wide Windows Sound endpoints (requires WDK build + test-signing or WHQL attestation signing).

## Verification Strategy

Run the full verification suite with `-j 2`:

- Format check: `cargo fmt --check`
- Lint: `cargo clippy --all-targets -j 2 -- -D warnings`
- Tests: `cargo test -j 2` (unit, API/WS integration, adversarial invariants, Banana backend, live DSP/VST3/VST2, live WASAPI process-loopback)
- Release build: `cargo build --release -j 2`
- Portable package: `powershell -NoProfile -ExecutionPolicy Bypass -File installer\build-installer.ps1`
