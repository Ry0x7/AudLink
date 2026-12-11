; AudLinkSetup.iss -- Inno Setup 6 script for AudLink
; Produces dist\AudLink-Setup-<ver>-x64.exe (build via build-installer.ps1, or
; ISCC "/DMyAppVersion=0.2.0" installer\AudLinkSetup.iss).
; Installs per-user (%LOCALAPPDATA%\Programs\AudLink, no UAC) by default; the dialog
; lets the user choose an all-users install instead.

#ifndef MyAppVersion
  #define MyAppVersion "0.2.0"
#endif
#define MyAppName "AudLink"
#define MyAppExeName "audlink.exe"
#define RepoRoot "..\"
#define DriverBin AddBackslash(SourcePath) + "..\drivers\audlink-vad\bin"
; The optional driver is offered only when a built & signed package is present at compile time.
#define HasDriver FileExists(DriverBin + "\AudLinkVAD.sys")

[Setup]
AppId={{8E4A2B71-0F3D-4C9A-A1E6-5B7D2F90C341}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher=Chryypt
SetupIconFile=..\assets\audlink.ico
DefaultDirName={autopf}\AudLink
DefaultGroupName=AudLink
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
CloseApplications=yes
CloseApplicationsFilter={#MyAppExeName}
RestartApplications=yes
OutputDir=dist
OutputBaseFilename=AudLink-Setup-{#MyAppVersion}-x64
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesInstallIn64BitMode=x64compatible
UninstallDisplayName=AudLink
UninstallDisplayIcon={app}\{#MyAppExeName},0

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "startup"; Description: "Launch AudLink when Windows starts"; GroupDescription: "Startup:"; Flags: unchecked
#if HasDriver
Name: "driver"; Description: "Install AudLink Virtual Audio Driver"; GroupDescription: "Optional driver:"; Flags: unchecked
#endif

[Files]
; Main app: the cargo release binary from the repo root (validated by ISCC at compile time).
Source: "{#RepoRoot}target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
; Bundled PowerShell installer/uninstaller (Apps & Features fallback for per-user installs).
Source: "install-audlink.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "uninstall-audlink.ps1"; DestDir: "{app}"; Flags: ignoreversion
#if HasDriver
Source: "{#DriverBin}\AudLinkVAD.inf"; DestDir: "{app}\driver"; Flags: ignoreversion
Source: "{#DriverBin}\AudLinkVAD.sys"; DestDir: "{app}\driver"; Flags: ignoreversion
Source: "{#DriverBin}\AudLinkVAD.cat"; DestDir: "{app}\driver"; Flags: ignoreversion skipifsourcedoesntexist
#endif

[Icons]
Name: "{group}\AudLink"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\{#MyAppExeName}"
Name: "{group}\Uninstall AudLink"; Filename: "{uninstallexe}"
Name: "{autodesktop}\AudLink"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
; Optional logon startup (per-user Run key -> audlink.exe --minimized).
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; \
  ValueName: "AudLink"; ValueData: """{app}\{#MyAppExeName}"" --minimized"; \
  Flags: uninsdeletevalue; Tasks: startup

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,AudLink}"; \
  Flags: nowait postinstall skipifsilent
; In-app updates run Setup with /SILENT: relaunch AudLink once files are replaced.
Filename: "{app}\{#MyAppExeName}"; Flags: nowait runasoriginaluser; Check: WizardSilent
; Optional: link only (VB-Cable is third-party and never bundled).
Filename: "https://vb-audio.com/Cable/"; \
  Description: "Download free VB-Cable (optional virtual mic for Discord/OBS)"; \
  Flags: postinstall nowait shellexec unchecked skipifsilent; Check: not IsVbCableInstalled
#if HasDriver
Filename: "{sys}\pnputil.exe"; \
  Parameters: "/add-driver ""{app}\driver\AudLinkVAD.inf"" /install"; \
  StatusMsg: "Installing AudLink Virtual Audio Driver..."; \
  Flags: runhidden waituntilterminated; Tasks: driver; \
  Check: DriverPackagePresent
#endif

#if HasDriver
[UninstallRun]
Filename: "{sys}\pnputil.exe"; \
  Parameters: "/delete-driver AudLinkVAD.inf /uninstall /force"; \
  Flags: runhidden waituntilterminated; RunOnceId: "RemoveAudLinkDriver"
#endif

; User recordings/profiles under %LOCALAPPDATA%\AudLink and %APPDATA%\AudLink are
; intentionally kept on uninstall; shortcuts/startup/app files are removed by Inno.

[Code]
function IsVbCableInstalled: Boolean;
begin
  Result := RegKeyExists(HKLM, 'SYSTEM\CurrentControlSet\Services\VBAudioVACWDM')
            or (IsWin64 and RegKeyExists(HKLM64,
              'SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\VB:VBCABLE {87459874-1236-4469-8854-789654123654}'));
end;

#if HasDriver
function DriverPackagePresent: Boolean;
begin
  Result := FileExists(ExpandConstant('{app}\driver\AudLinkVAD.inf'))
            and FileExists(ExpandConstant('{app}\driver\AudLinkVAD.sys'));
end;
#endif
