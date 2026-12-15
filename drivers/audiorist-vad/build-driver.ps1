<#
.SYNOPSIS  Build AudioristVAD.sys with MSBuild + WDK, Inf2Cat, and a dev test cert.
.DESCRIPTION  Auto-detects Visual Studio MSBuild and the Windows 10 SDK/WDK.
  If the WDK is missing it prints exactly what to install and exits 1.
  Signing here is for Test-Signing Mode only (bcdedit /set testsigning on);
  production/WIQL use requires Microsoft Partner Center attestation signing.
#>
[CmdletBinding()]
param(
  [ValidateSet('Debug','Release')] [string]$Configuration = 'Release',
  [string]$CertPassword = 'AudioristDev'
)
$ErrorActionPreference = 'Stop'
$Here = Split-Path -Parent $MyInvocation.MyCommand.Path
$Project = Join-Path $Here 'AudioristVAD.vcxproj'
$OutDir  = Join-Path $Here "x64\$Configuration"
$BinDir  = Join-Path $Here 'bin'

function Find-MSBuild {
  $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
  if (Test-Path $vswhere) {
    $p = & $vswhere -latest -products * -requires Microsoft.Component.MSBuild -find 'MSBuild\**\Bin\MSBuild.exe' 2>$null | Select-Object -First 1
    if ($p -and (Test-Path $p)) { return $p }
  }
  $c = Get-Command msbuild.exe -ErrorAction SilentlyContinue
  if ($c) { return $c.Source }
  return $null
}
function Find-SdkTool([string]$Name) {
  $roots = @("${env:ProgramFiles(x86)}\Windows Kits\10\bin", "$env:ProgramFiles\Windows Kits\10\bin")
  foreach ($r in $roots) {
    if (Test-Path $r) {
      $hit = Get-ChildItem $r -Recurse -Filter $Name -ErrorAction SilentlyContinue |
             Where-Object { $_.FullName -match '\\x64\\' } | Sort-Object FullName -Descending | Select-Object -First 1
      if ($hit) { return $hit.FullName }
    }
  }
  return $null
}

$msbuild = Find-MSBuild
$inf2cat = Find-SdkTool 'Inf2Cat.exe'
$signtool = Find-SdkTool 'signtool.exe'
$kitsRoot = "${env:ProgramFiles(x86)}\Windows Kits\10"

if (-not (Test-Path "$kitsRoot\Include")) {
  Write-Host ''
  Write-Host 'WARNING: Windows 10 SDK / WDK not found under:' -ForegroundColor Yellow
  Write-Host "  $kitsRoot"
  Write-Host 'Install it, then re-run this script:'
  Write-Host '  1. Visual Studio 2022 (Build Tools is enough) with the'
  Write-Host '     "Desktop development with C++" workload.'
  Write-Host '  2. Windows Driver Kit (WDK) for Windows 11 from Microsoft:'
  Write-Host '     https://learn.microsoft.com/en-us/windows-hardware/drivers/download-the-wdk'
  Write-Host '  The WDK installs into the path above and provides MSBuild driver targets,'
  Write-Host '  Inf2Cat.exe and signtool.exe.'
  exit 1
}
if (-not $msbuild) {
  Write-Host 'ERROR: MSBuild.exe not found. Install Visual Studio 2022 Build Tools (C++ workload).' -ForegroundColor Red
  exit 1
}
if (-not $inf2cat -or -not $signtool) {
  Write-Host 'ERROR: Inf2Cat.exe/signtool.exe not found in the Windows Kits. Reinstall/repair the WDK.' -ForegroundColor Red
  exit 1
}

Write-Host "MSBuild : $msbuild"
Write-Host "Inf2Cat : $inf2cat"
Write-Host "SignTool: $signtool"
Write-Host "Building $Configuration|x64 ..."
& $msbuild $Project /t:Rebuild "/p:Configuration=$Configuration" /p:Platform=x64 /m /v:m
if ($LASTEXITCODE -ne 0) { throw "MSBuild failed with exit code $LASTEXITCODE" }

$sys = Join-Path $OutDir 'AudioristVAD.sys'
if (-not (Test-Path $sys)) { throw "Expected $sys was not produced." }

New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
Copy-Item (Join-Path $Here 'AudioristVAD.inf') $BinDir -Force
Copy-Item $sys $BinDir -Force

# Dev test certificate (Test-Signing Mode only -- never ship this).
$cert = Get-ChildItem Cert:\CurrentUser\My -ErrorAction SilentlyContinue |
        Where-Object { $_.Subject -eq 'CN=Audiorist Dev Test' } | Select-Object -First 1
if (-not $cert) {
  $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject 'CN=Audiorist Dev Test' `
            -CertStoreLocation Cert:\CurrentUser\My -NotAfter (Get-Date).AddYears(3) -KeyUsage DigitalSignature
  Write-Host "Created dev test certificate (thumbprint $($cert.Thumbprint))."
} else { Write-Host "Reusing dev test certificate $($cert.Thumbprint)." }

$pfx = Join-Path $BinDir 'AudioristDevTest.pfx'
$pwdSec = ConvertTo-SecureString $CertPassword -AsPlainText -Force
Export-PfxCertificate -Cert $cert -FilePath $pfx -Password $pwdSec | Out-Null
Export-Certificate -Cert $cert -FilePath (Join-Path $BinDir 'AudioristDevTest.cer') | Out-Null

& $signtool sign /fd SHA256 /f $pfx /p $CertPassword (Join-Path $BinDir 'AudioristVAD.sys')
if ($LASTEXITCODE -ne 0) { throw "signtool failed ($LASTEXITCODE)" }

& $inf2cat /driver:$BinDir /os:10_X64
if ($LASTEXITCODE -ne 0) { throw "Inf2Cat failed ($LASTEXITCODE)" }
& $signtool sign /fd SHA256 /f $pfx /p $CertPassword (Join-Path $BinDir 'AudioristVAD.cat')
if ($LASTEXITCODE -ne 0) { throw "Catalog signing failed ($LASTEXITCODE)" }

Write-Host ''
Write-Host "Built signed test package in: $BinDir" -ForegroundColor Green
Write-Host 'Next (Test-Signing Mode only):'
Write-Host '  bcdedit /set testsigning on            (admin, then reboot)'
Write-Host '  .\install-driver.ps1                   (admin)'
Write-Host 'Production installs need a WHQL/attestation-signed package from Partner Center.'
