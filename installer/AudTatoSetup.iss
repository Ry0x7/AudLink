; AudTatoSetup.iss -- Inno Setup 6 script for AudTato
; Produces dist\AudTato-Setup-<ver>-x64.exe (build via build-installer.ps1, or
; ISCC "/DMyAppVersion=0.2.8" installer\AudTatoSetup.iss).
; Installs per-user (%LOCALAPPDATA%\Programs\AudTato, no UAC) by default; the dialog
; lets the user choose an all-users install instead.

#ifndef MyAppVersion
  #define MyAppVersion "0.2.8"
#endif
#define MyAppName "AudTato"
#define MyAppExeName "audtato.exe"
#define RepoRoot "..\"
#define DriverBin AddBackslash(SourcePath) + "..\drivers\audtato-vad\bin"
; The optional driver is offered only when a built & signed package is present at compile time.
#define HasDriver FileExists(DriverBin + "\AudTatoVAD.sys")

[Setup]
AppId={{8E4A2B71-0F3D-4C9A-A1E6-5B7D2F90C341}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher=Chryypt
SetupIconFile=..\assets\audtato.ico
DefaultDirName={autopf}\AudTato
DefaultGroupName=AudTato
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
CloseApplications=yes
CloseApplicationsFilter={#MyAppExeName}
RestartApplications=yes
OutputDir=dist
OutputBaseFilename=AudTato-Setup-{#MyAppVersion}-x64
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesInstallIn64BitMode=x64compatible
UninstallDisplayName=AudTato
UninstallDisplayIcon={app}\{#MyAppExeName},0

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "startup"; Description: "Launch AudTato when Windows starts"; GroupDescription: "Startup:"; Flags: unchecked
#if HasDriver
Name: "driver"; Description: "Install AudTato Virtual Audio Driver"; GroupDescription: "Optional driver:"; Flags: unchecked
#endif

[Files]
; Main app: the cargo release binary from the repo root (validated by ISCC at compile time).
Source: "{#RepoRoot}target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
; Bundled PowerShell installer/uninstaller (Apps & Features fallback for per-user installs).
Source: "install-audtato.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "uninstall-audtato.ps1"; DestDir: "{app}"; Flags: ignoreversion
#if HasDriver
Source: "{#DriverBin}\AudTatoVAD.inf"; DestDir: "{app}\driver"; Flags: ignoreversion
Source: "{#DriverBin}\AudTatoVAD.sys"; DestDir: "{app}\driver"; Flags: ignoreversion
Source: "{#DriverBin}\AudTatoVAD.cat"; DestDir: "{app}\driver"; Flags: ignoreversion skipifsourcedoesntexist
#endif

[Icons]
Name: "{group}\AudTato"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\{#MyAppExeName}"
Name: "{group}\Uninstall AudTato"; Filename: "{uninstallexe}"
Name: "{autodesktop}\AudTato"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
; Optional logon startup (per-user Run key -> audtato.exe --minimized).
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; \
  ValueName: "AudTato"; ValueData: """{app}\{#MyAppExeName}"" --minimized"; \
  Flags: uninsdeletevalue; Tasks: startup

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,AudTato}"; \
  Flags: nowait postinstall skipifsilent
; In-app updates run Setup with /SILENT: relaunch AudTato once files are replaced.
Filename: "{app}\{#MyAppExeName}"; Flags: nowait runasoriginaluser; Check: WizardSilent
; Optional: link only (VB-Cable is third-party and never bundled).
Filename: "https://vb-audio.com/Cable/"; \
  Description: "Download free VB-Cable (optional virtual mic for Discord/OBS)"; \
  Flags: postinstall nowait shellexec unchecked skipifsilent; Check: not IsVbCableInstalled
#if HasDriver
Filename: "{sys}\pnputil.exe"; \
  Parameters: "/add-driver ""{app}\driver\AudTatoVAD.inf"" /install"; \
  StatusMsg: "Installing AudTato Virtual Audio Driver..."; \
  Flags: runhidden waituntilterminated; Tasks: driver; \
  Check: DriverPackagePresent
#endif

#if HasDriver
[UninstallRun]
Filename: "{sys}\pnputil.exe"; \
  Parameters: "/delete-driver AudTatoVAD.inf /uninstall /force"; \
  Flags: runhidden waituntilterminated; RunOnceId: "RemoveAudTatoDriver"
#endif

; User recordings/profiles under %LOCALAPPDATA%\AudTato and %APPDATA%\AudTato are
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
  Result := FileExists(ExpandConstant('{app}\driver\AudTatoVAD.inf'))
            and FileExists(ExpandConstant('{app}\driver\AudTatoVAD.sys'));
end;
#endif
