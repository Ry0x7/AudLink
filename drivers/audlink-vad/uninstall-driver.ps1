<#
.SYNOPSIS  Remove the AudLink virtual audio driver (admin).
#>
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
  throw 'Run this from an elevated (Administrator) PowerShell.'
}

$devcon = Get-Command devcon.exe -ErrorAction SilentlyContinue
if ($devcon) { & $devcon.Source remove 'ROOT\AUDLINK_VAD' 2>$null | Out-Host }

# Find published OEM INFs for AudLinkVAD and delete those driver packages.
$lines = & pnputil.exe /enum-drivers 2>$null
$published = @()
$current = $null
foreach ($line in $lines) {
  if ($line -match 'Published Name:\s+(oem\d+\.inf)') { $current = $Matches[1] }
  if ($line -match 'Original Name:\s+AudLinkVAD\.inf' -and $current) { $published += $current; $current = $null }
}
if ($published.Count -eq 0) {
  Write-Host 'No published AudLinkVAD.inf package found in the driver store.'
} else {
  foreach ($oem in $published) {
    Write-Host "Removing driver package $oem ..."
    & pnputil.exe /delete-driver $oem /uninstall /force
    if ($LASTEXITCODE -ne 0) { Write-Warning "pnputil /delete-driver $oem exited $LASTEXITCODE" }
  }
}
Write-Host 'Done. (Test-signing mode itself is untouched; disable with: bcdedit /set testsigning off)' -ForegroundColor Green
