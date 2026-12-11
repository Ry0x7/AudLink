# AudLink Virtual Audio Driver (`AudLinkVAD`)

A root-enumerated Windows 10/11 x64 virtual-audio driver package (WDK
WaveRT / PortCls miniport skeleton, SysVAD-style) plus build/install scripts.

## First: you usually do **not** need this driver

AudLink already captures audio with **zero driver**:

- **Per-app process loopback** — capture/decrypt any running app (game,
  browser, Discord…) directly, no virtual cable required.
- **Microphone / physical devices** — normal WASAPI capture.

Install this driver only when you want AudLink endpoints to appear as
**real Windows Sound devices** that other apps can pick, e.g.:

- `AudLink Stream Mix` as OBS/Twitch/YouTube's microphone input,
- `AudLink Mic FX` as Discord/Zoom's processed-mic input,
- `AudLink Game` / `AudLink Music` … as playback devices apps can target,
  with matching loopback capture pins.

## Endpoints

| Endpoint | Direction | Notes |
| --- | --- | --- |
| AudLink System | Render + Loopback | stereo 48 kHz float |
| AudLink Game | Render + Loopback | |
| AudLink Music | Render + Loopback | |
| AudLink Voice Chat | Render + Loopback | |
| AudLink Browser | Render + Loopback | |
| AudLink SFX | Render + Loopback | |
| AudLink Mic FX | Capture | processed mic out for Discord/OBS/Zoom |
| AudLink Stream Mix | Capture | full stream mix for OBS/Twitch/YouTube |
| AudLink Aux Mix | Capture | secondary virtual output |

Hardware ID `ROOT\AUDLINK_VAD`. All GUIDs in `AudLinkVAD.inf` /
`endpoints.h` / `driver.cpp` are fresh AudLink-owned values; see
`docs/REA_WAVELINK_FINDINGS.md` §10.2 — nothing here collides with any
other vendor's hardware IDs, setup-class GUIDs, device-interface GUIDs, or
MediaCategories GUIDs.

## Build (needs WDK)

Prerequisites: Visual Studio 2022 (C++ workload) + Windows Driver Kit (WDK).

```powershell
cd drivers\audlink-vad
.\build-driver.ps1            # Release; or -Configuration Debug
```

`build-driver.ps1` auto-detects MSBuild + `Windows Kits\10`, builds
`AudLinkVAD.sys`, runs `Inf2Cat`, creates/reuses a local dev certificate
(`CN=AudLink Dev Test`), signs the `.sys` and `.cat`, and stages a signed
package in `bin\` (`AudLinkVAD.inf`, `.sys`, `.cat`, cert). If the WDK is
missing it prints install guidance and exits.

### Honest status of the driver code

The data path is real: a per-endpoint lock-free float ring bridges each
render pin to its loopback/capture pin (stereo 48 kHz 32-bit float,
`FloatRing` in `driver.h`), and the WaveRT stream implements
allocate/position/`CopyTo`/`CopyFrom`/`Silence`. Still skeletal before
production: full KS topology/filter descriptor publication for all nine
endpoints and the user-mode bridge that feeds `Mic FX`/`Stream Mix`/`Aux
Mix` from the AudLink mixer. Expect to finish those against the SysVAD
sample before WHQL submission.

## Install — Test-Signing Mode (development only)

```powershell
# elevated PowerShell:
bcdedit /set testsigning on     # then reboot; a watermark appears
cd drivers\audlink-vad
.\install-driver.ps1            # pnputil /add-driver ... /install
.\uninstall-driver.ps1          # devcon remove + pnputil /delete-driver
```

`install-driver.ps1` checks the test-signing state via `bcdedit` and warns
if a dev-signed package would be refused.

## Install — production (WHQL)

Windows (x64) refuses unsigned/test-signed kernel drivers. For end users,
submit the package through Microsoft Partner Center (Hardware Dev Center)
for **attestation or WHQL certification signing**, then ship the signed
`.cat`/`.sys` (the Inno Setup script in `..\..\installer\` bundles them
when present under `drivers\audlink-vad\bin\`). Never ship the dev test
certificate.

## Files

| File | Purpose |
| --- | --- |
| `AudLinkVAD.inf` | install info, service, MediaCategories/interface GUIDs |
| `driver.h` / `endpoints.h` | shared types, ring bridge, endpoint table |
| `driver.cpp` / `adapter.cpp` / `minwavert.cpp` | PortCls entry, adapter, WaveRT miniport |
| `AudLinkVAD.vcxproj` | MSBuild WDK project (`WindowsKernelModeDriver10.0`, x64) |
| `build-driver.ps1` | build + Inf2Cat + dev-cert signing |
| `install-driver.ps1` / `uninstall-driver.ps1` | elevated install/remove |
