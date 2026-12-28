# ClipIsland One-Click Updater (Windows x64, no Rust toolchain required)
# Downloads the latest GitHub Release from xiaomaolu/clipisland, stops any running
# clipisland.exe, preserves portable-run\data\, updates the binary, and relaunches.

param([switch]$CheckOnly)

$ErrorActionPreference = "Stop"
$Repo = "xiaomaolu/clipisland"
$Root = Split-Path -Parent $PSScriptRoot
$RunDir = Join-Path $Root "portable-run"
$TmpZip = Join-Path $env:TEMP "clipisland-latest.zip"
$TmpExtract = Join-Path $env:TEMP "clipisland-extract"

Write-Host "[ClipIsland] Checking latest release from github.com/$Repo ..." -ForegroundColor Cyan
$Headers = @{ "User-Agent" = "ClipIsland-Updater" }
$Base = "https://github.com/$Repo/releases"

function Get-PortableAsset($Release, [switch]$Manifest) {
    if ($Release.tag_name -cnotmatch '^v(\d+\.\d+\.\d+)$') { throw "Invalid release tag" }
    $name = "ClipIsland-$($Matches[1])-win-x64-portable.zip"
    $url = "$Base/download/$($Release.tag_name)/$name"
    $asset = $Release.assets | Where-Object { $_.name -ceq $name -and $_.browser_download_url -ceq $url } | Select-Object -First 1
    if (!$asset -or $asset.size -le 0) { throw "No matching portable asset" }
    if (($Manifest -or $asset.digest) -and $asset.digest -notmatch '^sha256:[a-f0-9]{64}$') {
        throw "Invalid SHA-256 digest"
    }
    return $asset
}

function Get-LatestPortable {
    try {
        $release = Invoke-RestMethod -Uri "$Base/latest/download/latest.json" -Headers $Headers -TimeoutSec 10
        return Get-PortableAsset $release -Manifest
    } catch {
        Write-Verbose "Manifest unavailable, checking release redirect."
    }

    try {
        # Read the redirect directly without downloading or scraping GitHub HTML.
        $request = [Net.HttpWebRequest]::Create("$Base/latest")
        $request.Method = "HEAD"
        $request.UserAgent = $Headers["User-Agent"]
        $request.AllowAutoRedirect = $false
        $request.Timeout = 10000
        $response = $request.GetResponse()
        try {
            $location = $response.Headers["Location"]
            if ([int]$response.StatusCode -notin 301,302,303,307,308 -or
                $location -cnotmatch '^(?:https://github\.com)?/xiaomaolu/clipisland/releases/tag/v(\d+\.\d+\.\d+)$') {
                throw "Invalid release redirect"
            }
            $version = $Matches[1]
        } finally { $response.Close() }
        $name = "ClipIsland-$version-win-x64-portable.zip"
        $url = "$Base/download/v$version/$name"
        $head = Invoke-WebRequest -UseBasicParsing -Method Head -Uri $url -Headers $Headers -TimeoutSec 10
        return [PSCustomObject]@{
            name = $name
            browser_download_url = $url
            size = [long]($head.Headers["Content-Length"] | Select-Object -First 1)
        }
    } catch {
        Write-Verbose "Redirect or ZIP unavailable, falling back to the GitHub API."
    }

    $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers $Headers -TimeoutSec 10
    return Get-PortableAsset $release
}

$Asset = Get-LatestPortable
Write-Host "[ClipIsland] Found $($Asset.name)" -ForegroundColor Cyan
if ($CheckOnly) { return }
Invoke-WebRequest -UseBasicParsing -Uri $Asset.browser_download_url -OutFile $TmpZip -Headers $Headers
if ($Asset.size -gt 0 -and (Get-Item -LiteralPath $TmpZip).Length -ne $Asset.size) {
    throw "Incomplete download"
}
if ($Asset.digest -and "sha256:$((Get-FileHash -LiteralPath $TmpZip -Algorithm SHA256).Hash)" -ne $Asset.digest) {
    throw "SHA-256 mismatch"
}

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
Write-Host "[ClipIsland] Launching $($Asset.name) ($TargetExe --portable) ..." -ForegroundColor Green
Start-Process -FilePath $TargetExe -ArgumentList "--portable" -WorkingDirectory $RunDir
Write-Host "[ClipIsland] Done! Your portable history in portable-run\data\ was preserved." -ForegroundColor Green
