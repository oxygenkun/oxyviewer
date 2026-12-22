$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true
Set-StrictMode -Version Latest

$repositoryRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$version = (Get-Content -Raw (Join-Path $repositoryRoot "package.json") | ConvertFrom-Json).version
$portableName = "OxyViewer_${version}_Windows_x64_portable"
$portableRoot = Join-Path $env:RUNNER_TEMP $portableName
$verificationRoot = Join-Path $env:RUNNER_TEMP "$portableName-verify"
$bundleDirectory = Join-Path $repositoryRoot "target/release/bundle/portable"
$archivePath = Join-Path $bundleDirectory "$portableName.zip"

foreach ($path in @($portableRoot, $verificationRoot, $archivePath)) {
  if (Test-Path -LiteralPath $path) {
    Remove-Item -LiteralPath $path -Recurse -Force
  }
}

New-Item -ItemType Directory -Path @($portableRoot, $bundleDirectory) -Force | Out-Null

$files = @{
  "target/release/oxyviewer.exe" = "OxyViewer.exe"
  "apps/desktop/src-tauri/binaries/oxy-ffmpeg-x86_64-pc-windows-msvc.exe" = "oxy-ffmpeg.exe"
  "apps/desktop/src-tauri/binaries/oxy-ffprobe-x86_64-pc-windows-msvc.exe" = "oxy-ffprobe.exe"
}

foreach ($entry in $files.GetEnumerator()) {
  $source = Join-Path $repositoryRoot $entry.Key
  if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
    throw "Required portable file is missing: $source"
  }
  Copy-Item -LiteralPath $source -Destination (Join-Path $portableRoot $entry.Value)
}

# Share the license inventory with the installer, including the native photo libraries.
$tauriRoot = Join-Path $repositoryRoot "apps/desktop/src-tauri"
$config = Get-Content -Raw (Join-Path $tauriRoot "tauri.bundle.json") | ConvertFrom-Json -AsHashtable
foreach ($entry in $config.bundle.resources.GetEnumerator()) {
  if ($entry.Value -notlike "licenses/*") { continue }
  $destination = Join-Path $portableRoot $entry.Value
  New-Item -ItemType Directory -Path (Split-Path -Parent $destination) -Force | Out-Null
  Copy-Item -LiteralPath (Join-Path $tauriRoot $entry.Key) -Destination $destination
}

Copy-Item -LiteralPath (Join-Path $repositoryRoot "target/video-runtime/runtime/video") -Destination (Join-Path $portableRoot "video") -Recurse
Copy-Item -LiteralPath (Join-Path $repositoryRoot "target/video-runtime/runtime/licenses/video") -Destination (Join-Path $portableRoot "licenses/video") -Recurse

& node (Join-Path $repositoryRoot "3rdpart/ffmpeg/prepare.mjs") --verify-bundle $portableRoot
Compress-Archive -LiteralPath $portableRoot -DestinationPath $archivePath -CompressionLevel Optimal

Expand-Archive -LiteralPath $archivePath -DestinationPath $verificationRoot
$expandedPortableRoot = Join-Path $verificationRoot $portableName
& node (Join-Path $repositoryRoot "3rdpart/ffmpeg/prepare.mjs") --verify-bundle $expandedPortableRoot

& node (Join-Path $repositoryRoot "3rdpart/video/verify.mjs") $expandedPortableRoot
if ($env:GITHUB_OUTPUT) {
  "root=$expandedPortableRoot" >> $env:GITHUB_OUTPUT
}
Write-Output "Created and verified $archivePath"
