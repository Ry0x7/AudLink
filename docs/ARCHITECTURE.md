# AudTato architecture

AudTato is one Rust binary: a GPUI 0.3 desktop app (`gpui-kit`, imported as `gpui`), a WASAPI audio engine and a local Axum API. The domain code in the middle depends on none of them. Adapters implement its `AudioBackend` and `ProfileRepository` traits, and mocks do the same for tests.

## Layout

```text
src/
├── domain/   mixer, bus, mix, DSP and plugin types, validation, MixerService
├── dsp/      per-channel processing
├── plugins/  VST3, VST2 and CLAP scanner, rack and editor windows
├── audio/    WASAPI engine, per-app loopback, soundboard, recorder, mock backend
├── system/   tray, hotkeys, realtime priority, startup, updater, settings, backup
├── storage/  in-memory and JSON file profiles
├── api/      Axum REST and WebSocket server
└── ui/       design system, components, layout, pages, overlays
tests/        API, invariant and live audio tests
installer/    install scripts, portable zip, Inno Setup
drivers/      optional virtual audio driver
```

## Rules that must hold

- **Audio thread:** no heap allocation, blocking locks, syscalls or logging. State arrives through a lock-free ring buffer, plugins are called with `try_lock`, and NaN, Inf and subnormal samples are removed.
- **No idle work:** meters publish only when values visibly change, meter ticks redraw only the meters, and hidden windows skip the FFT. The one periodic timer runs while recording.
- **Recovery:** a supervisor loop handles unplugged devices, sleep and stalled clocks, then reattaches your preferred device.
- **Workspaces:** the Wave Link and Potato layouts are saved separately. Switching resets DSP state and crossfades.
- **Echo safety:** `System` and `Mic` stay off `A1` by default, and duplicate captures of one device are dropped. Discord Stream Safe keeps voice chat out of game and screen capture.
- **Faders:** linked faders apply the same dB change to both buses. Solo affects the monitor bus only.

## Input validation

`src/domain/validation.rs` checks every REST, WebSocket, UI and JSON input before state changes. It rejects NaN, infinity and path separators in file names.

| Value | Limit |
| --- | --- |
| Gain | -96 to +12 dB (-96 is silence) |
| EQ | 20 Hz to 20 kHz, ±24 dB, Q 0.1 to 20 |
| Names | 1 to 48 characters, no control characters |
| Channels / custom mixes | 16 / 8 |
| Sample rates | 44.1, 48, 88.2, 96, 192 kHz |
| Buffer | 32 to 4096 frames |

## DSP order

Each channel runs these in order, then its plugin rack:

1. Noise removal (RNNoise)
2. Echo cancel and feedback suppression
3. High-pass filter and 8-band EQ
4. Auto-gain and voice enhancer
5. De-esser
6. Tone, pan and mono
7. Spatial audio
8. Audio enhancer
9. Gate, compressor, limiter and mic ducking

Plugin output is clamped, a crashing plugin is skipped on the next start, and plugin editors run on their own thread.

## Control API

Listens on `127.0.0.1:1824`. Errors look like `{ "error": { "code", "message", "field" } }`.

| Method | Endpoint | Purpose |
| :--- | :--- | :--- |
| `GET` | `/health`, `/api/v1/state` | Status and full mixer state |
| `GET` | `/api/v1/devices`, `/apps`, `/diagnostics/routing` | Devices, apps with audio, routing problems |
| `GET`, `PATCH` | `/api/v1/sessions`, `/sessions/volume`, `/sessions/mute` | Windows per-app volume |
| `GET`, `POST` | `/api/v1/channels`, `/from-app`, `/auto-separate`, `/reorder` | List, create and order channels |
| `GET`, `PATCH`, `DELETE` | `/api/v1/channels/{id}` | One channel |
| `PUT`, `POST` | `/api/v1/channels/{id}/{source,dsp,spatial,anti-feedback,preset,mixes/{mix_id}}` | Channel settings |
| `GET`, `POST`, `PATCH`, `DELETE` | `/api/v1/mixes`, `/api/v1/buses/{bus}` | Custom mixes and buses |
| `POST` | `/api/v1/presets/voicemeeter-potato`, `/discord-stream-safe` | Presets |
| `GET`, `POST`, `PATCH`, `DELETE` | `/api/v1/plugins`, `/scan`, `/channels/{id}/plugins*` | Plugins and their editors |
| `GET`, `POST`, `DELETE` | `/api/v1/soundboard/*`, `/api/v1/recorder/*` | Soundboard and recordings |
| `PUT` | `/api/v1/master/{audition,dual-output}`, `/engine/config` | Outputs and engine |
| `GET`, `POST`, `PUT`, `DELETE` | `/api/v1/profiles*` | Profiles |
| `GET`, `POST` | `/api/v1/backup/{export,import,legacy}` | App backups and AudLink migration |
| `GET` | `/api/v1/ws` | Live state, meters and commands |

## Environment variables

| Variable | Default | Meaning |
| :--- | :--- | :--- |
| `AUDTATO_BIND_ADDR` | `127.0.0.1:1824` | API address |
| `AUDTATO_AUDIO_BACKEND` | `auto` | `auto`, `wasapi` or `mock` |
| `AUDTATO_PROFILES_DIR` | `%LOCALAPPDATA%\AudTato\profiles` | Profile folder |
| `AUDTATO_STATE_PATH` | `%LOCALAPPDATA%\AudTato\state.json` | Saved mixer state |
| `AUDTATO_HEADLESS` | `false` | No window |
| `AUDTATO_SAMPLE_RATE` | `48000` | Sample rate in Hz |
| `AUDTATO_BUFFER_FRAMES` | `256` | Buffer size |
| `AUDTATO_LOG_FILTER` | `audtato=info,tower_http=info` | Log filter |

## Packaging

The install scripts are per user and need no admin. Releases ship an Inno Setup installer and a portable zip. `drivers/audtato-vad/` is an unfinished, optional WDK driver, only needed to show AudTato mixes as Windows audio devices.

## Verify

```powershell
cargo fmt --check
cargo clippy --all-targets -j 2 -- -D warnings
cargo test -j 2 -- --test-threads=1
cargo build --release -j 2
```
