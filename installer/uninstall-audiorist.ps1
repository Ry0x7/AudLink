<#
.SYNOPSIS  Uninstall Audiorist (per-user install).
.DESCRIPTION  Removes the app files, shortcuts, startup entry and the Apps &
  Features registration. Recordings/profiles under %LOCALAPPDATA%\Audiorist and
  %APPDATA%\Audiorist are KEPT unless -RemoveUserData is passed.
#>
[CmdletBinding(SupportsShouldProcess)]
param(
  [string]$InstallDir,
  [switch]$RemoveUserData
)
$ErrorActionPreference = 'Stop'
$LocalAppData = if ($env:LOCALAPPDATA) { $env:LOCALAPPDATA } else { [Environment]::GetFolderPath('LocalApplicationData') }
$AppData = if ($env:APPDATA) { $env:APPDATA } else { [Environment]::GetFolderPath('ApplicationData') }
$DesktopDir = [Environment]::GetFolderPath('Desktop')
if (-not $DesktopDir -and $env:USERPROFILE) { $DesktopDir = Join-Path $env:USERPROFILE 'Desktop' }
if (-not $InstallDir) { $InstallDir = Join-Path $LocalAppData 'Programs\Audiorist' }
$StartMenuDir = Join-Path $AppData 'Microsoft\Windows\Start Menu\Programs'

$targets = @(
  $InstallDir,
  (Join-Path $StartMenuDir 'Audiorist.lnk')
)
if ($DesktopDir) { $targets += Join-Path $DesktopDir 'Audiorist.lnk' }
foreach ($t in $targets) {
  if ((Test-Path $t -ErrorAction SilentlyContinue) -and $PSCmdlet.ShouldProcess($t, 'Remove')) {
    Remove-Item -LiteralPath $t -Recurse -Force
  }
}
if ($PSCmdlet.ShouldProcess('HKCU Run\Audiorist', 'Remove startup entry')) {
  Remove-ItemProperty -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'Audiorist' -ErrorAction SilentlyContinue
}
if ($PSCmdlet.ShouldProcess('HKCU Uninstall\Audiorist', 'Remove Apps & Features entry')) {
  Remove-Item -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Audiorist' -Recurse -Force -ErrorAction SilentlyContinue
}
if ($RemoveUserData) {
  foreach ($d in @((Join-Path $LocalAppData 'Audiorist'), (Join-Path $AppData 'Audiorist'))) {
    if ((Test-Path $d -ErrorAction SilentlyContinue) -and $PSCmdlet.ShouldProcess($d, 'Remove user data')) {
      Remove-Item -LiteralPath $d -Recurse -Force
    }
  }
} else {
  Write-Host 'Kept user data (recordings/profiles). Re-run with -RemoveUserData to delete it too.'
}
Write-Host 'Audiorist uninstalled.'
