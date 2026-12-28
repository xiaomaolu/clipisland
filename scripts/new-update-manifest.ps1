param(
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version,
    [Parameter(Mandatory)][string]$Repository,
    [string]$Directory = "dist"
)

$ErrorActionPreference = "Stop"
$base = "https://github.com/$Repository/releases"
$assets = foreach ($suffix in ".exe", "-portable.zip") {
    $name = "ClipIsland-$Version-win-x64$suffix"
    $file = Get-Item -LiteralPath (Join-Path $Directory $name)
    if ($file.Length -eq 0) { throw "$name is empty" }
    $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    [ordered]@{
        name = $name
        size = $file.Length
        browser_download_url = "$base/download/v$Version/$name"
        digest = "sha256:$hash"
    }
}

# Mirror the release API fields so the same parser handles both sources.
$manifest = [ordered]@{
    tag_name = "v$Version"
    html_url = "$base/tag/v$Version"
    assets = $assets
} | ConvertTo-Json -Depth 4
[IO.File]::WriteAllText((Join-Path (Resolve-Path $Directory).Path "latest.json"), $manifest, [Text.UTF8Encoding]::new($false))
