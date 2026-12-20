#Requires -Version 5.1
<#
.SYNOPSIS
  Si l'arbre git est propre: version, installeur, zip portable, tag et GitHub Release.
#>
param(
  [ValidateSet('Patch', 'Minor', 'Major')][string]$BumpKind = 'Patch',
  [switch]$DryRun
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$Root = $PSScriptRoot
Set-Location $Root

foreach ($c in @('git', 'gh', 'cargo')) {
  if (-not (Get-Command $c -EA SilentlyContinue)) { throw "Commande introuvable: $c" }
}

$dirty = (git status --porcelain | Out-String).Trim()
if ($dirty) { throw "Arbre Git non propre.`n$dirty" }

function Get-PackageVersion {
  $toml = Get-Content (Join-Path $Root 'Cargo.toml') -Raw
  if ($toml -notmatch '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"') {
    throw 'Version introuvable dans Cargo.toml'
  }
  return $Matches[1]
}

function Set-PackageVersion([string]$Version) {
  $cargoToml = Join-Path $Root 'Cargo.toml'
  $raw = Get-Content $cargoToml -Raw -Encoding UTF8
  $updated = [regex]::Replace($raw, '(?m)^version\s*=\s*"\d+\.\d+\.\d+"', "version = `"$Version`"", 1)
  $utf8 = New-Object System.Text.UTF8Encoding $false
  [IO.File]::WriteAllText($cargoToml, $updated, $utf8)
}

function Find-ISCC {
  $candidates = @(
    (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
    (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe')
  )
  foreach ($p in $candidates) {
    if ($p -and (Test-Path $p)) { return $p }
  }
  $cmd = Get-Command iscc -EA SilentlyContinue
  if ($cmd) { return $cmd.Source }
  throw 'Inno Setup 6 introuvable (ISCC.exe). Installez-le pour produire l''installeur.'
}

$current = Get-PackageVersion
$tagCurrent = "v$current"
$hasCurrentTag = [bool](git tag -l $tagCurrent)
if ($hasCurrentTag) {
  if ($current -notmatch '^(\d+)\.(\d+)\.(\d+)$') { throw "Version non semver: $current" }
  $maj = [int]$Matches[1]; $min = [int]$Matches[2]; $pat = [int]$Matches[3]
  switch ($BumpKind) {
    'Major' { $new = "$($maj + 1).0.0" }
    'Minor' { $new = "$maj.$($min + 1).0" }
    default { $new = "$maj.$min.$($pat + 1)" }
  }
} else {
  $new = $current
}

Write-Host "==> $current -> $new"
if ($DryRun) { return }

if ($new -ne $current) {
  Set-PackageVersion $new
}

& (Join-Path $Root 'build.ps1')

$dist = Join-Path $Root 'dist'
if (Test-Path $dist) { Remove-Item -Recurse -Force $dist }
New-Item -ItemType Directory -Path $dist | Out-Null

$exe = Join-Path $Root 'target\release\mixerdaemon.exe'
$portableDir = Join-Path $dist "MixerDaemon-$new-portable"
New-Item -ItemType Directory -Path $portableDir | Out-Null
Copy-Item $exe (Join-Path $portableDir 'mixerdaemon.exe')
Copy-Item (Join-Path $Root 'README.md') (Join-Path $portableDir 'README.md')
foreach ($icon in @('icon.ico', 'app.ico')) {
  $srcIcon = Join-Path $Root $icon
  if (Test-Path $srcIcon) {
    Copy-Item $srcIcon (Join-Path $portableDir $icon)
  }
}

$zip = Join-Path $dist "MixerDaemon-$new-portable.zip"
Compress-Archive -Path (Join-Path $portableDir '*') -DestinationPath $zip -Force

$iscc = Find-ISCC
$iss = Join-Path $Root 'installer\mixerdaemon.iss'
Write-Host "==> ISCC $iss"
& $iscc "/DMyAppVersion=$new" $iss
if ($LASTEXITCODE -ne 0) { throw "Installeur echoue (code $LASTEXITCODE)" }

$setup = Join-Path $dist "MixerDaemon-$new-setup.exe"
if (-not (Test-Path $setup)) { throw "Installeur introuvable: $setup" }
if (-not (Test-Path $zip)) { throw "Zip portable introuvable: $zip" }

if ($new -ne $current) {
  git add Cargo.toml Cargo.lock
  git commit -m $new
}

$tag = "v$new"
git tag $tag
if ($LASTEXITCODE -ne 0) { throw "Tag git echoue (code $LASTEXITCODE)" }
git push origin HEAD
if ($LASTEXITCODE -ne 0) { throw "Push git echoue (code $LASTEXITCODE)" }
git push origin $tag
if ($LASTEXITCODE -ne 0) { throw "Push du tag echoue (code $LASTEXITCODE)" }
gh release create $tag --repo Morglaf/MixerDaemon --title $new --generate-notes $setup $zip
if ($LASTEXITCODE -ne 0) { throw "GitHub Release echouee (code $LASTEXITCODE)" }
Write-Host "==> Release $tag" -ForegroundColor Green
