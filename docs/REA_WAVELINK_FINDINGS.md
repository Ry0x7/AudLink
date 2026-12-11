# REA Wave Link Findings

> Research artifact for Audiorist. Read-only reverse engineering of the locally installed Elgato Wave Link audio stack.
>
> - **Date:** 2026-12-11
> - **Machine:** Windows (win32), workspace `E:\Github\audiorist`
> - **Target:** `C:\Program Files\Elgato\WaveLinkDriver` (driver package + `WavelinkSEService.exe`)
> - **Not present:** `WaveLink.exe` (the Wave Link GUI application) is not installed on this machine. Nothing in this report describes the GUI binary.
> - **Tooling:** REA 6.8.0 CLI via `npx -y rea-agents@6.8.0` (no `rea` binary installed), portable/target-free PE tools only (`inspect-pe-imports`, `inspect-native-exports`, `inspect-pe-resources`, `inspect-pe-certificates`, `inspect-pe-load-config`), plus read-only static string extraction, INF/XML parsing, and read-only registry/PnP queries. No disassembler (Ghidra/IDA) was configured or used, so no code was decompiled.

Evidence protocol: every claim below is tagged **[OBS]** (observed directly from a shipped artifact or live registry/PNP state), **[INF]** (inference from observed data), or **[UNK]** (unknown / not established). REA Evidence IDs are listed in Appendix A.

---

## 1. Scope and Method

- The driver package directory was inventoried recursively and every file hashed with SHA-256.
- `WavelinkSEService.exe` was inspected with REA's portable PE parsers (imports, exports, resources, certificates, load configuration/TLS).
- The driver setup manifests (`*.inf`, `*.xml`, `custom.ini`) were parsed as text.
- Static ASCII/UTF-16LE strings were extracted read-only from the service and kernel drivers to find device/interface names.
- Service, COM and device-interface registrations were read from the registry; installed audio endpoints and devices were listed through PnP. Nothing on disk or in the registry was modified.
- `C:\Program Files\Elgato` contains only `WaveLinkDriver` and `VSTs`; no Wave Link GUI executable or app data directory was found. **[OBS]**

---

## 2. Artifact Inventory

All paths under `C:\Program Files\Elgato\WaveLinkDriver`. Sizes in bytes; SHA-256 computed locally.

| File | Size | SHA-256 |
| :--- | ---: | :--- |
| `WavelinkSEService.exe` | 749,904 | `B37EB75C6B4CF72A1E3FE0E5C2DD110499B7D7FAFAF9FF31703ACF8E27219632` |
| `msvcp140.dll` | 575,056 | `A4C2229BDC2A2A630ACDC095B4D86008E5C3E3BC7773174354F3DA4F5BEB9CDE` |
| `vcruntime140.dll` | 119,888 | `02C6AA0E6E624411A9F19B0360A7865AB15908E26024510E5C38A9C08362C35A` |
| `vcruntime140_1.dll` | 49,640 | `7DD9AA02E271C68CA6D5F18D651D23A15D7259715AF43326578F7DDE27F37637` |
| `DriverSetup\drivers\custom.ini` | 307 | `77AC8EA889B6BFC6B9928AE863D4E317D0C85179B76FD598BF28BF17946A0487` |
| `DriverSetup\drivers\ElgatoUsbAudio.cat` | 16,320 | `913FC3F6B788A7F109320643C453E6A711EC348B8463912AAE55EF5B6FF8F90E` |
| `DriverSetup\drivers\ElgatoUsbAudio.inf` | 402,188 | `A5D3EE3BE4777AA91AD28ECE690C1D53CE310EECD1D556396D42430E8D9B8DC9` |
| `DriverSetup\drivers\ElgatoUsbAudio.sys` | 437,968 | `211F30D539A5B7480B16993D85152EC7A8C098B1C9AE1963CA4578808D014841` |
| `DriverSetup\drivers\ElgatoUsbAudioapi.dll` | 276,992 | `D40EFE93544A60ACCD23BEF4F4C8A4B92C0947B8885CB379B16736667E4A14A3` |
| `DriverSetup\drivers\ElgatoUsbAudioapi_x64.dll` | 310,784 | `467ED9695299ADBEB546286B9060D72074166222C7F2DCBEBD16787EA4D3B60B` |
| `DriverSetup\drivers\ElgatoUsbAudioasio.dll` | 234,496 | `FA1A5F450191972B59043BEDE7DE98F9B025E7E39CEE1D7480698D59DD0EEF11` |
| `DriverSetup\drivers\ElgatoUsbAudioasio_x64.dll` | 267,776 | `8B7800C756324513FD06D66036F5C9A7510DE19BA2AFB0A457FB14CC79C477D1` |
| `DriverSetup\drivers\ElgatoUsbAudioks.cat` | 16,636 | `0E5D72172502F29A93659D2AF30ECB338AEB1CF2C5A9830373876A143E4B3327` |
| `DriverSetup\drivers\ElgatoUsbAudioks.inf` | 25,584 | `3F8E1C6B268619AE8B91D9D2F99779CCC30A46C2E4494F9ED18CDB2C5E3D6612` |
| `DriverSetup\drivers\ElgatoUsbAudioks.sys` | 54,992 | `D4F76596C8070C0EB6BC9E8F7968D92B61CE1D476B3C39F50DEC18A782484DDD` |
| `DriverSetup\drivers\ElgatoUsbAudio_dfu.cat` | 15,397 | `7CB37F50B59460F2273C0CC6F9CE3E739CE3CD5E4C3DAA6F2E6003645C0657DA` |
| `DriverSetup\drivers\ElgatoUsbAudio_dfu.inf` | 17,698 | `6B61C0E05178C648FDFB06F799788D2DEB3FC00800FDF45501328BB5CB794343` |
| `DriverSetup\drivers\ElgatoUsbAudio_mixer.sys` | 58,064 | `A357C8B51828AD8AC505F525969F163CD09BE602407A7155F17E8FCAF311A5ED` |
| `DriverSetup\drivers\ElgatoVirtUsbAudioEmu.cat` | 12,303 | `8AB5403921D560A3EA538CA937F9ABC2A0ECB76DC5E2FC9DFB012A96D396F0EE` |
| `DriverSetup\drivers\ElgatoVirtUsbAudioEmu.inf` | 11,984 | `F1EFF46099D0BD22BDE0E31749C9D49D7E16C6FF3316AFD9C3E0E3FF80A9AAD9` |
| `DriverSetup\drivers\ElgatoVirtUsbAudioEmu.sys` | 102,112 | `453EB98F793E0D08CC5AC4F9A65A85A84FCE16569FE2C419C5924D55E12B493E` |
| `DriverSetup\drivers\tlsetupfx.exe` | 1,473,024 | `AD445BF63A9997C424BE61CDFF8CB48EA7258F8E9F512908A3BD2C667547864D` |
| `DriverSetup\drivers\tlsetupfx_apps.xml` | 303 | `2E5EF3FA9E18BA962D1175D2D750E217D4653FD7BA44152FF5674B33EAD08635` |
| `DriverSetup\drivers\tlsetupfx_device_emu.xml` | 4,789 | `AA958A65677A0DC851B46B4DA8EF461BC33F24FEF4EC8FC28D033E942AA5ACF6` |
| `DriverSetup\drivers\tlsetupfx_drv.xml` | 5,732 | `CD57CA92FEB58B67742AB5B153C4713C1C215B9B7EC85FC82637359B4A678087` |
| `DriverSetup\drivers\tlsetupfx_main.xml` | 3,876 | `6193D71E071A2E61DD0BACC4126B865961A393029BB273934599B8F55EB7E7EC` |

File version metadata (from PE version resources): **[OBS]**

| Artifact | FileVersion | Product / Description |
| :--- | :--- | :--- |
| `ElgatoUsbAudio.sys` | 6.14.0.0 | TUSBAudio Class Driver |
| `ElgatoUsbAudioks.sys` | 6.14.0.0 | TUSBAudio Kernel Streaming Driver |
| `ElgatoUsbAudio_mixer.sys` | 6.14.0.0 | TUSBAudio Mixer Plugin |
| `ElgatoUsbAudioapi*.dll` | 6.14.0.0 | TUSBAudio API DLL |
| `ElgatoUsbAudioasio*.dll` | 6.14.0.0 | TUSBAudio ASIO DLL |
| `ElgatoVirtUsbAudioEmu.sys` | 1.10.0.0 | TUsbDevEmu Driver — Company: Thesycon Software Solutions GmbH & Co. KG |
| `tlsetupfx.exe` | 2.24.0.0 | TL-SetupFX — Company: ToriLogic GmbH & Co. KG |
| `WavelinkSEService.exe` | *(none)* | No version resource in the image |

Authenticode state (`Get-AuthenticodeSignature`, read-only): **[OBS]**

- `WavelinkSEService.exe`: **Valid**, signer `CN="Corsair Memory, Inc."` (Private Organization, Delaware, US).
- All `.sys` and `.cat` driver files: **Valid**, signer `CN=Microsoft Windows Hardware Compatibility Publisher` (WHQL catalog signing).
- `ElgatoUsbAudioapi*.dll`, `ElgatoUsbAudioasio*.dll`, `tlsetupfx.exe`: **NotSigned**.
- Bundled `msvcp140.dll`, `vcruntime140*.dll`: Valid, Microsoft.

---

## 3. REA PE Inspection — `WavelinkSEService.exe`

Evidence: imports `ev_f85cc12f…`, exports `ev_3df0f244…`, resources `ev_eab8008b…`, certificates `ev_50077b4c…`, load config `ev_aeb83734…` (full IDs in Appendix A).

### 3.1 Identity

- PE32+, machine `0x8664` (AMD64), 749,904 bytes, SHA-256 `b37eb75c…19632`. **[OBS]**
- No export directory (nothing exported by name or ordinal). **[OBS]**
- PDB path in strings: `C:\builds\1\wl-win-audio-engine\build\x64\WaveLinkStandaloneEnabler\RelWithDebInfo\WaveLinkSEService.pdb`. **[OBS]**
- Embedded product string: `WaveLinkSEService@1.0.0`. **[OBS]**
- The image has no `RT_VERSION` resource, which is why Windows shows no file version. **[OBS]**

### 3.2 Imports (21 DLLs, 231 imports, no delay-load imports)

Import hash (`pefile` MD5): `c235028ad77bed309ccfe31beadb5fb5`. **[OBS]**

Grouped by capability:

| Area | DLL(s) | Notable imported functions |
| :--- | :--- | :--- |
| Service lifecycle | `ADVAPI32.dll` | `StartServiceCtrlDispatcherW`, `RegisterServiceCtrlHandlerExW`, `SetServiceStatus`, `RegGetValueA` |
| Device access | `SETUPAPI.dll`, `KERNEL32.dll` | `SetupDiGetClassDevsW`, `SetupDiEnumDeviceInterfaces`, `SetupDiGetDeviceInterfaceDetailW`, `SetupDiDestroyDeviceInfoList`, `CreateFileW`, `DeviceIoControl`, `CloseHandle` |
| HTTP client | `WINHTTP.dll` | `WinHttpOpen`, `WinHttpConnect`, `WinHttpOpenRequest`, `WinHttpSendRequest`, `WinHttpReceiveResponse`, `WinHttpQueryHeaders`, `WinHttpCrackUrl`, `WinHttpCloseHandle` |
| Crypto | `bcrypt.dll` | `BCryptOpenAlgorithmProvider`, `BCryptCreateHash`, `BCryptHashData`, `BCryptFinishHash`, `BCryptDestroyHash`, `BCryptGetProperty`, `BCryptCloseAlgorithmProvider` |
| Crash handling | `dbghelp.dll` | `SymInitialize`, `SymFromAddr`, `StackWalk64`, `SymFunctionTableAccess64`, `SymGetModuleBase64` |
| Version query | `VERSION.dll` | `GetFileVersionInfoSizeW`, `GetFileVersionInfoW`, `VerQueryValueW` |
| Window/class | `USER32.dll` | `UnregisterClassW` (only user32 import) |
| Runtime | `MSVCP140.dll`, `VCRUNTIME140.dll`, `VCRUNTIME140_1.dll`, UCRT `api-ms-win-crt-*` | C++/C runtime |

**Observed absence:** no `ws2_32`, `rpcrt4`, `ole32`/`oleaut32`, `httpapi`/`w3wphost`, or named-pipe server APIs (`CreateNamedPipe*`) are imported, and the WinHTTP imports are client-side only. **[OBS]** (absence in the standard import table is an observed absence, not proof that no other loading mechanism exists).

### 3.3 Resources

8 resources, all language 1033: **[OBS]**

- `RT_ICON` (type 3), names 1–6 — 16, 32, 48, 64, 128 px and one 0×0 (PNG-style) icon.
- `RT_GROUP_ICON` (type 14), name 101 (90 bytes) — icon group referencing the six icons.
- `RT_MANIFEST` (type 24), name 1 (381 bytes).

The embedded manifest requests `requestedExecutionLevel level='asInvoker' uiAccess='false'` and declares no dependencies. **[OBS]**

### 3.4 Authenticode Certificate Table

- One WIN_CERTIFICATE entry, type `pkcs7` (2), revision 0x0200, offset 739,328, length 10,576. **[OBS]**
- PKCS#7 signedData, digest algorithm SHA-256. **[OBS]**
- Signer certificate: `Corsair Memory, Inc.` issued by `DigiCert Trusted G4 Code Signing RSA4096 SHA256 2021 CA1`; chain includes DigiCert Trusted Root G4 and DigiCert Assured ID Root CA; a timestamp chain from `DigiCert SHA256 RSA4096 Timestamp Responder 2025 1` is also embedded. **[OBS]**
- REA does not verify signatures or chains; the separate `Get-AuthenticodeSignature` check reports **Valid** on this machine. **[OBS]**

### 3.5 Load Configuration and TLS

- TLS directory present (RVA 497184, 40 bytes); TLS raw data in `.tls`; **callback array is empty** (`callbacks: []`, examined 0). **[OBS]**
- Load config (320 bytes): security cookie at `0x140085240`; GuardFlags = `IMAGE_GUARD_CF_INSTRUMENTED` (raw 256); CF check function `0x140093000`, CF dispatch `0x140093020`, XFG check `0x140093010` in `.00cfg`; no CF function table entries, no SafeSEH table (PE32+). **[OBS]**
- REA notes the CFG flag is a linker claim, not proof that control-flow-guard instrumentation is enforced. **[OBS]**

### 3.6 Strings of Interest (static, read-only)

Extracted from ASCII/UTF-16LE runs: **[OBS]**

- `WaveLinkSEService` / `WaveLinkSEService@1.0.0`
- `{3D05FE72-3001-4B8C-A2E6-F33CC7AF3736}` (the virtual-device interface GUID declared in `ElgatoVirtUsbAudioEmu.inf`)
- `ElgatoVirtUsbAudioEmu`
- `Sentry_WaveLinkSE` and a Sentry ingest DSN: `https://24e4ed225a514ba1e7a879ece1c8fd9a@o324181.ingest.us.sentry.io/4510846621908992`
- `SOFTWARE\Microsoft\Windows NT\CurrentVersion`
- PDB path quoted in §3.1
- `Emulated device stopped (wave device present)`

No named-pipe, HTTP-server, or COM-server strings were found. **[OBS]**

---

## 4. Service Registration and Runtime Role

Read from the live registry: **[OBS]**

```
HKLM\SYSTEM\CurrentControlSet\Services\WavelinkSEService
    Type          = 0x10   (SERVICE_WIN32_OWN_PROCESS)
    Start         = 0x2    (auto start)
    ErrorControl  = 0x1
    ImagePath     = "C:\Program Files\Elgato\WaveLinkDriver\WavelinkSEService.exe"
    DisplayName   = Elgato Wave Link standalone enabler
    ObjectName    = LocalSystem
    Description   = Enables Elgato Wave virtual devices
```

- The service runs as `LocalSystem`, starts automatically, and is described as a **standalone enabler** for the virtual devices. **[OBS]**
- Its imports (SetupAPI + `DeviceIoControl` + `CreateFileW`) show it locates a device interface and sends IOCTLs to a kernel driver; the interface GUID string found in the binary is `{3D05FE72-3001-4B8C-A2E6-F33CC7AF3736}`. **[OBS for imports/string] → [INF] that this GUID is the control channel** (the exact `CreateFileW` path is not visible statically without disassembly).
- It uses WinHTTP only as a client (update/telemetry) and Sentry for crash/error reporting. **[OBS]**

---

## 5. Driver Package Architecture

### 5.1 Package composition

The `.inf`/`tlsetupfx` manifests describe four device/driver families plus user-mode components: **[OBS]**

1. **`ElgatoUsbAudio.inf`** (USB function driver, Thesycon TUSBAudio class driver) + `ElgatoUsbAudio.sys` + `ElgatoUsbAudio_mixer.sys` plugin.
2. **`ElgatoUsbAudioks.inf`** (KS/Media class filter, Thesycon `tusbaudioks.sys`).
3. **`ElgatoVirtUsbAudioEmu.inf`** (root-enumerated virtual USB audio emulator, Thesycon `TUsbDevEmu`).
4. **`ElgatoUsbAudio_dfu.inf`** (WinUSB firmware-update interface for Wave hardware).
5. **`custom.ini` + API/ASIO DLLs** registered as COM in-process servers.

The installer framework is ToriLogic TL-SetupFX (`tlsetupfx.exe`, `tlsetupfx_*.xml`), and the setup uses `ElgatoVirtUsbAudioEmu.inf` as the root-enumerated device and `ElgatoUsbAudioks.inf` + `ElgatoUsbAudio_dfu.inf` as the main driver set (`tlsetupfx_drv.xml`). **[OBS]**

Provider strings: the audio INFs declare `Corsair Memory, Inc.` as manufacturer/provider. Driver dates: `ElgatoUsbAudio*.inf` DriverVer `05/20/2026, 6.14.0.17989`; `ElgatoVirtUsbAudioEmu.inf` DriverVer `07/21/2025, 1.10.0.15439`. **[OBS]**

### 5.2 GUIDs and identifiers

| Identifier | Value | Declared in |
| :--- | :--- | :--- |
| Device interface (virtual audio control) | `{3D05FE72-3001-4B8C-A2E6-F33CC7AF3736}` | `ElgatoVirtUsbAudioEmu.inf` (`Parameters\InterfaceGuid`), also embedded in `WavelinkSEService.exe` |
| Device setup class (root device) | `{F19DF225-B284-4E31-9D89-CB63DB8982AD}` | `ElgatoVirtUsbAudioEmu.inf` (`ClassGuid`, `Parameters\DevClassGuid`) |
| Device setup class (USB audio function) | `{5F42AEC0-8A2E-43C2-A712-556698A714A1}` | `ElgatoUsbAudio.inf` (`ClassGuid`, class `ElgatoUsbAudio_sc`) |
| Root device hardware ID | `root\ElgatoVirtUsbAudio{9E266642-956B-4989-A6F1-478431433A8C}` | `ElgatoVirtUsbAudioEmu.inf` |
| KS audio interface | `{6994AD04-93EF-11D0-A3CC-00A0C9223196}` (`KSCATEGORY_AUDIO`) | `ElgatoUsbAudioks.inf` |
| KS proxy CLSID | `{17CCA71B-ECD7-11D0-B908-00A0C9223196}` | `ElgatoUsbAudioks.inf`, `ElgatoUsbAudioks.sys` |
| TUSBAudio API COM server | `{D13B4A82-DC42-4F12-A001-551312FF0755}` — "TUSBAudio API DLL" | `custom.ini`, live `HKCR\CLSID` |
| ASIO driver | `{DF97FA2F-F5C8-4F45-BC38-D4316CB5C5DC}` — "Wave Link ASIO" | `custom.ini`, live `HKCR\CLSID` |
| ASIO driver 2 | `{E2280112-ADA4-4409-AE6A-308925974AA8}` — "Wave Link Virtual ASIO" | `custom.ini`, live `HKCR\CLSID` |
| DFU / bootloader interface | `{22970438-8085-4D11-BF56-1DABB28D73EF}` | `ElgatoUsbAudio_dfu.inf` |

Live registration confirms the ASIO and API CLSIDs are in-process servers pointing at `ElgatoUsbAudioasio_x64.dll` and `ElgatoUsbAudioapi_x64.dll` respectively (ASIO threading model `Apartment`). **[OBS]**

`custom.ini` also declares `[DriverInterface] InterfaceGUID = {D13B4A82-DC42-4F12-A001-551312FF0755}` and hides both ASIO drivers (`AsioHide = 1`). `HKLM\SYSTEM\CurrentControlSet\Services\ElgatoUsbAudio\Parameters\Settings\AsioInstanceCount = 2`. **[OBS]**

### 5.3 Hardware VID/PID matrix

All Elgato hardware uses USB vendor ID `0x0FD9` (Elgato). Observed device models from the INFs: **[OBS]**

| Model | PID | Notes |
| :--- | :--- | :--- |
| Elgato Wave:1 | `0x006E` | audio `MI_00`; DFU `MI_04`; bootloader `0x006F` |
| Elgato Wave:3 | `0x0070` | bootloader `0x0071` |
| Elgato Wave:XLR | `0x007D` | bootloader `0x007E` |
| Elgato Wave Neo | `0x0098` | no `MI_00` in the USB model entry |
| Elgato XLR Dock | `0x00A6` | bootloader `0x00A7` |
| Elgato Wave XLR Pro | `0x00B4` | bootloader `0x00B5` |
| **Elgato Virtual Audio** | **`0x0096`** | the virtual device used by Wave Link; also listed in the emulator license blob |
| Elgato Wave XLR MK.2 | `0x00B6` | bootloader `0x00B7` |
| Elgato XLR Dock MK.2 | `0x00C7` | bootloader `0x00C8` |
| Elgato Wave:3 MK.2 | `0x00CA` | bootloader `0x00CB` |
| Elgato Wave Cornell | `0x00DD` | DFU/bootloader `0x00DE`; also in the audio license blob |
| Corsair VOXARA | `0x2A16` (VID `0x1B1C`) | DFU `MI_04`; bootloader `0x2A15` |

The virtual-audio emulator license blob names only `VID 0x0FD9 PID 0x0096` and `VID 0x0FD9 PID 0x00CD`, while the audio class driver license blob lists 12 pairs (`006E, 0070, 007D, 0098, 00A6, 00B4, 0096, 00B6, 00C7, 00CA, 00CD, 00DD`). **[OBS]**

Installed live device state: `Elgato Virtual Audio` is present as `USB\VID_0FD9&PID_0096\12345678901234` (MEDIA class, status OK) and as `TUSBAUDIO_ENUM\VID_0FD9&PID_0096&KS\12345678901234`, plus `ROOT\ELGATO_ROOT_DEVICE\0000` under class `ElgatoVirtUsbAudioEmu_sc`. **[OBS]**

### 5.4 Virtual USB audio emulator (`ElgatoVirtUsbAudioEmu`)

From `ElgatoVirtUsbAudioEmu.inf` and the `.sys` strings: **[OBS]**

- Root-enumerated device installed by TL-SetupFX (`CreateRootEnumeratedDevice`, hardware ID above).
- Service `ElgatoVirtUsbAudioEmu`, kernel binary `ElgatoVirtUsbAudioEmu.sys` (Thesycon `TUsbDevEmu` 1.10).
- Driver parameters written to the device key: `InterfaceGuid = {3D05FE72-…}`, `DevClassGuid = {F19DF225-…}`, `NamePrefix = ElgatoVirtUsbAudioEmu`.
- The `.sys` contains format strings `\Device\{}_{}_{}`, `\DosDevices\{}_{}_{}` and `{}_Port{}`, plus validation strings "InterfaceGuid value is invalid/zero" and "DevClassGuid value is invalid/zero". This shows the emulator creates device objects/symbolic links from a prefix plus port/instance identifiers. **[OBS for strings] → [INF] for the exact naming scheme** (no disassembly).
- It references `RtlGUIDFromString`, `KeInitializeMutex`, `KeReleaseMutex`, and USB port/hub strings (`Port_#%04u.Hub_#%04u`). **[OBS]**

### 5.5 KS audio driver, mixer plugin and APO

- `ElgatoUsbAudioks.inf` installs `ElgatoUsbAudioks.sys` as a Media-class KS driver over `TUSBAUDIO_ENUM\VID_0FD9&PID_xxxx&MI_00&KS`, with topology interface `KSCATEGORY_AUDIO` / name `Topology`, friendly name `USB Audio Mixer`. **[OBS]**
- For most Wave devices it declares `AddComponent = ElgatoAPO_Component` with `ComponentIds = VEN_CORSAIR&CID_APO`, description `Elgato APO`. This is a Corsair/Elgato audio processing object (APO) attached to the KS filter. **[OBS]**
- `ElgatoUsbAudio.inf` installs `ElgatoUsbAudio.sys` and the `ElgatoUsbAudio_mixer` plugin service; the mixer `.sys` identifies itself as `TUSBAudio Mixer Plugin` / `tusbaudiodsp_mixer.sys` (built 2026-03-20), with mixer channel-count settings (`MixerIn_DeviceInChannelCount`, `MixerIn_PlaybackChannelCount`, `MixerOut_DeviceOutChannelCount`, `MixerOut_RecordChannelCount`, `Mixer_SoftRampLengthMillisec`). **[OBS]**
- `ElgatoUsbAudio.sys` is Thesycon TUSBAudio (PDB `C:\wrk\prj\_Thesycon\USB\TUSBAudio\_main\bin\Release\x64\tusbaudio.pdb`) and implements USB Audio Class descriptors, channel volume/mute, jack sensing and stream-format selection. **[OBS]**
- The APO component is live: `SWD\DRIVERENUM\ELGATOAPO_COMPONENT&3&3B1D6F4B&0` (SoftwareComponent, OK). **[OBS]**

### 5.6 DFU / firmware update path

`ElgatoUsbAudio_dfu.inf` binds the `MI_04` vendor interface of each Wave device (and bootloader PIDs) to WinUSB and sets `DeviceInterfaceGUIDs = {22970438-8085-4D11-BF56-1DABB28D73EF}`. **[OBS]**
On this machine that GUID has no live `DeviceClasses` registration (no device currently in DFU mode). **[OBS]**

### 5.7 TUSBAudio API surface (`ElgatoUsbAudioapi_x64.dll`)

REA export inspection: 83 exports, DLL name `tusbaudioapi.dll`, ordinal base 1. **[OBS]** Capability groups:

- **Device discovery/open:** `TUSBAUDIO_EnumerateDevices`, `GetDeviceCount`, `GetDeviceProperties`, `GetDeviceInstanceIdString`, `GetDeviceContainerIdString`, `OpenDeviceByIndex`, `OpenDeviceByChannelIdString`, `CloseDevice`, `GetDriverInfo`, `GetApiVersion`, `CheckApiVersion`.
- **Channel/stream control:** `GetChannelInfo`, `GetChannelProperties`, `GetChannelIdString`, `GetChannelIndexForChannelIdString`, `GetStreamChannelCount`, `GetStreamChannelIds`, `GetCurrentStreamFormat`, `SetCurrentStreamFormat`, `GetSupportedStreamFormats`, `GetSupportedSampleRates`, `SetSampleRate`, `GetSupportedClockSources`, `GetCurrentClockSource`, `SetCurrentClockSource`, `GetClockSourceStatus`.
- **Volume/mute/metering:** `GetVolume`, `SetVolume`, `GetMute`, `SetMute`, `GetVolumeMuteInfo`, `EnablePeakMeters`, `DisablePeakMeters`, `GetPeakMeters`.
- **ASIO:** `GetASIOInstanceCount`, `GetASIOInstanceAllowed`, `GetASIOInstanceInfo`, `GetASIOInstanceDetails`, `GetASIORelation`, `SetASIOBufferPreferredSize`, `SetPreferredASIODevice`, `ClearPreferredASIODevice`.
- **DSP:** `GetDspProperty`, `SetDspProperty`.
- **Profiles / virtual devices:** `SetSoundDeviceProfile`, `SetVirtualSoundDeviceProfile`, `SetHwChannelHiddenFlags`.
- **Notifications:** `RegisterDeviceNotification`, `RegisterPnpNotification`, `UnregisterPnpNotification`, `ReadDeviceNotification`.
- **Diagnostics:** `QueryDeviceStatistics`, `QueryDriverStatistics`, `ResetDriverStatistics`, `GetExtendedInfo`, `StatusCodeStringA/W`.
- **Firmware/DFU:** `GetFirmwareImage`, `GetFirmwareImageSize`, `LoadFirmwareImageFromFile`, `LoadFirmwareImageFromBuffer`, `UnloadFirmwareImage`, `StartDfuDownload`, `StartDfuUpload`, `StartDfuRevertToFactoryImage`, `EndDfuProc`, `GetDfuStatus`.
- **Raw USB/vendor:** `AudioControlRequestGet/Set`, `ClassVendorRequestIn/Out`, `GetUsbConfigDescriptor`, `GetUsbStringDescriptorString`.
- COM plumbing: `DllRegisterServer`, `DllUnregisterServer`.

`ElgatoUsbAudioasio_x64.dll` exports only `DllRegisterServer`, `DllUnregisterServer`, `DllCanUnloadNow`, `DllGetClassObject` (standard COM in-proc ASIO driver). **[OBS]**

---

## 6. Channel / Bus Topology Declared by the Driver

`ElgatoUsbAudio.inf` writes 34 entries under `HKLM\SYSTEM\CurrentControlSet\Control\MediaCategories\{5226d1xx-7dd0-4ee7-828d-f63664e92c65}`, and all 34 keys are present on this machine. These GUIDs are the language-neutral channel/bus identity used by the driver stack. **[OBS]**

| GUID suffix | Name | GUID suffix | Name |
| :--- | :--- | :--- | :--- |
| `…d101` | Headphones | `…d112` | SFX |
| `…d102` | Wave Link System | `…d113` | Game |
| `…d103` | Wave Link Music | `…d114` | Aux 1 |
| `…d104` | Wave Link Browser | `…d115` | Aux 2 |
| `…d105` | Wave Link Voice Chat | `…d116` | XLR Mic 1 |
| `…d106` | Wave Link SFX | `…d117` | XLR Mic 2 |
| `…d107` | Wave Link Game | `…d118` | USB Aux |
| `…d108` | Wave Link Aux 1 | `…d119` | Line In |
| `…d109` | Wave Link Aux 2 | `…d11a` | Personal Mix |
| `…d10a` | Mic In | `…d11b` | Stream Mix |
| `…d10b` | Wave Link Stream | `…d11c` | Chat Mix |
| `…d10c` | Wave Link Monitor | `…d11d` | Recording Mix |
| `…d10d` | Wave Link MicrophoneFX | `…d11e` | Aux Mix |
| `…d10e` | System | `…d11f` | Wave Mic 2 |
| `…d10f` | Music | `…d120` | Wave Mic 3 |
| `…d110` | Browser | `…d121` | Wave Mic 4 |
| `…d111` | Voice Chat | `…d122` | Wave Mic 1 |

Pattern: `d101`–`d10d` carry "Wave Link "-prefixed names (Headphones, System, Music, Browser, Voice Chat, SFX, Game, Aux 1, Aux 2, Mic In, Stream, Monitor, MicrophoneFX); `d10e`–`d122` carry short names plus mic/mix identities (System…Game, Aux 1/2, XLR Mic 1/2, USB Aux, Line In, Personal/Stream/Chat/Recording/Aux Mix, Wave Mic 1–4). The full prefix is `{5226d1XX-7dd0-4ee7-828d-f63664e92c65}`. **[OBS]**

Installed `MMDevAPI` audio endpoints whose adapter is `Elgato Virtual Audio` (read from PnP; `{0.0.0…}` endpoints are render, `{0.0.1…}` capture by Windows convention): **[OBS]**

- Render: `System`, `Game`, `Spotify`, `Discord`, `VALORANT`, `Aux 2`, `Wave Mic 1`, `Wave Mic 2`, `Wave Mic 4`, `Microphone (Shure MV7+)` *(endpoint named "Microphone" but registered under a render ID)*.
- Capture: `Mic`, `Speaker`, `IEM Audio`, `Record Mix`, `Aux Mix`, `Wave Mic 3`.
- Endpoint IDs are of the form `SWD\MMDEVAPI\{0.0.0.00000000}.{GUID}` (render) / `SWD\MMDEVAPI\{0.0.1.00000000}.{GUID}` (capture).

Several entries have PnP status `Unknown` (not currently present/active) while others are `OK`; this reflects live device state at inspection time. **[OBS]**

The endpoint friendly names (e.g. `Spotify`, `Discord`, `VALORANT`) are almost certainly assigned by the Wave Link application or the user, not by the INF (the INF only declares the adapter model name `Elgato Virtual Audio` and the MediaCategories roles). Because `WaveLink.exe` is not installed, the present names are residue from an earlier Wave Link installation. **[INF]**

---

## 7. IPC / Coexistence Surface

Observed facts:

1. **Device-interface IOCTL channel:** `ElgatoVirtUsbAudioEmu` exposes interface `{3D05FE72-3001-4B8C-A2E6-F33CC7AF3736}`; the live `DeviceClasses` key is `##?#ROOT#ELGATO_ROOT_DEVICE#0000#{3d05fe72-…}` with `DeviceInstance = ROOT\ELGATO_ROOT_DEVICE\0000`. `WavelinkSEService.exe` contains that GUID string and imports `CreateFileW`/`DeviceIoControl`. **[OBS]**
2. **No named-pipe/RPC/socket server:** the service imports no `CreateNamedPipe*`, `rpcrt4`, `ws2_32`, `ole32` server APIs; WinHTTP is client-only. **[OBS]**
3. **Root device is a singleton:** only `ROOT\ELGATO_ROOT_DEVICE\0000` exists; class `ElgatoVirtUsbAudioEmu_sc`. **[OBS]**
4. **Service ownership:** `WavelinkSEService` runs as LocalSystem, auto-start, and is the only Elgato service of that name. Kernel services `ElgatoUsbAudio`, `ElgatoUsbAudioks`, `ElgatoUsbAudio_mixer`, `ElgatoVirtUsbAudioEmu` run from the DriverStore. **[OBS]**
5. **Two ASIO instances** are configured (`AsioInstanceCount = 2`), with hidden ASIO control panels. **[OBS]**
6. **Telemetry/crash reporting:** Sentry DSN embedded in the service. **[OBS]**

---

## 8. Inferences

Tagged **[INF]**; these go beyond what a static artifact or registry read directly proves.

1. `WavelinkSEService.exe` is a thin LocalSystem enabler that opens `{3D05FE72-…}` via SetupAPI/`CreateFileW` and configures the emulated virtual USB audio device with `DeviceIoControl` IOCTLs; it does not host an IPC server of its own. (Imports + GUID string + root device registration.)
2. The virtual device is presented to Windows as a USB audio device (`VID_0FD9&PID_0096`), which is why both `USB\VID_0FD9&PID_0096` and `TUSBAUDIO_ENUM\VID_0FD9&PID_0096&KS` instances appear. The `ElgatoVirtUsbAudioEmu` driver is the emulated USB controller/device and the Thesycon TUSBAudio stack is the class driver on top.
3. The two MediaCategories name families (`Wave Link X` vs short `X`) represent the same logical buses under a legacy/full name and a short alias (e.g. "Wave Link Stream" vs "Stream Mix"/"Stream"; "Wave Link Monitor" vs "Monitor"), used by the app and the driver respectively.
4. The APO (`VEN_CORSAIR&CID_APO`) and the mixer plugin are where Wave Link's DSP/FX (MicrophoneFX, EQ, etc.) is applied; the TUSBAudio API exposes `GetDspProperty`/`SetDspProperty` to configure it.
5. The `ElgatoUsbAudioapi_x64.dll` COM API is the vendor control surface used by both the Wave Link app and the service; it is the cleanest documented-by-exports way to query channel IDs, volume/mute, DSP properties and ASIO instances without touching private IOCTLs.
6. Endpoint names such as `Spotify`, `Discord`, `VALORANT` are app/user-assigned labels persisted in the registry from an earlier Wave Link install, not driver-declared names.
7. The DFU interface is for firmware updates of physical Wave devices; it is unrelated to the virtual audio path.

---

## 9. Unknowns and Limitations

- **[UNK]** `WaveLink.exe` (the GUI) is not installed, so its UI, Stream Deck API, profile format, and app-level routing logic were not analyzed at all.
- **[UNK]** No disassembly/decompilation was performed (no Ghidra/IDA provider configured). The exact IOCTL codes, structures, and the meaning of `{}_Port{}` / `\Device\{}_{}_{}` are not established.
- **[UNK]** The service was not run or debugged; no runtime observation (process, handle, IOCTL traffic) was captured.
- **[UNK]** It is not established whether the virtual endpoints exist without `WavelinkSEService` running, nor what happens if it is stopped.
- **[UNK]** The exact channel counts/capabilities of each endpoint (mono/stereo, sample rates, loopback support) were not queried through WASAPI/KS.
- **[UNK]** Whether WASAPI loopback on these endpoints is supported by the driver is not established from static data.
- **[UNK]** Which layer applies the DSP (APO vs mixer plugin vs app) is inferred from names/registrations, not observed in execution.
- **[UNK]** The `.cat` files are WHQL-signed, but individual driver binary signatures were only checked through catalog validation; no independent cryptographic verification was done beyond `Get-AuthenticodeSignature`.
- **[UNK]** The `ElgatoVirtUsbAudioEmu` license blob contains a customer id and tag; their licensing semantics are not interpreted here.
- Bounded negative results: "no named-pipe/RPC/socket imports" is bounded to the standard PE import table of `WavelinkSEService.exe`; it does not prove the service never communicates that way through dynamically resolved APIs.

---

## 10. Audiorist Integration Spec

This section converts the findings into concrete guidance for the Rust + GPUI implementation. Audiorist's architecture (see `docs/ARCHITECTURE.md`) already models channels, dual Monitor/Stream buses, DSP chains, WASAPI backend and a local Axum API.

### 10.1 Endpoint matching patterns and friendly-name heuristics

Match strongest-to-weakest; never rely on a friendly name alone.

1. **PnP instance ID (primary, language-independent):**
   - Virtual Wave Link device: `TUSBAUDIO_ENUM\VID_0FD9&PID_0096&KS\...` and parent `USB\VID_0FD9&PID_0096\...`.
   - Root emulator: `ROOT\ELGATO_ROOT_DEVICE\0000` (class `ElgatoVirtUsbAudioEmu_sc`, class GUID `{F19DF225-B284-4E31-9D89-CB63DB8982AD}`).
   - Physical Wave hardware: `USB\VID_0FD9&PID_{006E,0070,007D,0098,00A6,00B4,00B6,00C7,00CA}` (`&MI_00` for the audio function); DFU is `&MI_04`, bootloader is the +1 PID.
2. **MMDevAPI endpoint ID:** `SWD\MMDEVAPI\{0.0.0.00000000}.{GUID}` (render) / `{0.0.1.00000000}.{GUID}` (capture) resolved back to its container/device instance. Store the endpoint GUID in profiles, not the display name.
3. **MediaCategories GUID (channel role):** read `HKLM\SYSTEM\CurrentControlSet\Control\MediaCategories\{5226d1XX-7dd0-4ee7-828d-f63664e92c65}` → `Name`. Use this to classify a bus (System, Game, Music, Browser, Voice Chat, SFX, Aux 1/2, Stream Mix, Monitor Mix, Mic FX, Personal/Chat/Recording/Aux Mix, Wave Mic 1–4, XLR Mic 1/2, USB Aux, Line In, Headphones).
4. **Friendly-name heuristic (fallback only):** the adapter suffix ` (Elgato Virtual Audio)` plus a known role name. Normalize by trimming, case-folding, and stripping the adapter suffix; keep a configurable alias map because names are user-editable, localized, and persisted from older installs. The observed names include `System`, `Game`, `Spotify`, `Discord`, `VALORANT`, `Aux 2`, `Wave Mic 1/2/3/4`, `Mic`, `Speaker`, `IEM Audio`, `Record Mix`, `Aux Mix`, `Stream Mix`, `Monitor Mix`.
5. **`AudioDeviceInfo::is_elgato_virtual`:** true when (a) the device instance ID starts with `TUSBAUDIO_ENUM\VID_0FD9&PID_0096` or `USB\VID_0FD9&PID_0096`, or (b) the endpoint's adapter friendly name ends with `(Elgato Virtual Audio)`, or (c) its container/root device is `ROOT\ELGATO_ROOT_DEVICE\0000`. Log all three signals and prefer (a)/(c) on conflict.

### 10.2 Service coexistence guidelines

- **Treat `WavelinkSEService.exe` as an owner, not a dependency to replace.** It is auto-start LocalSystem and owns `{3D05FE72-3001-4B8C-A2E6-F33CC7AF3736}`. Do not open that interface for write IOCTLs, do not stop/restart/disassemble the service, and do not modify its registry key.
- **Never install a competing driver for** `root\ElgatoVirtUsbAudio{9E266642-956B-4989-A6F1-478431433A8C}`, `USB\VID_0FD9&PID_0096`, or `TUSBAUDIO_ENUM\VID_0FD9&PID_0096&KS`. Audiorist's own virtual device (if any) must use its own hardware ID, interface GUID and setup class.
- **Do not re-register Elgato CLSIDs** `{D13B4A82-DC42-4F12-A001-551312FF0755}`, `{DF97FA2F-F5C8-4F45-BC38-D4316CB5C5DC}`, `{E2280112-ADA4-4409-AE6A-308925974AA8}`. Use the existing TUSBAudio API read-only if needed, or avoid it entirely.
- **Do not write MediaCategories GUIDs** in the `{5226d101…}`–`{5226d122…}` range; if Audiorist registers its own channel roles, use a fresh GUID namespace.
- **Use WASAPI shared mode** for capture/render of Wave Link endpoints. Avoid exclusive-mode locks, `AUDCLNT_STREAMOPTIONS_RAW`, or format changes that could disrupt the Elgato service and other apps. Query `IAudioClient::GetMixFormat` and let Windows resample.
- **Graceful degradation:** enumerate Elgato endpoints as normal inputs/outputs; if the service/device is absent, fall back to the next default device with a non-blocking UI banner (matches the `Explicit UI States` in ARCHITECTURE).
- **Detection:** presence check = `TUSBAUDIO_ENUM\VID_0FD9&PID_0096` device + `WavelinkSEService` service state. Surface it read-only in the UI ("Wave Link stack detected").
- **No endpoint renaming** of Elgato devices from Audiorist; keep identity by GUID in profiles.
- **Telemetry/network:** Audiorist must not proxy or interfere with the service's WinHTTP/Sentry traffic.

### 10.3 Clean-room Wave Link feature parity checklist

Checklist derived from declared topology and API surface. `EVID` = evidence strength in this investigation.

| # | Feature | Wave Link evidence | Audiorist mapping | Status |
| :-- | :--- | :--- | :--- | :--- |
| 1 | Virtual app inputs (System, Game, Music, Browser, Voice Chat, SFX, Aux 1, Aux 2) | MediaCategories `d102–d109`, `d10e–d115`; live endpoints | `ChannelKind` + WASAPI capture endpoints | **Declared [OBS]** |
| 2 | Mic inputs (Wave Mic 1–4, XLR Mic 1–2, USB Aux, Line In, Mic In) | MediaCategories `d10a`, `d116–d119`, `d11f–d122` | `ChannelKind::Mic`/`Aux` + device IDs | **Declared [OBS]** |
| 3 | Microphone FX bus | `Wave Link MicrophoneFX` (`d10d`) | DSP chain on mic channel | **Declared [OBS]**, processing layer [INF] |
| 4 | Stream Mix output | `Wave Link Stream` (`d10b`), `Stream Mix` (`d11b`) | `OutputBus::Stream` | **Declared [OBS]** |
| 5 | Monitor Mix output | `Wave Link Monitor` (`d10c`), `Monitor Mix` endpoint | `OutputBus::Monitor` | **Declared [OBS]** |
| 6 | Personal / Chat / Recording / Aux mixes | MediaCategories `d11a`, `d11c`, `d11d`, `d11e`; endpoints `Record Mix`, `Aux Mix` | Extra bus presets (future) | **Declared [OBS]** |
| 7 | Headphones monitoring | `Headphones` (`d101`); `Headphones`/`Speaker` endpoints | Monitor output device selection | **Declared [OBS]** |
| 8 | Per-bus gain/mute/link | TUSBAudio API `Get/SetVolume`, `Get/SetMute`, `GetChannelProperties`; Audiorist already has `linked_faders` | `ChannelState` dual-bus levels + link invariant | **API surface [OBS]**, behavior [INF] |
| 9 | DSP FX chain (EQ/gate/comp/limiter) | APO `VEN_CORSAIR&CID_APO`; `TUSBAUDIO_Get/SetDspProperty`; `ElgatoUsbAudio_mixer.sys` | `DspChainConfig` | **Surface [OBS]**, exact algorithms [UNK] |
| 10 | Low-latency WASAPI / KS streaming | TUSBAudio KS driver, `wdmaudio/ks` registration; ASIO instances | `WasapiAudioBackend` | **Stack [OBS]**, latency figures [UNK] |
| 11 | Loopback routing | Not established from static data | WASAPI loopback capture | **[UNK]** |
| 12 | ASIO support | Two ASIO CLSIDs, `AsioInstanceCount = 2` | Optional ASIO adapter (future) | **Declared [OBS]** |
| 14 | Stream Deck / local control API | Wave Link app feature; app not installed, no evidence here | Audiorist Axum HTTP/WS API (`/api/v1/...`) | **[UNK]** for Wave Link; Audiorist has its own |

### 10.4 Suggested implementation notes

- Persist endpoint identity as `{device_instance_id, endpoint_guid}` and resolve human labels at runtime; never key a profile by `FriendlyName`.
- Model the Wave Link topology as ordinary external endpoints: 8 app channels + mic channels in, Stream/Monitor mixes out. Audiorist's own mixer should not attempt to re-create the Elgato buses while the Elgato stack is present.
- If Audiorist later ships its own virtual audio driver, copy the *pattern* (KS filter + APO + user-mode API) but not the identifiers: new class GUID, new interface GUID, new hardware ID, new MediaCategories namespace, and a documented IOCTL contract.
- Keep `AudioBackend::list_devices` reporting `is_elgato_virtual` (already in the port contract) and add unit tests with recorded device-instance strings from this report.

---

## Appendix A: REA Evidence Index

| Operation | Evidence ID |
| :--- | :--- |
| `inspect_pe_imports` — `WavelinkSEService.exe` | `ev_f85cc12f171d2e8fbcfc339709dc34f6c0f3a0ec649c452970c8f0db230b6246` |
| `inspect_native_exports` — `WavelinkSEService.exe` | `ev_3df0f244b82a4d234fdcd342d3665ed8347bf4c164a070f4131d98cacc41bde1` |
| `inspect_pe_resources` — `WavelinkSEService.exe` | `ev_eab8008b83d76584c9fa458a861d5c4b122a4548407fda9a06a4eaf160d3dfc1` |
| `inspect_pe_certificates` — `WavelinkSEService.exe` | `ev_50077b4c0dceb3677b2ba236c1742261886b8d8fa8c84bc41563f8583c811f2a` |
| `inspect_pe_load_config` — `WavelinkSEService.exe` | `ev_aeb83734d334fee5123dfac0d0644026f9401a92db8367fe9228d30df671e947` |
| `inspect_native_exports` — `ElgatoUsbAudioapi_x64.dll` | `ev_e8252cf04d22a2d504b20e80680081384676da464f32e586600b7e694521cf37` |
| `inspect_native_exports` — `ElgatoUsbAudioasio_x64.dll` | `ev_647637f6ab45f64a2dc15479330c25a4cb38178f1228c42c4791f27cc0f978c5` |

## Appendix B: Commands and Read-Only Sources

```powershell
# REA 6.8.0 (no local rea binary; pinned npx package)
npx -y rea-agents@6.8.0 inspect-pe-imports        "C:\Program Files\Elgato\WaveLinkDriver\WavelinkSEService.exe" --format json
npx -y rea-agents@6.8.0 inspect-native-exports    "C:\Program Files\Elgato\WaveLinkDriver\WavelinkSEService.exe" --format json
npx -y rea-agents@6.8.0 inspect-pe-resources      "C:\Program Files\Elgato\WaveLinkDriver\WavelinkSEService.exe" --format json
npx -y rea-agents@6.8.0 inspect-pe-certificates   "C:\Program Files\Elgato\WaveLinkDriver\WavelinkSEService.exe" --format json
npx -y rea-agents@6.8.0 inspect-pe-load-config    "C:\Program Files\Elgato\WaveLinkDriver\WavelinkSEService.exe" --format json
npx -y rea-agents@6.8.0 inspect-native-exports    "C:\Program Files\Elgato\WaveLinkDriver\DriverSetup\drivers\ElgatoUsbAudioapi_x64.dll" --format json
npx -y rea-agents@6.8.0 inspect-native-exports    "C:\Program Files\Elgato\WaveLinkDriver\DriverSetup\drivers\ElgatoUsbAudioasio_x64.dll" --format json

# Read-only supporting checks
Get-FileHash -Algorithm SHA256   # artifact inventory
Get-AuthenticodeSignature       # signer status
Get-PnpDevice                   # VID_0FD9 / Elgato endpoints
reg query / Get-ChildItem HKLM:  # services, CLSIDs, MediaCategories, DeviceClasses
# Static strings: ASCII + UTF-16LE extraction from PE bytes (no modification)
```

No file under `C:\Program Files\Elgato` was modified. The only repository file written by this research is `docs/REA_WAVELINK_FINDINGS.md`.
