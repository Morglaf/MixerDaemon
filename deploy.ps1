#Requires -Version 5.1
<#
.SYNOPSIS
  Build puis installe MixerDaemon sur cet ordinateur.
#>
param([switch]$SkipBuild)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$Root = $PSScriptRoot
Set-Location $Root

if (-not $SkipBuild) {
  & (Join-Path $Root 'build.ps1')
}

$exeSrc = Join-Path $Root 'target\release\mixerdaemon.exe'
if (-not (Test-Path $exeSrc)) { throw "Binaire introuvable: $exeSrc" }

$installDir = Join-Path $env:LOCALAPPDATA 'Programs\MixerDaemon'
$exeDst = Join-Path $installDir 'mixerdaemon.exe'
New-Item -ItemType Directory -Force -Path $installDir | Out-Null

Get-Process mixerdaemon, voicemeeter-controller -ErrorAction SilentlyContinue |
  Stop-Process -Force

Copy-Item -Force $exeSrc $exeDst
foreach ($icon in @('icon.ico', 'app.ico')) {
  $srcIcon = Join-Path $Root $icon
  if (Test-Path $srcIcon) {
    Copy-Item -Force $srcIcon (Join-Path $installDir $icon)
  }
}

$shell = New-Object -ComObject WScript.Shell
$startMenu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
$startup = Join-Path $startMenu 'Startup'

function New-Shortcut([string]$Path, [string]$Target) {
  $lnk = $shell.CreateShortcut($Path)
  $lnk.TargetPath = $Target
  $lnk.WorkingDirectory = Split-Path $Target
  $lnk.WindowStyle = 7
  $lnk.Description = 'MixerDaemon'
  $lnk.Save()
}

New-Shortcut (Join-Path $startMenu 'MixerDaemon.lnk') $exeDst
New-Shortcut (Join-Path $startup 'MixerDaemon.lnk') $exeDst

Start-Process -FilePath $exeDst -WorkingDirectory $installDir
Write-Host "==> Installe: $exeDst" -ForegroundColor Green
