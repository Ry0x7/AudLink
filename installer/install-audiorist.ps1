<#
.SYNOPSIS  Install Audiorist for the current user (no admin needed).
.DESCRIPTION  Copies target\release\audiorist.exe to %LOCALAPPDATA%\Programs\Audiorist
  (or -InstallDir), creates Start Menu (+ optional Desktop) shortcuts, registers an
  "Apps & Features" uninstall entry, and optionally adds a logon startup entry.
  Supports -WhatIf dry-run.
#>
[CmdletBinding(SupportsShouldProcess)]
param(
  [string]$InstallDir,
  [string]$SourceExe,
  [switch]$DesktopShortcut,
  [switch]$Startup
)
$ErrorActionPreference = 'Stop'
$LocalAppData = if ($env:LOCALAPPDATA) { $env:LOCALAPPDATA } else { [Environment]::GetFolderPath('LocalApplicationData') }
$AppData = if ($env:APPDATA) { $env:APPDATA } else { [Environment]::GetFolderPath('ApplicationData') }
$DesktopDir = [Environment]::GetFolderPath('Desktop')
if (-not $DesktopDir -and $env:USERPROFILE) { $DesktopDir = Join-Path $env:USERPROFILE 'Desktop' }
if (-not $InstallDir) { $InstallDir = Join-Path $LocalAppData 'Programs\Audiorist' }
$Here = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = Split-Path -Parent $Here

if (-not $SourceExe) {
  $candidates = @(
    (Join-Path $RepoRoot 'target\release\audiorist.exe'),
    (Join-Path $Here 'audiorist.exe'),
    (Join-Path $Here 'dist\audiorist.exe')
  )
  $SourceExe = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
}
if (-not $SourceExe) {
  if ($PSCmdlet.ShouldProcess($InstallDir, 'Install Audiorist')) {
    throw "audiorist.exe not found. Build it first: cargo build --release -j 2  (looked in target\release\ next to this script's repo)."
  } else {
    Write-Host "[WhatIf] audiorist.exe not found yet -- would build with: cargo build --release -j 2"
    $SourceExe = Join-Path $RepoRoot 'target\release\audiorist.exe'
  }
}

$DestExe = Join-Path $InstallDir 'audiorist.exe'
$UninstallPs1 = Join-Path $InstallDir 'uninstall-audiorist.ps1'
$StartMenuDir = Join-Path $AppData 'Microsoft\Windows\Start Menu\Programs'
$StartLnk = Join-Path $StartMenuDir 'Audiorist.lnk'
$DesktopLnk = if ($DesktopDir) { Join-Path $DesktopDir 'Audiorist.lnk' } else { $null }
$UninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Audiorist'
$RunKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'

function New-Shortcut([string]$LinkPath, [string]$Target, [string]$Arguments, [string]$WorkingDir) {
  $shell = New-Object -ComObject WScript.Shell
  $lnk = $shell.CreateShortcut($LinkPath)
  $lnk.TargetPath = $Target
  if ($Arguments) { $lnk.Arguments = $Arguments }
  $lnk.WorkingDirectory = $WorkingDir
  $lnk.IconLocation = "$Target,0"
  $lnk.Description = 'Audiorist'
  $lnk.Save()
}

if ($PSCmdlet.ShouldProcess($InstallDir, 'Create install directory')) {
  New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
}
if ($PSCmdlet.ShouldProcess($DestExe, "Copy $SourceExe")) {
  Copy-Item -LiteralPath $SourceExe -Destination $DestExe -Force
  Copy-Item -LiteralPath (Join-Path $Here 'uninstall-audiorist.ps1') -Destination $UninstallPs1 -Force
  Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'install-audiorist.ps1') -Destination (Join-Path $InstallDir 'install-audiorist.ps1') -Force -ErrorAction SilentlyContinue
}
if ($PSCmdlet.ShouldProcess($StartLnk, 'Create Start Menu shortcut')) {
  New-Shortcut $StartLnk $DestExe '' $InstallDir
}
if ($DesktopShortcut -and $DesktopLnk -and $PSCmdlet.ShouldProcess($DesktopLnk, 'Create Desktop shortcut')) {
  New-Shortcut $DesktopLnk $DestExe '' $InstallDir
}
if ($PSCmdlet.ShouldProcess($UninstallKey, 'Register Apps & Features entry')) {
  New-Item -Path $UninstallKey -Force | Out-Null
  $psExe = (Get-Command powershell.exe -ErrorAction SilentlyContinue).Source
  if (-not $psExe) { $psExe = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" }
  New-ItemProperty -Path $UninstallKey -Name DisplayName -Value 'Audiorist' -PropertyType String -Force | Out-Null
  New-ItemProperty -Path $UninstallKey -Name DisplayVersion -Value '0.2.4' -PropertyType String -Force | Out-Null
  New-ItemProperty -Path $UninstallKey -Name Publisher -Value 'Chryypt' -PropertyType String -Force | Out-Null
  New-ItemProperty -Path $UninstallKey -Name InstallLocation -Value $InstallDir -PropertyType String -Force | Out-Null
  New-ItemProperty -Path $UninstallKey -Name DisplayIcon -Value "$DestExe,0" -PropertyType String -Force | Out-Null
  New-ItemProperty -Path $UninstallKey -Name NoModify -Value 1 -PropertyType DWord -Force | Out-Null
  New-ItemProperty -Path $UninstallKey -Name NoRepair -Value 1 -PropertyType DWord -Force | Out-Null
  New-ItemProperty -Path $UninstallKey -Name UninstallString -Value "`"$psExe`" -NoProfile -ExecutionPolicy Bypass -File `"$UninstallPs1`"" -PropertyType String -Force | Out-Null
}
if ($Startup -and $PSCmdlet.ShouldProcess('HKCU Run\Audiorist', 'Register startup entry')) {
  New-Item -Path $RunKey -Force | Out-Null
  New-ItemProperty -Path $RunKey -Name 'Audiorist' -Value "`"$DestExe`" --minimized" -PropertyType String -Force | Out-Null
}
Write-Host "Audiorist installed to $InstallDir"
Write-Host "Uninstall: Apps & Features > Audiorist, or powershell -File `"$UninstallPs1`""
