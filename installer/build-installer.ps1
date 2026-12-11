<#
.SYNOPSIS  Build the release exe, a portable zip, and (if Inno Setup exists) the setup .exe.
#>
[CmdletBinding()]
param([switch]$SkipCargo)
$ErrorActionPreference = 'Stop'
$Here = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = Split-Path -Parent $Here
$Dist = Join-Path $Here 'dist'
$Version = (Select-String -Path (Join-Path $RepoRoot 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' |
  Select-Object -First 1).Matches[0].Groups[1].Value
$Stage = Join-Path $Dist "AudLink-$Version-win64-portable"

if (-not $SkipCargo) {
  Push-Location $RepoRoot
  try {
    Write-Host 'cargo build --release -j 2 ...'
    & cargo build --release -j 2
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
  } finally { Pop-Location }
}

$exe = Join-Path $RepoRoot 'target\release\audlink.exe'
if (-not (Test-Path $exe)) { throw "Built exe not found: $exe" }

New-Item -ItemType Directory -Force -Path $Stage | Out-Null
Copy-Item $exe (Join-Path $Stage 'audlink.exe') -Force
Copy-Item (Join-Path $Here 'install-audlink.ps1') $Stage -Force
Copy-Item (Join-Path $Here 'uninstall-audlink.ps1') $Stage -Force
Copy-Item (Join-Path $Here 'README.md') (Join-Path $Stage 'README.md') -Force
# Optional driver package: bundle only if a signed package already exists in bin\.
$drvBin = Join-Path $RepoRoot 'drivers\audlink-vad\bin'
if (Test-Path (Join-Path $drvBin 'AudLinkVAD.inf')) {
  Copy-Item $drvBin (Join-Path $Stage 'driver') -Recurse -Force
  Write-Host 'Bundled signed driver package from drivers\audlink-vad\bin\'
}

$zip = Join-Path $Dist "AudLink-$Version-win64-portable.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path "$Stage\*" -DestinationPath $zip -Force
Write-Host "Portable zip: $zip" -ForegroundColor Green

# Inno Setup (optional): compile AudLinkSetup.iss if ISCC.exe is present.
$iscc = $null
foreach ($c in @(
  "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
  "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
  "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
  "${env:ProgramFiles(x86)}\Inno Setup 5\ISCC.exe",
  "$env:ProgramFiles\Inno Setup 5\ISCC.exe"
)) { if (Test-Path $c) { $iscc = $c; break } }
if (-not $iscc) {
  $cmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
  if ($cmd) { $iscc = $cmd.Source }
}
if ($iscc) {
  $iss = Join-Path $Here 'AudLinkSetup.iss'
  Write-Host "Compiling Inno Setup script with $iscc ..."
  & $iscc "/DMyAppVersion=$Version" $iss
  if ($LASTEXITCODE -ne 0) { throw "Inno Setup compile failed ($LASTEXITCODE)" }
  Write-Host "Setup exe: $(Join-Path $Dist "AudLink-Setup-$Version-x64.exe")" -ForegroundColor Green
} else {
  Write-Host "Inno Setup (ISCC.exe) not found -- skipping AudLink-Setup-$Version-x64.exe."
  Write-Host 'Install Inno Setup 6 from https://jrsoftware.org/isdl.php then re-run this script,'
  Write-Host 'or just use the portable zip / install-audlink.ps1 (no admin needed).'
}
