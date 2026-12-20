#Requires -Version 5.1
<#
.SYNOPSIS
  Build local du projet (release).
#>
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$Root = $PSScriptRoot
Set-Location $Root

if (-not (Get-Command cargo -EA SilentlyContinue)) {
  throw 'Commande introuvable: cargo'
}

Write-Host '==> cargo build --release'
cargo build --release
if ($LASTEXITCODE -ne 0) { throw "Build echoue (code $LASTEXITCODE)" }

$exe = Join-Path $Root 'target\release\mixerdaemon.exe'
if (-not (Test-Path $exe)) { throw "Binaire introuvable: $exe" }
Write-Host "==> Build OK: $exe" -ForegroundColor Green
