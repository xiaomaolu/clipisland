# ClipIsland One-Click Updater (Windows x64, no Rust toolchain required)
# Downloads the latest GitHub Release from xiaomaolu/clipisland, stops any running
# clipisland.exe, preserves portable-run\data\, updates the binary, and relaunches.

$ErrorActionPreference = "Stop"
$Repo = "xiaomaolu/clipisland"
$Root = Split-Path -Parent $PSScriptRoot
$RunDir = Join-Path $Root "portable-run"
$TmpZip = Join-Path $env:TEMP "clipisland-latest.zip"
$TmpExtract = Join-Path $env:TEMP "clipisland-extract"

Write-Host "[ClipIsland] Checking latest release from github.com/$Repo ..." -ForegroundColor Cyan
$Headers = @{ "User-Agent" = "ClipIsland-Updater" }
$Release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers $Headers
$Asset = $Release.assets | Where-Object { $_.name -like "ClipIsland-*-win-x64-portable.zip" } | Select-Object -First 1

if (-not $Asset) {
    throw "No Windows x64 portable zip asset found in release $($Release.tag_name)."
}

Write-Host "[ClipIsland] Downloading $($Release.tag_name) ($($Asset.name)) ..." -ForegroundColor Cyan
Invoke-WebRequest -Uri $Asset.browser_download_url -OutFile $TmpZip -Headers $Headers

Write-Host "[ClipIsland] Stopping any running clipisland.exe ..." -ForegroundColor Yellow
Get-Process -Name "clipisland" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 350

if (Test-Path $TmpExtract) { Remove-Item -Recurse -Force $TmpExtract }
Expand-Archive -Path $TmpZip -DestinationPath $TmpExtract -Force

$NewExe = Get-ChildItem -Path $TmpExtract -Filter "clipisland.exe" -Recurse | Select-Object -First 1
if (-not $NewExe) {
    throw "clipisland.exe not found inside downloaded archive."
}

New-Item -ItemType Directory -Force -Path $RunDir | Out-Null
Copy-Item -Path $NewExe.FullName -Destination (Join-Path $RunDir "clipisland.exe") -Force

Remove-Item -Force $TmpZip -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force $TmpExtract -ErrorAction SilentlyContinue

$TargetExe = Join-Path $RunDir "clipisland.exe"
Write-Host "[ClipIsland] Launching $($Release.tag_name) ($TargetExe --portable) ..." -ForegroundColor Green
Start-Process -FilePath $TargetExe -ArgumentList "--portable" -WorkingDirectory $RunDir
Write-Host "[ClipIsland] Done! Your portable history in portable-run\data\ was preserved." -ForegroundColor Green
