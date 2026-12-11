# Copyright (c) 2026 Artithera and Agenthera contributors.
# Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

[CmdletBinding()]
param(
    [ValidateSet('cpu', 'cuda')]
    [string]$Backend = 'cpu',
    [string]$Release = 'latest',
    [switch]$Force,
    [switch]$ResolveOnly
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
if ($env:OS -ne 'Windows_NT' -or -not [Environment]::Is64BitOperatingSystem) {
    throw 'This installer supports Windows x64. Extract a matching runtime manually on other platforms.'
}
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$root = $PSScriptRoot
$runtime = Join-Path $root 'runtime'
$models = Join-Path $root 'models'
$server = Join-Path $runtime 'llama-server.exe'
New-Item -ItemType Directory -Force -Path $models | Out-Null
if ((Test-Path $server) -and -not $Force -and -not $ResolveOnly) {
    Write-Host "Runtime already installed: $server"
    Write-Host 'Use -Force to replace it or switch backend.'
    return
}
$api = 'https://api.github.com/repos/ggml-org/llama.cpp/releases'
$headers = @{ 'User-Agent' = 'Agenthera-runtime-setup'; 'Accept' = 'application/vnd.github+json' }

function Get-RuntimeAssets($info) {
    $suffix = if ($Backend -eq 'cuda') { 'win-cuda-12.4-x64.zip' } else { 'win-cpu-x64.zip' }
    $pattern = '^llama-.+-bin-' + [regex]::Escape($suffix) + '$'
    $serverAssets = @($info.assets | Where-Object { $_.name -match $pattern })
    if ($serverAssets.Count -ne 1) { return }
    if ($Backend -eq 'cuda') {
        $cudaAssets = @($info.assets | Where-Object { $_.name -match '^cudart-llama(?:-.+)?-bin-win-cuda-12\.4-x64\.zip$' })
        if ($cudaAssets.Count -ne 1) { return }
        return @($serverAssets[0], $cudaAssets[0])
    }
    return @($serverAssets[0])
}

$releaseInfo = $null
$assets = @()
if ($Release -eq 'latest') {
    # GitHub's latest designation can point to a source-only release, not a binary build.
    for ($page = 1; $page -le 5 -and $null -eq $releaseInfo; $page++) {
        # Assign the JSON array directly: Windows PowerShell 5.1 can emit it as a single pipeline object.
        $releases = Invoke-RestMethod -Uri "$($api)?per_page=10&page=$page" -Headers $headers
        if ($null -eq $releases -or $releases.Count -eq 0) { break }
        foreach ($candidate in $releases) {
            # Official llama.cpp rolling binary builds are published as prereleases.
            if ($candidate.draft) { continue }
            $selected = @(Get-RuntimeAssets $candidate)
            if ($selected.Count -gt 0) {
                $releaseInfo = $candidate
                $assets = $selected
                break
            }
        }
    }
    if ($null -eq $releaseInfo) {
        # Known upstream build with both CPU and CUDA 12.4 Windows x64 assets.
        Write-Warning 'No compatible build found in recent releases; trying verified build b13171.'
        $candidate = Invoke-RestMethod -Uri "$api/tags/b13171" -Headers $headers
        $selected = @(Get-RuntimeAssets $candidate)
        if (-not $candidate.draft -and $selected.Count -gt 0) {
            $releaseInfo = $candidate
            $assets = $selected
        }
    }
} else {
    $candidate = Invoke-RestMethod -Uri "$api/tags/$([Uri]::EscapeDataString($Release))" -Headers $headers
    $assets = @(Get-RuntimeAssets $candidate)
    if ($assets.Count -gt 0) { $releaseInfo = $candidate }
}
if ($null -eq $releaseInfo) {
    throw "No compatible $Backend Windows x64 binary release found for '$Release'. Specify a build tag with -Release."
}
$asset = @($assets[0])
Write-Host "Selected llama.cpp $($releaseInfo.tag_name) ($Backend)"
foreach ($item in $assets) {
    if ($item.digest -notmatch '^sha256:[a-fA-F0-9]{64}$') {
        throw "No SHA256 digest supplied by GitHub for $($item.name)."
    }
    Write-Host "  $($item.name)"
}
if ($ResolveOnly) { return }
$id = [Guid]::NewGuid().ToString('N')
$stage = Join-Path $root ".runtime-install-$id"
$backup = Join-Path $root ".runtime-backup-$id"
$install = Join-Path $stage 'install'
New-Item -ItemType Directory -Force -Path $install | Out-Null
try {
    foreach ($item in $assets) {
        if ($item.digest -notmatch '^sha256:([a-fA-F0-9]{64})$') {
            throw "No SHA256 digest supplied by GitHub for $($item.name)."
        }
        $expected = $Matches[1]
        if ($item.browser_download_url -notlike 'https://github.com/ggml-org/llama.cpp/releases/download/*') {
            throw 'Unexpected download origin.'
        }
        $zip = Join-Path $stage $item.name
        Write-Host "Downloading $($item.name)"
        Invoke-WebRequest -UseBasicParsing -Uri $item.browser_download_url -OutFile $zip
        if ((Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash -ne $expected) {
            throw "Checksum mismatch for $($item.name)"
        }
        $extract = Join-Path $stage ($item.name + '.files')
        Expand-Archive -LiteralPath $zip -DestinationPath $extract
        if ($item.name -eq $asset[0].name) {
            $found = @(Get-ChildItem -LiteralPath $extract -Recurse -File -Filter 'llama-server.exe')
            if ($found.Count -ne 1) { throw 'Expected exactly one llama-server.exe in runtime archive.' }
            Get-ChildItem -LiteralPath $found[0].Directory.FullName -Force | Copy-Item -Destination $install -Recurse -Force
        } else {
            Get-ChildItem -LiteralPath $extract -Recurse -File -Filter '*.dll' | Copy-Item -Destination $install -Force
        }
    }
    if (-not (Test-Path (Join-Path $install 'llama-server.exe'))) { throw 'Staged server executable missing.' }
    if (Test-Path (Join-Path $runtime 'README.md')) {
        Copy-Item -LiteralPath (Join-Path $runtime 'README.md') -Destination $install -Force
    }
    if (Test-Path $runtime) {
        if (-not $Force -and @(Get-ChildItem -LiteralPath $runtime -Force | Where-Object { $_.Name -ne 'README.md' }).Count -gt 0) {
            throw 'Runtime directory contains existing files. Use -Force to replace it.'
        }
        Move-Item -LiteralPath $runtime -Destination $backup
    }
    try {
        Move-Item -LiteralPath $install -Destination $runtime
    } catch {
        if ((Test-Path $backup) -and -not (Test-Path $runtime)) {
            Move-Item -LiteralPath $backup -Destination $runtime
        }
        throw
    }
    Write-Host "Installed $($releaseInfo.tag_name) ($Backend) to $runtime"
    if (Test-Path $backup) { Write-Host "Previous runtime retained at $backup" }
    Write-Host "Place GGUF models in $models"
} finally {
    if (Test-Path $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
}
