<#
.SYNOPSIS
  Packages ClipIsland Windows x64 into a clean, zero-dependency portable ZIP archive.
#>
param(
    [string]$Version = "0.1.0",
    [string]$TargetDir = "target\release",
    [string]$OutDir = "dist"
)

$ErrorActionPreference = "Stop"

$exe = Join-Path $TargetDir "clipisland.exe"
if (-not (Test-Path $exe)) {
    throw "Missing $exe. Run: cargo build --release -p clipisland-app"
}

# PRD 11.1 Native Constraint Audit
$forbidden = Get-ChildItem $TargetDir -Recurse -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -match "electron|webview2|libcef" }
if ($forbidden) {
    throw "Forbidden runtime artifact detected: $($forbidden.Name -join ', ')"
}

$stage = Join-Path $OutDir "ClipIsland-$Version-win-x64-portable"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Path $stage -Force | Out-Null

Copy-Item $exe (Join-Path $stage "clipisland.exe")
Copy-Item "README.md" (Join-Path $stage "README.md")

@"
@echo off
start "" "%~dp0clipisland.exe" --portable
"@ | Set-Content -Encoding ASCII (Join-Path $stage "Launch-Portable.bat")

$zipPath = Join-Path $OutDir "ClipIsland-$Version-win-x64-portable.zip"
if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
Compress-Archive -Path "$stage\*" -DestinationPath $zipPath

$sizeMB = [math]::Round((Get-Item $zipPath).Length / 1MB, 2)
Write-Host "Packaged $zipPath ($sizeMB MB)"
