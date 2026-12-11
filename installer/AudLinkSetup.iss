; AudLinkSetup.iss -- Inno Setup 6 script for AudLink 0.1.0
; Produces dist\AudLink-Setup-0.1.0-x64.exe (build via build-installer.ps1 or ISCC directly).
; App installs per-user by default; only the optional driver task needs to elevate.

#define MyAppName "AudLink"
#define MyAppVersion "0.1.0"
#define MyAppExeName "audlink.exe"
#define RepoRoot "..\"
#define DriverBin "..\drivers\audlink-vad\bin"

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
OutputDir=dist
OutputBaseFilename=AudLink-Setup-0.1.0-x64
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesInstallIn64BitMode=x64compatible
UninstallDisplayName=AudLink
UninstallDisplayIcon={app}\audlink.exe

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "startup"; Description: "Launch AudLink when Windows starts"; GroupDescription: "Startup:"; Flags: unchecked
Name: "driver"; Description: "Install AudLink Virtual Audio Driver (if built & signed)"; GroupDescription: "Optional driver:"; Flags: unchecked

[Files]
; Main app: the cargo release binary from the repo root.
Source: "{#RepoRoot}target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
; Bundled PowerShell installer/uninstaller (Apps & Features fallback for per-user installs).
Source: "install-audlink.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "uninstall-audlink.ps1"; DestDir: "{app}"; Flags: ignoreversion
; Optional signed driver package -- only present when drivers\audlink-vad\bin exists.
Source: "{#DriverBin}\AudLinkVAD.inf"; DestDir: "{app}\driver"; Flags: ignoreversion onlyifdoesntexist skipifsourcedoesntexist
Source: "{#DriverBin}\AudLinkVAD.sys"; DestDir: "{app}\driver"; Flags: ignoreversion skipifsourcedoesntexist
Source: "{#DriverBin}\AudLinkVAD.cat"; DestDir: "{app}\driver"; Flags: ignoreversion skipifsourcedoesntexist

[Icons]
Name: "{group}\AudLink"; Filename: "{app}\{#MyAppExeName}"
Name: "{group}\Uninstall AudLink"; Filename: "{uninstallexe}"
Name: "{autodesktop}\AudLink"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
; Optional logon startup (per-user Run key -> audlink.exe --minimized).
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; \
  ValueName: "AudLink"; ValueData: """{app}\{#MyAppExeName}"" --minimized"; \
  Flags: uninsdeletevalue; Tasks: startup

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,AudLink}"; \
  Flags: nowait postinstall skipifsilent
Filename: "{sys}\pnputil.exe"; \
  Parameters: "/add-driver ""{app}\driver\AudLinkVAD.inf"" /install"; \
  StatusMsg: "Installing AudLink Virtual Audio Driver..."; \
  Flags: runhidden waituntilterminated; Tasks: driver; \
  Check: DriverPackagePresent

[UninstallRun]
Filename: "{sys}\pnputil.exe"; \
  Parameters: "/delete-driver AudLinkVAD.inf /uninstall /force"; \
  Flags: runhidden waituntilterminated; RunOnceId: "RemoveAudLinkDriver"

[UninstallDelete]
; Shortcuts/startup/app files are removed by Inno. User recordings/profiles
; under %LOCALAPPDATA%\AudLink and %APPDATA%\AudLink are intentionally kept.

[Code]
function DriverPackagePresent: Boolean;
begin
  Result := FileExists(ExpandConstant('{app}\driver\AudLinkVAD.inf'))
            and FileExists(ExpandConstant('{app}\driver\AudLinkVAD.sys'));
  if not Result then
    MsgBox('The signed AudLink virtual-audio driver package was not bundled '
           '(drivers\audlink-vad\bin missing). Skipping driver installation.',
           mbInformation, MB_OK);
end;

function InitializeSetup: Boolean;
begin
  Result := True;
  if not FileExists(ExpandConstant('{#RepoRoot}target\release\{#MyAppExeName}')) then
  begin
    MsgBox('audlink.exe not found at target\release\audlink.exe. '
           'Build first: cargo build --release -j 2', mbError, MB_OK);
    Result := False;
  end;
end;
