; AudioristSetup.iss -- Inno Setup 6 script for Audiorist
; Produces dist\Audiorist-Setup-<ver>-x64.exe (build via build-installer.ps1, or
; ISCC "/DMyAppVersion=0.2.4" installer\AudioristSetup.iss).
; Installs per-user (%LOCALAPPDATA%\Programs\Audiorist, no UAC) by default; the dialog
; lets the user choose an all-users install instead.

#ifndef MyAppVersion
  #define MyAppVersion "0.2.4"
#endif
#define MyAppName "Audiorist"
#define MyAppExeName "audiorist.exe"
#define RepoRoot "..\"
#define DriverBin AddBackslash(SourcePath) + "..\drivers\audiorist-vad\bin"
; The optional driver is offered only when a built & signed package is present at compile time.
#define HasDriver FileExists(DriverBin + "\AudioristVAD.sys")

[Setup]
AppId={{8E4A2B71-0F3D-4C9A-A1E6-5B7D2F90C341}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher=Chryypt
SetupIconFile=..\assets\audiorist.ico
DefaultDirName={autopf}\Audiorist
DefaultGroupName=Audiorist
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
CloseApplications=yes
CloseApplicationsFilter={#MyAppExeName}
RestartApplications=yes
OutputDir=dist
OutputBaseFilename=Audiorist-Setup-{#MyAppVersion}-x64
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesInstallIn64BitMode=x64compatible
UninstallDisplayName=Audiorist
UninstallDisplayIcon={app}\{#MyAppExeName},0

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "startup"; Description: "Launch Audiorist when Windows starts"; GroupDescription: "Startup:"; Flags: unchecked
#if HasDriver
Name: "driver"; Description: "Install Audiorist Virtual Audio Driver"; GroupDescription: "Optional driver:"; Flags: unchecked
#endif

[Files]
; Main app: the cargo release binary from the repo root (validated by ISCC at compile time).
Source: "{#RepoRoot}target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
; Bundled PowerShell installer/uninstaller (Apps & Features fallback for per-user installs).
Source: "install-audiorist.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "uninstall-audiorist.ps1"; DestDir: "{app}"; Flags: ignoreversion
#if HasDriver
Source: "{#DriverBin}\AudioristVAD.inf"; DestDir: "{app}\driver"; Flags: ignoreversion
Source: "{#DriverBin}\AudioristVAD.sys"; DestDir: "{app}\driver"; Flags: ignoreversion
Source: "{#DriverBin}\AudioristVAD.cat"; DestDir: "{app}\driver"; Flags: ignoreversion skipifsourcedoesntexist
#endif

[Icons]
Name: "{group}\Audiorist"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\{#MyAppExeName}"
Name: "{group}\Uninstall Audiorist"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Audiorist"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
; Optional logon startup (per-user Run key -> audiorist.exe --minimized).
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; \
  ValueName: "Audiorist"; ValueData: """{app}\{#MyAppExeName}"" --minimized"; \
  Flags: uninsdeletevalue; Tasks: startup

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,Audiorist}"; \
  Flags: nowait postinstall skipifsilent
; In-app updates run Setup with /SILENT: relaunch Audiorist once files are replaced.
Filename: "{app}\{#MyAppExeName}"; Flags: nowait runasoriginaluser; Check: WizardSilent
; Optional: link only (VB-Cable is third-party and never bundled).
Filename: "https://vb-audio.com/Cable/"; \
  Description: "Download free VB-Cable (optional virtual mic for Discord/OBS)"; \
  Flags: postinstall nowait shellexec unchecked skipifsilent; Check: not IsVbCableInstalled
#if HasDriver
Filename: "{sys}\pnputil.exe"; \
  Parameters: "/add-driver ""{app}\driver\AudioristVAD.inf"" /install"; \
  StatusMsg: "Installing Audiorist Virtual Audio Driver..."; \
  Flags: runhidden waituntilterminated; Tasks: driver; \
  Check: DriverPackagePresent
#endif

#if HasDriver
[UninstallRun]
Filename: "{sys}\pnputil.exe"; \
  Parameters: "/delete-driver AudioristVAD.inf /uninstall /force"; \
  Flags: runhidden waituntilterminated; RunOnceId: "RemoveAudioristDriver"
#endif

; User recordings/profiles under %LOCALAPPDATA%\Audiorist and %APPDATA%\Audiorist are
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
  Result := FileExists(ExpandConstant('{app}\driver\AudioristVAD.inf'))
            and FileExists(ExpandConstant('{app}\driver\AudioristVAD.sys'));
end;
#endif
