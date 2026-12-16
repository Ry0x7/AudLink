<div align="center">
  <img src="assets/audtato.svg" alt="AudTato Horizon Cut Logo" width="112" height="112" />
  <h1>AudTato</h1>
  <p><strong>Ultra-fast, lightweight Rust + GPUI studio audio mixer, per-app router, and spatial DSP engine for Windows.</strong></p>
  <p>A 100% standalone native replacement for Elgato Wave Link &amp; Voicemeeter — single 18.0 MB executable, ~65 MB RAM, zero idle CPU spin, no account or hardware lock-in.</p>

  <p>
    <a href="https://github.com/Ry0x7/AudTato/releases/latest"><img src="https://img.shields.io/badge/release-v0.2.4-0A84FF?style=flat-square" alt="Release v0.2.4" /></a>
    <img src="https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-1E2430?style=flat-square&logo=windows&logoColor=white" alt="Windows 10/11 x64" />
    <img src="https://img.shields.io/badge/stack-Rust%20%2B%20GPUI%200.3-DEA584?style=flat-square&logo=rust&logoColor=black" alt="Rust + GPUI 0.3" />
    <a href="./LICENSE"><img src="https://img.shields.io/badge/license-MIT-30D158?style=flat-square" alt="MIT License" /></a>
    <a href="https://audtato.ry0x7.dev/"><img src="https://img.shields.io/badge/website-Live%20Site-5E5CE6?style=flat-square" alt="Live Website" /></a>
    <a href="https://github.com/sponsors/Ry0x7"><img src="https://img.shields.io/badge/Sponsor-GitHub-EA4AAA?style=flat-square&logo=githubsponsors&logoColor=white" alt="GitHub Sponsors" /></a>
    <a href="https://ko-fi.com/ry0x7"><img src="https://img.shields.io/badge/Support-Ko--fi-FF5E5B?style=flat-square&logo=kofi&logoColor=white" alt="Ko-fi" /></a>
  </p>
</div>

---

## Why AudTato?

| Feature | **AudTato** | Elgato Wave Link | Voicemeeter Banana |
| :--- | :---: | :---: | :---: |
| **No Hardware Lock-In** | Any mic, DAC, IEM, or speakers | Requires Elgato Wave / Stream Deck+ | Any device |
| **Per-App Capture Without Virtual Cables** | Native Windows `PROCESS_LOOPBACK` | Kernel driver required | Kernel driver required |
| **Wave Link-Style Per-App Auto-Isolation** | WinRT `AudioPolicyConfig` + VB-Cable / Wave Link / VAD | Built-in | Manual Windows Sound routing |
| **Native VST3 / VST2 / CLAP Plugin Rack** | Native `HWND` editors (VST3, VST2, CLAP) | VST3 / AU | External host (Cantabile / Minihost) |
| **Built-In Spatial / 8D Audio & FFT Spectrum** | 3D Binaural, Crossfeed, 8D Orbit, 32-band FFT | No | No |
| **Multi-Bus + Custom Mixes** | `A1`–`A5`, `B1`–`B3` (Potato) + up to 8 Custom Mixes | Monitor + Stream | `A1`–`A3`, `B1`–`B2` |
| **UI & Footprint** | Native Rust + GPUI (18.0 MB exe, ~65 MB RAM) | Qt / Web (~250+ MB RAM) | Legacy GDI UI |
| **Local HTTP + WebSocket Control API** | Built-in Axum API (`127.0.0.1:1824`) | Local WebSocket | MacroButtons / VBAN |
| **License** | **MIT Open Source** | Proprietary | Donationware |

## Key Features

- **100% Standalone Per-App Capture & Multi-Device WASAPI**: Capture any running Windows application directly via `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE` / `EXCLUDE_TARGET_PROCESS_TREE`, with optional Wave Link-style `AudioPolicyConfig` virtual-sink auto-isolation, 1-click **Auto-Separate Running Apps** (plus opt-in launch separation), single-interface duplicate/echo guards (domain + WASAPI capture deduplication, echo-safe un-isolated `B1`/Stream mixing without `A1` speaker doubling, `System` overlap guard, **Discord Stream Safe** 1-click mode isolating voice chat onto Exclusive Monitor or shared passthrough so isolated games and whole-screen shares never echo or capture Discord voices, and inline diagnostic banners with **Fix Overlap**), universal `Stereo` mic defaults (with automatic `MonoLeft` recommendation only on explicit 2-ch XLR audio interfaces), adaptive laptop/inline-IEM `JitterQueue` drift smoothing + native mono-first capture (`src/audio/jitter.rs`, `src/audio/routing_plan.rs`, `Laptop / Headset Anti-Stutter Mode`), Dual Physical Output (`Out: IEM/Headset | Speakers | Both`), 3-way `Hearing: My Mix | Stream | Both` audition, Voicemeeter Potato preset & `.xml` import (`A1`–`A5` hardware + `B1`–`B3` virtual buses in canonical order, VAIO / VAIO Aux / VAIO 3 endpoint binding, independent bus persistence across restarts), strict dual-workspace isolation (`workspace_wavelink.json` and `workspace_voicemeeter.json` alongside `state.json`, independent Simple/Pro mode memory, and automatic startup workspace alignment) with slot-ID DSP resets and click-free 64-sample mode crossfades, and up to `8` dynamic Custom Mixes.
- **Zero-Allocation Real-Time DSP, Auto-Gain, Auto-Ducking & Spatial/8D Audio**: Per-channel K-weighted Mic Auto-Gain (`AutoGain`, noise-floor freeze), `VoiceEnhancer` (plosive guard, breath control, warmth, presence), RNNoise (`nnnoiseless`, 48 kHz and anti-aliased 96 kHz), HPF + 8-band visual parametric EQ (including `FPS Footsteps`) with live 32-band logarithmic FFT spectrum backdrop, split-band De-Esser, `AudioEnhancer` (5 profiles: `Warm Bass`, `Music Clarity`, `Cinema Wide`, `Night Mode`, `FPS Footsteps` with sub-120 Hz bass-mono M/S widener), 0.0 ms 2-pass Mic Sidechain Auto-Ducking on non-mic channels, 2D Intellipan (`Color`/`Position`) & Mono downmix, 3D Binaural Spatializer / Audiophile Crossfeed / 8D Auto-Orbit (`<120 Hz` bass mono) with interactive 360° Radar, Anti-Feedback & Karaoke Shield (85 Hz rumble HPF + 0.0 ms latency PBFDAF Acoustic Echo Canceller + adaptive 8-notch Feedback Destroyer + Hilbert SSB Frequency Shifter), Hysteresis + 120 Hz sidechain-HPF Noise Gate, Soft-Knee Feed-Forward Compressor, Brickwall Peak Limiter, and 7 one-click Voice Presets (`Natural`, `Broadcast`, `Podcast Warm`, `Crisp Clear`, `Quiet Room`, `StudioAutoLevel`, `GamingComms`).
- **MMCSS Real-Time Scheduling, Self-Healing Recovery & Eco Mode**: Lifts the process above Windows 11 EcoQoS throttling (`ProcessPowerThrottling`), runs audio threads under MMCSS `"Pro Audio"` critical priority with x86_64 SSE `FTZ`/`DAZ`, and supports optional Exclusive WASAPI. Zero-busy-spin WASAPI supervisor loop automatically recovers from USB DAC unplugs, HDMI/sleep-wake events, `AUDCLNT_E_DEVICE_INVALIDATED`, and 3-second hung-clock stalls, and re-attaches preferred devices when they return. Lazy DSP state allocation (`NoiseSuppressor`, `AntiFeedbackProcessor`, `SpatialProcessor`, `selected_spectrum`), lazy `JitterQueue` allocation/release, tail-safe silent-channel & unused-bus DSP short-circuiting, zero-FFT hidden-window/`--minimized` telemetry gating, and **Settings → Low-Resource / Eco Laptop Mode** (~15 Hz meters, low-cost static spectrum floor) keep CPU and memory overhead minimal on low-spec laptops.
- **Native VST3 / VST2 / CLAP Hosting & Chain Import**: Scan and run stereo plugins in-process with dedicated STA Win32 `HWND` plugin editor windows, output sanitization (`±4.0` NaN/Inf/subnormal clamp), crash Safe-Boot recovery, and plugin-chain import from Cantabile, Wave Link, or Light Host — tested live with `Elgato VST3`, `MuseFX`, `MONOCORE`, and `Cockos ReaPlugs`.
- **Apple-Pro GPUI 0.3 Studio Console**: 17 curated themes in 3 groups. **Catppuccin** has `Mocha`, `Macchiato`, `Frappé` and `Latte`. **Iconic** has `Tokyo Night`, `Nord`, `Dracula`, `Gruvbox Dark`, `Rosé Pine` and `Everforest Dark`. **Studio Classics** has `Wave Charcoal`, `Obsidian Pro`, `Studio Light`, `Midnight Slate`, `Warm Carbon`, `Emerald Console` and `Rosewood Studio`. Light themes are soft and glare-free, and you can pick a custom accent color (9 choices). A one-click dark/light flip and a built-in `?` / `F1` Guide are also included. Further features: unified frameless titlebar with a calm Simple status pill (`Live` / `Discord Safe` / `Safe Mode`) or technical Pro telemetry pill, decoupled 60 Hz leaf-entity ballistic stereo meters (`MeterStore`, zero full-DOM rebuilds on meter ticks), collapsible sidebar across 6 pages (`Mixer`, `Soundboard`, `Recorder`, `Effects & Plugins`, `Routing`, `Settings`) with a dedicated borderless `Profiles` menu, a single `Wave Link | Potato` switcher with full workspace & settings isolation, an ultra-calm minimalist Wave Link Matrix with pinned mix headers and source captions, wide-screen coupled console layout eliminating dead horizontal gaps between strips and Master Section, a calm hairline 1-screen Voicemeeter Potato Console (ruler-straight alignment across 3 Hardware + 3 Virtual strips, studio-proportioned capped faders, enlarged `A1–A5 / B1–B3` bus & footer buttons, switchable `Apps: Inline | Compact` display with cleaned app names and a roomy dedicated **Apps Modal** featuring perceptual `t^2.6` per-app volume faders and window-wide drag capture via `IAudioSessionManager2` / `ISimpleAudioVolume`, uniform 3-column `HARDWARE OUT` `A1–A5` slots, a unified 8-bus Master Section tray, and an auto-showing Bottom Studio Dock on tall screens (`>= 880px`) with a collapsible `Dock` toggle combining a full-width 3-mode live FFT Spectrum Analyzer (`Bars` / `Curve` / `Mirror`, `Master` or `Selected` strip), Selected Strip Quick FX toggles, Quick Soundboard Pads, and a live Tape Recorder deck), hairline-separated `Mini Mode` (`400×560`) that hides empty unassigned placeholder strips by default with a 1-click reveal toggle, larger 64×64 HD `.exe` app logos, general-use Dual-Output & Audiophile Setup Wizard, Soundboard, lock-free 16-bit / 24-bit / 32-bit float WAV Tape Recorder with wrapping `Source Mix` selector, single-instance foreground window activation, zero-polling Win32 Global Hotkeys (`RegisterHotKey` + Keybind Recorder), System Tray, `--minimized` launch, Windows Startup (`HKCU\...\Run`), and zero idle CPU spin.
- **Embedded Local Control API**: Tokio + Axum 0.8 REST & WebSocket server (`127.0.0.1:1824`) for Stream Deck, hotkeys, and desktop automation.
- **Remembers Everything, Launches Clean**: channels, gains, mutes, EQ/Spatial/RNNoise, VST slots, Custom Mixes, Soundboard pads, and output devices persist to `%LOCALAPPDATA%\AudTato\state.json` alongside isolated `workspace_wavelink.json` and `workspace_voicemeeter.json` snapshots (with independent Simple/Pro mode memory, automatic startup workspace alignment, event-driven debounced autosave, and shutdown flush — zero polling); profiles live in `%LOCALAPPDATA%\AudTato\profiles\` (`Studio`, `Gaming`, `Podcast` seeded once). The GUI starts with no console window, and opt-in **Settings → App Updates** checks GitHub once at launch, verifies the download's SHA-256, then updates and restarts. Optional **GitHub Sponsors** and **Ko-fi** support links live in the titlebar/sidebar **Support** popover, **Settings → System → Support & About**, and a dismissible 3-launch reminder banner.

### Virtual Audio Sinks (Optional — Free via VB-Cable or Existing Wave Link Driver)

- **Zero-Driver out of the box**: per-app capture via Windows `PROCESS_LOOPBACK` needs no driver (and is anti-cheat safe).
- **Already have Elgato Wave Link, Voicemeeter, or SteelSeries Sonar installed?** You can close their apps completely — AudTato automatically detects their installed WHQL virtual endpoints, isolates apps per channel via Windows `AudioPolicyConfig`, and uses them with zero bloat.
- **Need a free virtual cable for Discord/OBS MicFX?** Install free WHQL **VB-Cable** ([vb-audio.com/Cable](https://vb-audio.com/Cable/)) or Voicemeeter's virtual cables, click **Refresh Devices** in AudTato's Routing tab, and click **Route Stream Mix → &lt;Sink&gt;**. AudTato never bundles third-party drivers.

## Quick Download & Install (Windows 10/11 x64)

### Option 1: Setup Installer (Recommended, No Admin Needed)

[**Download AudTato v0.2.4 Installer (.exe)**](https://github.com/Ry0x7/AudTato/releases/download/v0.2.4/AudTato-Setup-0.2.4-x64.exe) and run it. It installs per-user to `%LOCALAPPDATA%\Programs\AudTato` (no UAC prompt), adds Start Menu / optional Desktop shortcuts and an **Apps & Features** entry, and closes a running AudTato cleanly when upgrading.

### Option 2: Portable Release

Download [`AudTato-0.2.4-win64-portable.zip`](https://github.com/Ry0x7/AudTato/releases/download/v0.2.4/AudTato-0.2.4-win64-portable.zip) (or standalone [`audtato.exe`](https://github.com/Ry0x7/AudTato/releases/download/v0.2.4/audtato.exe)) from [**GitHub Releases**](https://github.com/Ry0x7/AudTato/releases/latest), extract it, and run:

```powershell
# 1-line per-user install (%LOCALAPPDATA%\Programs\AudTato, Start Menu, optional Desktop + Startup):
powershell -NoProfile -ExecutionPolicy Bypass -File .\install-audtato.ps1 -DesktopShortcut -Startup
```

Or download and install directly in PowerShell:

```powershell
$zip = "$env:TEMP\AudTato-portable.zip"; Invoke-WebRequest "https://github.com/Ry0x7/AudTato/releases/download/v0.2.4/AudTato-0.2.4-win64-portable.zip" -OutFile $zip; Expand-Archive $zip "$env:TEMP\AudTato" -Force; & "$env:TEMP\AudTato\install-audtato.ps1" -DesktopShortcut -Startup
```

Uninstall anytime via **Settings → Apps → AudTato** or `.\uninstall-audtato.ps1` (preserves `%LOCALAPPDATA%\AudTato` unless `-RemoveUserData` is passed).

### Option 3: Build From Source

Requires Rust stable + Visual Studio 2022 Build Tools (C++ workload & Windows SDK). Pass `-j 2` to keep workstation CPU usage responsive:

```powershell
git clone https://github.com/Ry0x7/AudTato.git
cd AudTato

# Build & run desktop console + System Tray + embedded HTTP/WS API
cargo run --release -j 2

# Launch minimized directly to the Windows System Tray
cargo run --release -j 2 -- --minimized

# Run headless control API server only (no desktop window)
cargo run --release -j 2 -- --headless

# Quality & test verification
cargo fmt --check
cargo clippy --all-targets -j 2 -- -D warnings
cargo test -j 2 -- --test-threads=1

# Build portable release archive
powershell -NoProfile -ExecutionPolicy Bypass -File installer\build-installer.ps1
```

## Keyboard Shortcuts & Global Hotkeys

| Shortcut | Scope | Action |
| :--- | :--- | :--- |
| `F1` | App | Open or close the built-in Guide |
| `Space` | App | Cycle Hearing: `My Mix` → `Stream` → `Both` |
| `M` | App | Toggle Monitor mute on selected channel |
| `Shift+M` | App | Toggle Stream mute on selected channel |
| `S` | App | Toggle Solo on selected channel (Monitor bus only) |
| `L` | App | Toggle Linked Faders on selected channel |
| `B` | App | Toggle DSP Bypass on selected channel |
| `Up` / `Down` | App | Adjust selected channel Monitor gain (`±1.5 dB`) |
| `Left` / `Right` | App | Select previous / next channel strip |
| `Esc` | App | Dismiss active popover, `Sound FX` sheet, or setup wizard |
| `Shift+Scroll` / `Dbl-Click` | App | Fine-adjust any slider / reset fader to `0.0 dB` |
| `Ctrl+Shift+M` | Global | Toggle Mic Mute *(rebindable in Settings)* |
| `Ctrl+Shift+H` | Global | Toggle Audition Mix *(rebindable in Settings)* |
| `Ctrl+Shift+O` | Global | Cycle Dual Output (`IEM/Headset` / `Speakers` / `Both`) |
| `Ctrl+Shift+R` | Global | Start / Stop WAV Recording |
| `Ctrl+Shift+W` | Global | Toggle Mini Mode (`400×560`) |
| `Ctrl+Shift+A` | Global | Show / Hide AudTato from any fullscreen app |

## Environment Variables (`AUDTATO_*`)

All settings have safe local-first defaults and require zero secrets:

| Variable | Default | Description |
| :--- | :--- | :--- |
| `AUDTATO_BIND_ADDR` | `127.0.0.1:1824` | Local HTTP/WebSocket control API socket address |
| `AUDTATO_AUDIO_BACKEND` | `auto` | Audio backend selector: `auto`, `wasapi`, or `mock` |
| `AUDTATO_PROFILES_DIR` | `%LOCALAPPDATA%\AudTato\profiles` | Directory for atomic JSON profile files (`<name>.json`) |
| `AUDTATO_STATE_PATH` | `%LOCALAPPDATA%\AudTato\state.json` | Persisted mixer state restored on launch |
| `AUDTATO_HEADLESS` | `false` | Run without GPUI desktop window (`true`/`1`/`yes`/`on`, or `--headless`) |
| `AUDTATO_SAMPLE_RATE` | `48000` | Sample rate in Hz (`44100`, `48000`, `88200`, `96000`, `192000`) |
| `AUDTATO_BUFFER_FRAMES` | `256` | Audio buffer size in frames (`32..=4096`) |
| `AUDTATO_LOG_FILTER` | `audtato=info,tower_http=info` | `tracing_subscriber` env-filter directive |

## Local HTTP & WebSocket Control API

AudTato embeds a local Axum 0.8 server on `http://127.0.0.1:1824` (errors serialize as `{ "error": { "code", "message", "field" } }`):

| Method | Endpoint | Purpose |
| :--- | :--- | :--- |
| `GET` | `/health` | Liveness, version, active backend, running state, xrun count, channel count |
| `GET` | `/api/v1/state` | Full `MixerState` snapshot |
| `GET` | `/api/v1/devices`, `/api/v1/apps` | Enumerated WASAPI devices & live Windows apps with active audio sessions |
| `GET`, `PATCH` | `/api/v1/sessions`, `/sessions/volume`, `/sessions/mute` | Enumerate & control per-app Windows session volume and mute (`ISimpleAudioVolume`) |
| `GET`, `POST` | `/api/v1/channels`, `/from-app`, `/auto-separate`, `/reorder` | List, create, auto-isolate/auto-separate per-app channels, or reorder strips |
| `GET`, `PATCH`, `DELETE` | `/api/v1/channels/{id}` | Inspect, update (honoring `linked_faders`), or remove a channel |
| `PUT`, `POST` | `/api/v1/channels/{id}/{source,dsp,spatial,anti-feedback,preset,mixes/{mix_id}}` | Bind source, replace DSP chain, configure Spatial/8D or Anti-Feedback, apply preset, or set custom mix send |
| `GET`, `POST`, `PATCH`, `DELETE` | `/api/v1/mixes`, `/api/v1/buses/{bus}` | Manage dynamic Custom Mixes (up to 8, including `A4`/`A5`/`B3`) and `a1`–`a3` / `b1`–`b2` buses |
| `POST`, `GET` | `/api/v1/presets/voicemeeter-potato`, `/discord-stream-safe`, `/api/v1/diagnostics/routing` | Apply Voicemeeter Potato (`A1`–`A5`/`B1`–`B3`) or Discord Stream Safe preset; inspect overlap/echo/feedback diagnostics |
| `GET`, `POST`, `PATCH`, `DELETE` | `/api/v1/plugins`, `/scan`, `/channels/{id}/plugins*` | Scan VST3/VST2/CLAP catalog, load slots, tweak params, open native `HWND` editor |
| `GET`, `POST`, `DELETE` | `/api/v1/soundboard/*`, `/api/v1/recorder/*` | Trigger Soundboard pads; start/stop/list/preview/delete WAV recordings |
| `PUT` | `/api/v1/master/{audition,dual-output}`, `/engine/config` | Switch audition bus, dual physical outputs, or sample rate/buffer size |
| `GET`, `POST`, `PUT`, `DELETE` | `/api/v1/profiles*` | List, save, delete, and atomically restore named studio profiles |
| `GET` | `/api/v1/ws` | Real-time `state`/`meter`/`event` stream + `ping`, `set_gain`, `toggle_mute`, `set_audition`, `activate_profile` |

## Architecture Overview

```text
src/
├── domain/   Pure typed mixer, bus, custom-mix, DSP, routing-guard, plugin, soundboard & recorder contracts + MixerService
├── dsp/      Zero-allocation Auto-Gain, Voice/Audio Enhancer, RNNoise (48/96 kHz), 8-band EQ, De-Esser, Anti-Feedback AEC, Intellipan, 3D/8D Spatial, Gate, Comp, Limiter, 32-band FFT
├── plugins/  Native x64 VST3 / VST2 / CLAP scanner, non-blocking audio rack & dedicated STA HWND editor thread
├── audio/    Standalone Windows WASAPI engine (PROCESS_LOOPBACK, AudioPolicyConfig, adaptive JitterQueue, 0ms Sidechain Ducking, multi-output) + MockAudioBackend
├── system/   Event-driven System Tray, MMCSS realtime, Win32 Hotkeys, 64x64 .exe icon extractor, single-instance, updater & atomic settings.json
├── storage/  InMemoryProfileRepository & atomic JsonFileProfileRepository
├── api/      Embedded Tokio + Axum 0.8 REST & WebSocket server
└── ui/       Event-driven GPUI 0.3 studio console (gpui-kit + gpui-design; 17 themes + 9 accents, 60 Hz leaf meters, `?`/F1 Guide, zero idle spin)
    ├── design/      Color roles & WCAG ink, gpui-design spacing/radii tokens, typography, Lucide icons
    ├── components/  Controls, capsule faders, decoupled 60 Hz leaf meters, app avatars, FFT spectrum
    ├── layout/      Titlebar, sidebar, Master Dock, Potato Studio Dock, root shell
    ├── pages/       Mixer (Wave Link Matrix & Potato Console), Soundboard, Recorder, Effects & Plugins, Routing, Settings
    └── overlays/    Apps Modal, F1 Guide, Setup Wizard, FX sheet, popovers & toasts, support banner, Mini Mode
```

See [docs/ARCHITECTURE.md](./docs/ARCHITECTURE.md) for full invariants, module details, and contracts.

## Documentation & Community

- [Live Website](https://audtato.ry0x7.dev/) · [Architecture](./docs/ARCHITECTURE.md) · [Roadmap](./ROADMAP.md) · [Installer Guide](./installer/README.md) · [Optional Virtual Audio Driver](./drivers/audtato-vad/README.md)
- [Contributing](./CONTRIBUTING.md) · [Security Policy](./SECURITY.md) · [License (MIT)](./LICENSE)

## Support AudTato

AudTato is free and open-source under the MIT License. If it saves you RAM, unlocks your DAC/IEMs, or powers your stream, consider supporting ongoing development:

- **GitHub Sponsors**: [github.com/sponsors/Ry0x7](https://github.com/sponsors/Ry0x7)
- **Ko-fi**: [ko-fi.com/ry0x7](https://ko-fi.com/ry0x7)
