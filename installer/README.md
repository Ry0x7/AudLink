# AudTato Installer

Install AudTato on Windows 10/11 x64. None of these need admin for the app
itself (only the optional kernel driver does).

## Setup installer (recommended)

Download **`AudTato-Setup-0.2.4-x64.exe`** from the
[v0.2.4 release](https://github.com/Ry0x7/AudTato/releases/tag/v0.2.4) (verified against `SHA256SUMS.txt` on the release) and run it.
It installs per-user to `%LOCALAPPDATA%\Programs\AudTato` with no UAC prompt (the
first page lets you pick an all-users install instead), creates Start Menu and
optional Desktop shortcuts with the AudTato logo, registers an
**Apps & Features** entry, and closes a running AudTato cleanly when upgrading.

Once installed, you can optionally turn on **Settings → App Updates** (off by default) to check GitHub Releases once at launch, verify downloads against `SHA256SUMS.txt`, and upgrade silently in place. See the [AudTato website](https://audlink.chryypt.cv/) for quick downloads and feature highlights.

## Instant install from a checkout or the portable zip (no Inno Setup needed)

```powershell
# from a checkout with a built exe (or the portable zip):
cargo build --release -j 2          # if you don't have target\release\audtato.exe yet
.\installer\install-audtato.ps1 -DesktopShortcut -Startup
```

This copies `audtato.exe` to `%LOCALAPPDATA%\Programs\AudTato\`, creates a
Start Menu shortcut (the Desktop one only with `-DesktopShortcut`), registers
an **Apps & Features / Add or Remove Programs** entry, and with `-Startup`
launches AudTato minimized at logon (`--minimized`). Use a custom location
with `-InstallDir C:\path`. Preview everything first with `-WhatIf` (dry run).

Uninstall from **Settings → Apps → AudTato**, or:

```powershell
.\installer\uninstall-audtato.ps1            # keeps recordings/profiles
.\installer\uninstall-audtato.ps1 -RemoveUserData   # deletes them too
```

## Portable zip / setup .exe (build)

```powershell
.\installer\build-installer.ps1                # add -SkipCargo to reuse an existing build
```

Produces `dist\AudTato-<version>-win64-portable.zip` (version read from `Cargo.toml`) (exe + both `.ps1` scripts
+ this README; a signed driver package under `drivers\audtato-vad\bin\` is
bundled into `driver\` when present). If Inno Setup 6 (`ISCC.exe`) is
installed, it also compiles `AudTatoSetup.iss` into
`dist\AudTato-Setup-0.2.4-x64.exe` (`ISCC "/DMyAppVersion=<version>"`).

`AudTatoSetup.iss` offers: per-user/all-users install to `{autopf}\AudTato`,
Start Menu shortcut, optional Desktop shortcut, optional
"Launch AudTato when Windows starts", and an optional
**"Install AudTato Virtual Audio Driver"** task that runs
`pnputil /add-driver` on the bundled `driver\AudTatoVAD.inf`. That task only
appears when a signed `drivers\audtato-vad\bin\AudTatoVAD.sys` exists at compile time. Its uninstaller
removes shortcuts, the startup entry and app files, and preserves user
recordings/profiles.

## Files

| File | Purpose |
| --- | --- |
| `install-audtato.ps1` / `uninstall-audtato.ps1` | instant per-user installer/uninstaller |
| `build-installer.ps1` | cargo build + portable zip + optional Inno compile |
| `AudTatoSetup.iss` | Inno Setup 6 script for `AudTato-Setup-0.2.4-x64.exe` |
