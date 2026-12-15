# Contributing to Audiorist

Thank you for your interest in contributing to **Audiorist**!

## Prerequisites (Windows 10/11 x64)

- **Rust** stable toolchain (`rustup`, `cargo`, `rustfmt`, `clippy`)
- **Visual Studio 2022 Build Tools** with the **Desktop development with C++** workload and **Windows 10/11 SDK** (`rc.exe` is used by `build.rs` to embed the icon and `VS_VERSION_INFO`)
- Optional: **Windows Driver Kit (WDK)** only if modifying `drivers/audiorist-vad/`

## Local Development Commands

Pass `-j 2` to `cargo` commands to keep workstation CPU usage responsive:

```powershell
# Debug build
cargo build -j 2

# Release build (LTO thin, stripped)
cargo build --release -j 2

# Run desktop console + System Tray + embedded HTTP/WS API
cargo run

# Run headless API only (no GPUI window; ideal for API/scripting tests)
$env:AUDIORIST_AUDIO_BACKEND = "mock"
cargo run -- --headless

# Formatting, linting, and full test suite
cargo fmt --check
cargo clippy --all-targets -j 2 -- -D warnings
cargo test -j 2 -- --test-threads=1
```

## Architecture & Engineering Guardrails

Audiorist is organized with strict inward dependencies (see [docs/ARCHITECTURE.md](./docs/ARCHITECTURE.md)):

| Layer | Directory | Responsibility |
| :--- | :--- | :--- |
| Domain | `src/domain/` | Pure typed mixer, channel, bus, mix, DSP, plugin, soundboard, recorder models, Voicemeeter/VST chain importers, edge validation, traits (`AudioBackend`, `ProfileRepository`), and `MixerService`. No UI, HTTP, or WASAPI crates. |
| Real-Time DSP | `src/dsp/` | Zero-allocation RNNoise, Anti-Feedback AEC & notch destroyer, HPF + 8-band EQ, De-Esser, 2D Intellipan, 3D/8D Spatializer, Gate, Compressor, Limiter, meters, and 32-band FFT spectrum. |
| Plugin Host | `src/plugins/` | Native Windows x64 VST3 / VST2 / CLAP scanner, non-blocking audio rack, and dedicated STA Win32 `HWND` editor thread. |
| Audio Engine | `src/audio/` | Standalone Windows WASAPI engine (`PROCESS_LOOPBACK`, `AudioPolicyConfig` auto-isolation, multi-device capture/render, Soundboard, `16/24/32-bit float` WAV recorder) + deterministic `MockAudioBackend`. |
| Windows Shell | `src/system/` | MMCSS `"Pro Audio"` scheduling & EcoQoS opt-out, event-driven System Tray, Win32 global hotkeys (`RegisterHotKey`), `.exe` icon extraction, single-instance guard, `HKCU\...\Run` startup, opt-in SHA-256 updater, atomic `settings.json` & `state.json`. |
| Persistence | `src/storage/` | `InMemoryProfileRepository` and atomic `JsonFileProfileRepository`. |
| Control API | `src/api/` | Embedded Tokio + Axum 0.8 REST & WebSocket server (`127.0.0.1:1824`). |
| Desktop UI | `src/ui/` | Event-driven GPUI 0.3 studio console (`gpui-kit` + `gpui-design`, 17 themes, decoupled 60 Hz leaf meters, zero idle spin). |

### Non-Negotiable Rules

1. **Zero real-time allocations or locks**: Never allocate on the heap, block on a mutex, log, or call syscalls on the audio callback thread.
2. **Zero idle CPU spin**: Deliver meter, spectrum, and state updates via change-gated channels (`watch::Sender::send_if_modified` / event broadcasts). Do not add idle poll timers.
3. **Validate at every edge**: Reject `NaN`/`Inf`, out-of-range parameters, and unsafe paths in `src/domain/validation.rs`.
4. **Keep hardware optional**: Any new hardware or OS integration must remain testable via `MockAudioBackend` / `InMemoryProfileRepository`.

## Pull Request Checklist

- [ ] Keep changes focused and minimal; avoid unrelated refactors.
- [ ] Add or update unit/integration tests for behavioral changes.
- [ ] Pass `cargo fmt --check`, `cargo clippy --all-targets -j 2 -- -D warnings`, and `cargo test -j 2 -- --test-threads=1`.
- [ ] Update user-facing documentation (`README.md`, `docs/ARCHITECTURE.md`) and website (`site/`) when adding endpoints, shortcuts, env vars, or user-visible features.
