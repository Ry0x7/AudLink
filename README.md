<div align="center">
  <img src="assets/audtato.svg" alt="AudTato Horizon Cut Logo" width="112" height="112" />
  <h1>AudTato</h1>
  <p><strong>A small audio mixer and per-app router for Windows, written in Rust.</strong></p>

  <p>
    <a href="https://github.com/Ry0x7/AudTato/releases/latest"><img src="https://img.shields.io/badge/release-v0.2.6-0A84FF?style=flat-square" alt="Release v0.2.6" /></a>
    <img src="https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-1E2430?style=flat-square&logo=windows&logoColor=white" alt="Windows 10/11 x64" />
    <img src="https://img.shields.io/badge/stack-Rust%20%2B%20GPUI%200.3-DEA584?style=flat-square&logo=rust&logoColor=black" alt="Rust + GPUI 0.3" />
    <a href="./LICENSE"><img src="https://img.shields.io/badge/license-MIT-30D158?style=flat-square" alt="MIT License" /></a>
    <a href="https://audtato.ry0x7.dev/"><img src="https://img.shields.io/badge/website-Live%20Site-5E5CE6?style=flat-square" alt="Live Website" /></a>
    <a href="https://github.com/sponsors/Ry0x7"><img src="https://img.shields.io/badge/Sponsor-GitHub-EA4AAA?style=flat-square&logo=githubsponsors&logoColor=white" alt="GitHub Sponsors" /></a>
    <a href="https://ko-fi.com/ry0x7"><img src="https://img.shields.io/badge/Support-Ko--fi-FF5E5B?style=flat-square&logo=kofi&logoColor=white" alt="Ko-fi" /></a>
  </p>
</div>

AudTato gives each app, mic and device its own fader, sends one mix to your headphones and another to your stream, and adds effects to any channel. It's a single native exe with no account and no required hardware. Think Elgato Wave Link or Voicemeeter, only lighter.

## Install

[**Download the v0.2.6 installer**](https://github.com/Ry0x7/AudTato/releases/download/v0.2.6/AudTato-Setup-0.2.6-x64.exe). It installs for your user only, with no admin prompt.

Want portable? Get the [zip](https://github.com/Ry0x7/AudTato/releases/download/v0.2.6/AudTato-0.2.6-win64-portable.zip) or just [`audtato.exe`](https://github.com/Ry0x7/AudTato/releases/download/v0.2.6/audtato.exe). The [installer guide](./installer/README.md) covers the scripts.

## What you get

- Per-app capture with no virtual cable or driver.
- A Wave Link style matrix or a Voicemeeter Potato style console, plus up to 8 custom mixes.
- Noise removal, EQ, gate, compressor, limiter, auto-gain, ducking, spatial audio, and VST3, VST2 and CLAP plugins.
- Soundboard, WAV recorder, global hotkeys, mini mode and themes.
- Portable backup export/import and automatic migration from AudLink.
- A local [control API](./docs/ARCHITECTURE.md#control-api) for Stream Deck and scripts.

### Sending a mix to Discord or OBS

That needs a virtual output. If Wave Link, Voicemeeter or Sonar is installed, AudTato can use its devices with that app closed. Otherwise install the free [VB-Cable](https://vb-audio.com/Cable/), click **Refresh Devices** on the Routing page, then **Route Stream Mix**.

## Compared

| | **AudTato** | Wave Link | Voicemeeter Banana |
| :--- | :---: | :---: | :---: |
| Hardware | Any | Elgato Wave / Stream Deck+ | Any |
| Per-app capture | Built into Windows | Kernel driver | Kernel driver |
| Plugins | VST3, VST2, CLAP | VST3 / AU | External host |
| Spatial audio and spectrum | Yes | No | No |
| Size | 18 MB exe, ~65 MB RAM | ~250+ MB RAM | Legacy UI |
| License | MIT | Proprietary | Donationware |

## Shortcuts

| Keys | Action |
| :--- | :--- |
| `F1` | Built-in guide |
| `Space` | Cycle what you hear: My Mix, Stream, Both |
| `M` / `Shift+M` | Mute selected channel: monitor / stream |
| `S` / `L` / `B` | Solo / link faders / bypass effects |
| Arrows | Change gain and channel |
| `Shift+Scroll` / double click | Fine adjust / reset a slider |
| `Esc` | Close popover or sheet |
| `Ctrl+Shift+M` / `H` | Mute mic / toggle audition (global, rebindable) |
| `Ctrl+Shift+O` / `R` | Cycle outputs / record (global) |
| `Ctrl+Shift+W` / `A` | Mini mode / show or hide (global) |

## Build from source

Needs Rust stable and Visual Studio 2022 Build Tools (C++ and Windows SDK).

```powershell
git clone https://github.com/Ry0x7/AudTato.git
cd AudTato
cargo run --release -j 2
```

Add `-- --minimized` to start in the tray, or `-- --headless` for the API only.

## Docs

[Architecture](./docs/ARCHITECTURE.md) · [Roadmap](./ROADMAP.md) · [Installer](./installer/README.md) · [Virtual audio driver](./drivers/audtato-vad/README.md) · [Contributing](./CONTRIBUTING.md) · [Security](./SECURITY.md) · [License](./LICENSE)

## Support AudTato

AudTato is free and open source. If it's useful, you can support it on [GitHub Sponsors](https://github.com/sponsors/Ry0x7) or [Ko-fi](https://ko-fi.com/ry0x7).
