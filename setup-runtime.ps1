[CmdletBinding()]
param(
    [ValidateSet('cpu', 'cuda')]
    [string]$Backend = 'cpu',
    [string]$Release = 'latest',
    [switch]$Force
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
if ((Test-Path $server) -and -not $Force) {
    Write-Host "Runtime already installed: $server"
    Write-Host 'Use -Force to replace it or switch backend.'
    return
}
$tag = if ($Release -eq 'latest') { 'latest' } else { 'tags/' + [Uri]::EscapeDataString($Release) }
$releaseInfo = Invoke-RestMethod -Uri "https://api.github.com/repos/ggml-org/llama.cpp/releases/$tag" -Headers @{ 'User-Agent' = 'Agenthera-runtime-setup' }
$pattern = if ($Backend -eq 'cuda') { '^llama-b[0-9]+-bin-win-cuda-12\.4-x64\.zip$' } else { '^llama-b[0-9]+-bin-win-cpu-x64\.zip$' }
$asset = @($releaseInfo.assets | Where-Object { $_.name -match $pattern })
if ($asset.Count -ne 1) { throw "No unique $Backend Windows x64 archive in release $($releaseInfo.tag_name)." }
$assets = @($asset[0])
if ($Backend -eq 'cuda') {
    $cuda = @($releaseInfo.assets | Where-Object { $_.name -eq 'cudart-llama-bin-win-cuda-12.4-x64.zip' })
    if ($cuda.Count -ne 1) { throw 'Matching CUDA runtime archive not found.' }
    $assets += $cuda[0]
}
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
