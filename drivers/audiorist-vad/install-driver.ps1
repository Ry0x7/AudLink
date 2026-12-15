<#
.SYNOPSIS  Install the Audiorist virtual audio driver (admin, Test-Signing or WHQL).
#>
[CmdletBinding()]
param([string]$InfPath)
$ErrorActionPreference = 'Stop'
$Here = Split-Path -Parent $MyInvocation.MyCommand.Path
if (-not $InfPath) {
  $InfPath = Join-Path $Here 'bin\AudioristVAD.inf'
  if (-not (Test-Path $InfPath)) { $InfPath = Join-Path $Here 'AudioristVAD.inf' }
}
if (-not (Test-Path $InfPath)) { throw "INF not found: $InfPath (run .\build-driver.ps1 first)" }

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
  throw 'Run this from an elevated (Administrator) PowerShell.'
}

$ts = (& bcdedit /enum '{current}' 2>$null | Select-String 'testsigning').Line
Write-Host "Test-signing state: $ts"
if ($ts -notmatch 'Yes') {
  Write-Host 'WARNING: Test-signing appears OFF. A dev-test-signed package will NOT load.' -ForegroundColor Yellow
  Write-Host '  Enable it with:  bcdedit /set testsigning on   (then reboot), or'
  Write-Host '  use a WHQL/Partner-Center attestation-signed package for production.'
  $go = Read-Host 'Continue anyway? [y/N]'
  if ($go -notin @('y','Y','yes')) { exit 1 }
}

Write-Host "Installing $InfPath ..."
& pnputil.exe /add-driver $InfPath /install
if ($LASTEXITCODE -ne 0) { throw "pnputil failed with exit code $LASTEXITCODE" }

$devcon = Get-Command devcon.exe -ErrorAction SilentlyContinue
if ($devcon) {
  & $devcon.Source install $InfPath 'ROOT\AUDIORIST_VAD' 2>$null | Out-Host
} else {
  Write-Host 'devcon.exe not found (optional); the ROOT device is created by pnputil above.'
  Write-Host 'If no Audiorist device appears, create it in Device Manager:'
  Write-Host '  Action > Add legacy hardware > ROOT\AUDIORIST_VAD'
}
Write-Host 'Installed. Look for the Audiorist endpoints under Sound settings (Playback/Recording).' -ForegroundColor Green
