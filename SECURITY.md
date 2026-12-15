# Security Policy

## Supported Versions

| Version | Supported |
| :--- | :--- |
| `0.2.x` | Yes |
| `0.1.x` | No (upgrade to `0.2.x`) |

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Instead, report vulnerabilities privately through **GitHub Security Advisories** on this repository (`Security` -> `Advisories` -> `Report a vulnerability`):
https://github.com/Ry0x7/Audiorist/security/advisories/new

Include:
- A description of the issue and potential impact
- Steps to reproduce (or a minimal proof-of-concept)
- Affected version / commit hash and Windows version

We aim to acknowledge reports within 72 hours and coordinate a fix before public disclosure.

## Native Runtime & Win32 Transparency Notes

Audiorist is a native desktop audio application with a small, explicit local attack surface:

- **Local-Only Control API**: By default, the embedded Axum HTTP/WebSocket API binds strictly to loopback (`127.0.0.1:1824`, configurable via `AUDIORIST_BIND_ADDR`). Do not bind to `0.0.0.0` on untrusted networks, as the local control API is designed for local hotkeys/Stream Deck automation without network authentication.
- **Native VST3 / VST2 / CLAP Plugin Loading**: Audio plugins are native Windows DLLs loaded in-process (`libloading`) with native Win32 `HWND` editor windows. Only scan and load plugins from trusted vendors; Audiorist sanitizes plugin audio outputs (`NaN`/`Inf`/subnormal clamping to `±4.0`), but a malicious native plugin executes with the current user's privileges.
- **No Elevation Required for the App**: `audiorist.exe` and `installer/install-audiorist.ps1` run strictly under the current user account (`%LOCALAPPDATA%\Programs\Audiorist`, `%LOCALAPPDATA%\Audiorist\settings.json`, `HKCU\...\Run`). Only the optional kernel virtual audio driver in `drivers/audiorist-vad/` requires Administrator privileges and proper driver signing.
- **No Telemetry & Opt-In Updates**: Audiorist collects zero telemetry and makes zero background network requests by default. Only when you explicitly opt into **Settings → App Updates** (off by default) does Audiorist perform a single WinHTTP GitHub Releases check at launch or on demand, enforcing a strict GitHub URL allowlist and SHA-256 verification against `SHA256SUMS.txt` before applying any update.
