# AudLink - Roadmap

> Format: chryypt-docs-v1 · Blueprint: Rust Service / App

## Phase 1 - Foundation & Skeleton

- [x] Initialize Rust Service / App workspace and install dependencies (`Rust + GPUI 0.3` + `gpui_platform` + `Tokio/Axum 0.8` + `wasapi 0.28`)
- [x] Map Elgato Virtual Audio endpoints for compatible device classification
- [x] Establish layered module structure (`domain`, `dsp`, `audio`, `storage`, `api`, `ui`, `config`, `error`) documented in [docs/ARCHITECTURE.md](./docs/ARCHITECTURE.md)
- [x] Verify baseline formatting (`cargo fmt --check`), linting (`cargo clippy --all-targets -j 2 -- -D warnings`), build (`cargo build -j 2`), and tests (`cargo test -j 2`)

## Phase 2 - Core Features & Hardening

- [x] Implement pure `MixerService` domain coordinator, dual-bus Monitor/Stream routing, offset-preserving linked faders, Monitor-only Solo, and edge validation
- [x] Implement zero-allocation real-time per-channel DSP chain and lock-free stereo metering
- [x] Implement Windows shared-mode `WasapiAudioBackend`, Elgato Virtual Audio endpoint classification (`src/audio/elgato.rs`), and deterministic `MockAudioBackend`
- [x] Implement `InMemoryProfileRepository` and atomic `JsonFileProfileRepository` with path-traversal and corruption safeguards
- [x] Implement embedded Axum 0.8 HTTP REST + WebSocket control API (`build_router`, `serve_listener`, `serve_http`) with graceful shutdown
- [x] Implement native GPUI 0.3 studio console (`gpui_platform = "0.3.0"`) with frameless window controls, event-driven updates (zero idle polling), and keyboard shortcuts
- [x] Add automated unit, HTTP/WebSocket integration (`tests/api_integration.rs`), and adversarial boundary/endpoint parity/concurrency (`tests/adversarial_invariants.rs`) suites

## Wave 4 - Apple-Pro Studio UX & Voicemeeter Banana Pack

- [x] Ship Apple-feel GPUI 0.3 studio console: `Apple Dark` (default) + `Apple Light` toggle, SF-Symbols-style embedded SVGs (`src/ui/icons.rs`), frameless unified `52px` titlebar, Sonner toasts & anchored popovers (`src/ui/overlays.rs`), and zero idle spin
- [x] Ship plug-and-play 3-step First-Run Setup Wizard (`src/ui/onboarding.rs`), Wave Link Simple Mode default (`0–100%` pill faders, dropdown pickers, channel hiding, pinned Master dock, floating `Sound FX` sheet with 5 Voice Presets + `Easy FX`/`Advanced DSP`)
- [x] Ship 1-click `Pro (Banana)` mode: `A1`/`A2`/`A3` + `B1`/`B2` multi-bus routing matrix, 2D Intellipan Tone/Pan pad (`src/dsp/intellipan.rs`), 1-knob Comp & Gate macros (`src/domain/presets.rs`), Mono downmix, and lock-free WAV Tape Recorder (`src/audio/recorder.rs`)

## Wave 5 - 100% Standalone Audio Engine, Native Plugins, Studio Console & Packaging

- [x] **Wave 5A — Standalone Per-App Process-Loopback & Dynamic Multi-Output Engine**: Per-app Windows loopback (`PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE` / `EXCLUDE_TARGET_PROCESS_TREE` in `src/audio/process_loopback.rs`), live app discovery (`src/audio/app_discovery.rs`), multi-device WASAPI capture + multi-output rendering (`WasapiAudioBackend`), and up to `8` dynamic Custom Mixes (`src/audio/mixer_engine.rs`, `/api/v1/apps`, `/api/v1/mixes`)
- [x] **Wave 5B — Native VST3 / VST2 / CLAP Plugin Hosting & Expanded Built-In DSP**: Real plugin scanning and hosting (`src/plugins/{vst3,vst2,clap,scanner,editor_window}.rs`) with Win32 `HWND` editors (verified live with `Elgato VST3`, `MuseFX`, `MONOCORE`, `Cockos ReaPlugs`), 8-band visual EQ (`evaluate_eq_response_db`), RNNoise (`nnnoiseless`), split-band De-Esser (`src/dsp/de_esser.rs`), and built-in Soundboard (`src/audio/soundboard.rs`, `/api/v1/soundboard/*`, `/api/v1/plugins/*`)
- [x] **Wave 5C — Apple-Pro 6-Page Studio Console, Mini Mode & Windows Integration**: Collapsible Sequoia sidebar (`Mixer`, `Soundboard`, `Recorder`, `Effects & Plugins`, `Routing`, `Settings`), 1-click `Mini Mode` (`400×560`), real extracted `.exe` app logos (`src/system/app_icons.rs`, `src/ui/app_logo.rs`), event-driven System Tray (`src/system/tray.rs`), `--minimized`, Windows Startup (`HKCU\...\Run`, `src/system/startup.rs`), and atomic `%LOCALAPPDATA%\AudLink\settings.json` (`src/system/settings.rs`)
- [x] **Wave 5D — Optional Virtual Audio Driver & Windows Installer**: Custom `AudLinkVAD` WDK WaveRT 9-endpoint driver skeleton (`drivers/audlink-vad/`, `ROOT\AUDLINK_VAD`), per-user PowerShell installer/uninstaller (`installer/install-audlink.ps1`, `installer/uninstall-audlink.ps1`), Inno Setup script (`installer/AudLinkSetup.iss`), and portable zip bundler (`installer/build-installer.ps1`)
- [x] **Wave 5E — Final Release Verification & Hardening**: Hardened installer folder env fallbacks, fixed WASAPI idle meter repaint spin (`watch::Sender::send_if_modified` + `MixerView::shows_meters`), verified `118` passing tests, `14.45 MB` release binary, `5.93 MB` portable zip, and live desktop + WASAPI + 26-plugin VST smoke launch (`62.07 MB` settled RAM, `0.0469 s` / 2 s settled idle CPU delta)

## Wave 6 - Audiophile Dual-Output, Wave Link Auto-Isolation, FFT Spectrum & Studio Polish

- [x] **Wave 6A — Studio Audio Hardening & Wave Link Auto-Isolation**: Focusrite XLR `MonoLeft` default on `Mic` + 20 ms `JitterQueue` drift smoothing (`src/audio/wasapi_backend.rs`), echo-safe studio defaults (`System` & `Mic` unrouted from `A1`), Wave Link-style `AudioPolicyConfig` per-app virtual sink auto-isolation (`src/audio/app_routing.rs`, `POST /api/v1/channels/from-app`), 3-way `Hearing: My Mix | Stream | Both` audition (`PUT /api/v1/master/audition`), Dual Physical Output `Out: IEM/Headset | Speakers | Both` (`PUT /api/v1/master/dual-output`), and zero-alloc 32-band logarithmic FFT spectrum engine (`src/dsp/spectrum.rs`)
- [x] **Wave 6B — Audiophile Studio UX, Layouts, Spectrum & Win32 Window Fixes**: Audiophile Mode + Dual-Output Setup Wizard (`src/ui/onboarding.rs`), opt-in Voicemeeter Bus Mode (`voicemeeter_mode`), Vertical/Horizontal Mixer layouts (`horizontal_mixer`), sleek single-row Master Dock with live 32-band mini FFT spectrum (`src/ui/master_section.rs`, `src/ui/spectrum_view.rs`), 24×24 Lucide/Phosphor-grade duotone SVG icons (`src/ui/icons.rs`), and native Win32 Maximize/Minimize window control fix (`src/ui/mod.rs`)
- [x] **Wave 6C — Final Release Build, Live Desktop Smoke & Docs Sync**: Verified `133` passing tests, `14.80 MB` (`15,518,720` B) release binary, `6.03 MB` (`6,323,770` B) portable zip (matching exe SHA-256), and live desktop GUI + WASAPI + 26-plugin VST smoke launch (`62.58 MB` working set, `0.0469 s` / 2 s true silent idle CPU delta [`0.0156 s` UI thread], `0` bytes stderr)

## Wave 7 (`v0.2.0`–`v0.2.3`) - Matrix Mixer, MMCSS Realtime, Voicemeeter Potato, Self-Healing & Calm Studio Polish

- [x] **MMCSS Real-Time Engine, Anti-Feedback AEC & Exclusive WASAPI (`v0.2.0`)**: Promoted audio scheduling to MMCSS `"Pro Audio"` with Windows 11 EcoQoS opt-out and SSE `FTZ`/`DAZ`, added Exclusive WASAPI option, 0.0 ms latency PBFDAF Acoustic Echo Canceller + 8-notch Feedback Destroyer + Hilbert SSB Frequency Shifter (`src/dsp/anti_feedback.rs`), and Wave Link Matrix view
- [x] **Decoupled 60 Hz Leaf-Entity Meters, Custom Mix Unification & VST Chain Import (`v0.2.1`)**: Moved VU meters and 32-band FFT spectrum onto decoupled leaf GPUI entities (`MeterStore` in `src/ui/components/live_meters.rs`) to avoid full-DOM rebuilds, unified Custom Mixes across Matrix & Console, added multi-depth (`16/24/32-bit float`) WAV recording, and shipped Cantabile / Wave Link / Light Host VST chain import (`src/domain/vst_chain_import.rs`)
- [x] **Single-Interface Duplicate/Echo Guards & 1-Click Auto-Separate Apps (`v0.2.2`)**: Domain + WASAPI capture deduplication (blocks/suppresses repeated audio when one playback interface/driver is assigned across channels or overlaps an active output), echo-safe un-isolated per-app mixing (`B1`/Stream without `A1` speaker doubling), `System` overlap guard, inline diagnostic banners + `Fix Overlap`, `GET /api/v1/diagnostics/routing`, and `Auto-Separate Running Apps` (`POST /api/v1/channels/auto-separate`) plus opt-in launch separation (`auto_separate_apps_on_launch`)
- [x] **Voicemeeter Potato Support, Dual-Workspace Isolation & 1-Screen Console (`v0.2.2`–`v0.2.3`)**: 1-click Voicemeeter Potato preset (`POST /api/v1/presets/voicemeeter-potato`, `A1`–`A5` hardware + `B1`–`B3` virtual buses in canonical order) and `.xml` import (binds VAIO / VAIO Aux / VAIO 3 endpoints, enables `voicemeeter_mode`); isolated Wave Link vs Voicemeeter Potato workspaces (`workspace_wavelink.json` and `workspace_voicemeeter.json` alongside `state.json`, independent Simple/Pro mode memory, automatic startup workspace alignment, slot-ID DSP resets, and click-free 64-sample mode crossfades); unified frameless titlebar with live engine status pill; single `Wave Link | Potato` switcher; pinned non-clipping Wave Link Matrix mix column headers; and 1-screen Voicemeeter Potato Console (3 Hardware + 3 VAIO Virtual strips, inline per-app Windows session volume & mute sub-mixer via `IAudioSessionManager2` / `ISimpleAudioVolume` + `/api/v1/sessions*`, top-right `HARDWARE OUT` `A1–A5` slots, and all 8 slim `A1–A5 | B1–B3` master bus faders visible simultaneously)
- [x] **Self-Healing Disconnect Recovery & Eco Laptop Mode (`v0.2.2`)**: Zero-busy-spin WASAPI supervisor loop with automatic fallback/recovery on USB DAC unplug, HDMI/sleep-wake, `AUDCLNT_E_DEVICE_INVALIDATED`, and 3-second hung-clock stall detection, plus automatic re-attach when a disconnected preferred device returns; lazy DSP & `JitterQueue` allocation, tail-safe silent short-circuiting, hidden-window zero-FFT gating, and `Low-Resource / Eco Laptop Mode` (`~15 Hz` meters)
- [x] **Calm Hairline Studio UI Overhaul, Bottom Studio Dock & Apps Modal (`v0.2.3`)**: Eliminated nested box-in-box clutter across Potato Console, Wave Link Matrix, and Mini Mode with tonal layering and 1px hairlines; added Wave Charcoal (17 curated themes total), ruler-straight Potato strip alignment, auto-showing Bottom Studio Dock (`>= 880px`) with 3-mode FFT (`Bars`/`Curve`/`Mirror`), Quick FX, Soundboard & Recorder deck, dedicated **Apps Modal**, and clean hidden-empty Mini Mode

## Follow-Ups (Optional)

- [ ] **WHQL-Signed `AudLinkVAD` Driver Completion**: Finish full 9-endpoint KS topology/filter publication & user-mode mixer bridge in `drivers/audlink-vad/` against the WDK SysVAD reference and submit for Microsoft Hardware Dev Center attestation signing
- [x] **Inno Setup `.exe` Release Packaging**: Compiled `installer/AudLinkSetup.iss` with Inno Setup 6 and automated `AudLink-Setup-<ver>-x64.exe`, portable zip, standalone exe, and `SHA256SUMS.txt` publishing on every `v*` tag release (shipped from `v0.1.1` through `v0.2.3`)
- [ ] **Elgato Stream Deck WebSocket Plugin**: First-party Stream Deck plugin targeting `/api/v1/ws` for hardware dial gain control, mute/solo LEDs, soundboard triggers, audition toggle, and profile switching
