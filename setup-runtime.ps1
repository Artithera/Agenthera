# Copyright (c) 2026 Artithera and Agenthera contributors.
# Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

[CmdletBinding()]
param(
    [ValidateSet('auto', 'cpu', 'cuda', 'cuda13', 'vulkan', 'rocm', 'sycl')]
    [string]$Backend = 'auto',
    [string]$Release = 'latest',
    [switch]$Force,
    [switch]$SideBySide,
    [switch]$ResolveOnly
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
if ($env:OS -ne 'Windows_NT' -or -not [Environment]::Is64BitOperatingSystem) {
    throw 'This installer supports Windows x64. Extract a matching runtime manually on other platforms.'
}
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$root = $PSScriptRoot
$runtimeRoot = Join-Path $root 'runtime'
if ($Backend -eq 'auto') {
    # Vulkan is the broad compatibility path for AMD RDNA2 and Intel.
    # Keep CUDA 12.4 for NVIDIA cards including Pascal; no ROCm gfx overrides.
    $adapters = @()
    try { $adapters = @(Get-CimInstance Win32_VideoController -ErrorAction Stop) }
    catch { Write-Warning "GPU detection unavailable: $_" }
    $names = @($adapters | ForEach-Object { $_.Name })
    if (@($names | Where-Object { $_ -match 'NVIDIA' }).Count -gt 0) { $Backend = 'cuda' }
    elseif (@($names | Where-Object { $_ -match 'AMD|Radeon|Intel' }).Count -gt 0) { $Backend = 'vulkan' }
    else { $Backend = 'cpu' }
    Write-Host "Detected adapters: $($names -join ', '); selected $Backend. Override with -Backend."
}
$runtime = if ($SideBySide) { Join-Path $runtimeRoot $Backend } else { $runtimeRoot }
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
    $pattern = switch ($Backend) {
        'cpu'    { '^llama-.+-bin-win-cpu-x64\.zip$' }
        'cuda'   { '^llama-.+-bin-win-cuda-12\.4-x64\.zip$' }
        'cuda13' { '^llama-.+-bin-win-cuda-13\.[0-9]+-x64\.zip$' }
        'vulkan' { '^llama-.+-bin-win-vulkan-x64\.zip$' }
        'rocm'   { '^llama-.+-bin-win-rocm-[0-9]+(?:\.[0-9]+)+-x64\.zip$' }
        'sycl'   { '^llama-.+-bin-win-sycl-x64\.zip$' }
    }
    $serverAssets = @($info.assets | Where-Object { $_.name -match $pattern } |
        Sort-Object @{Expression={ if ($_.name -match 'win-(?:cuda|rocm)-([0-9.]+)-x64') { [version]$Matches[1] } else { [version]'0.0' } }} -Descending)
    foreach ($serverAsset in $serverAssets) {
        if ($Backend -in @('cuda', 'cuda13')) {
            if ($serverAsset.name -notmatch 'win-cuda-([0-9.]+)-x64\.zip$') { continue }
            $cudaVersion = [regex]::Escape($Matches[1])
            $cudaAssets = @($info.assets | Where-Object { $_.name -match ('^cudart-llama(?:-.+)?-bin-win-cuda-' + $cudaVersion + '-x64\.zip$') })
            if ($cudaAssets.Count -ne 1) { continue }
            return @($serverAsset, $cudaAssets[0])
        }
        return @($serverAsset)
    }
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
        # Known upstream build with CPU, CUDA, Vulkan, ROCm and SYCL assets.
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
    if ($SideBySide) { New-Item -ItemType Directory -Force -Path $runtimeRoot | Out-Null }
    if (-not $SideBySide -and (Test-Path $runtime)) {
        # Never move or delete separately installed backends when replacing the legacy root.
        foreach ($name in @('cpu','cuda','cuda13','vulkan','rocm','sycl')) {
            if (Test-Path (Join-Path $runtime $name) -PathType Container) {
                throw 'Side-by-side runtimes exist. Use -SideBySide to install or replace a backend without moving them.'
            }
        }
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
    Write-Host "In Agenthera Settings > Models choose the installed llama-server executable."
    if (Test-Path $backup) { Write-Host "Previous runtime retained at $backup" }
    Write-Host "Place GGUF models in $models"
} finally {
    if (Test-Path $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
}
