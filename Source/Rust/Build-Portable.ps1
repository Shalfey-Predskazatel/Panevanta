[CmdletBinding(DefaultParameterSetName = 'Package')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Package')][string]$Baseline,
    [Parameter(Mandatory, ParameterSetName = 'Package')][string]$OutputDirectory,
    [Parameter(Mandatory, ParameterSetName = 'Check')][switch]$CheckExportsOnly,
    [Parameter(Mandatory, ParameterSetName = 'Check')]
    [Parameter(ParameterSetName = 'Package')]
    [string]$NativeDll,
    [Parameter(ParameterSetName = 'Package')][string]$FixedWebView2,
    [string]$NrBridge,
    [Parameter(ParameterSetName = 'Package')][string]$NrSdkLicense,
    [Parameter(ParameterSetName = 'Package')][string]$NrRuntime,
    [Parameter(ParameterSetName = 'Package')][string]$FFmpegDirectory
)

$ErrorActionPreference = 'Stop'
function Assert-PanevantaExports([string]$Path, [string[]]$Required) {
    if (!(Test-Path -LiteralPath $Path -PathType Leaf)) { throw "Missing input DLL: $Path" }
    $inspector = Get-Command dumpbin.exe -CommandType Application -ErrorAction SilentlyContinue
    if (!$inspector) { throw 'Run this script from a Visual Studio Developer PowerShell with dumpbin.exe.' }
    # Read the PE export table without loading the input DLL or its dependencies.
    $lines = & $inspector.Source /nologo /headers /exports (Resolve-Path -LiteralPath $Path).ProviderPath
    if ($LASTEXITCODE -ne 0 -or !($lines -match '^\s*8664\s') -or !($lines -match '^\s*DLL\s*$')) {
        throw "Expected a Windows x64 DLL: $Path"
    }
    $exports = foreach ($line in $lines) {
        if ($line -match '^\s*\d+\s+[\da-f]+\s+[\da-f]{8,16}\s+(\w+)\b') { $Matches[1] }
    }
    $missing = @($Required | Where-Object { $exports -cnotcontains $_ })
    if ($missing.Count) {
        throw "Incompatible DLL: $Path. Missing exports: $($missing -join ', '). Rebuild the DLL from the same source tree."
    }
}

if (!$CheckExportsOnly) {
    $baselineRoot = (Resolve-Path -LiteralPath $Baseline).ProviderPath
    $outputRoot = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
    if (Test-Path -LiteralPath $outputRoot) {
        throw "Choose an output directory that does not yet exist: $outputRoot"
    }
    $sdk = Join-Path $baselineRoot 'Dependencies/NVIDIA-VideoFX'
    $program = Join-Path $baselineRoot 'Program'
    if (!$NativeDll) { $NativeDll = Join-Path $program 'Panevanta.Native.dll' }
}
Assert-PanevantaExports $NativeDll @('PaneCreateCaptureDevice','PaneCreateCalibrated','PaneSubmit','PaneSetHdrPeak','PaneDestroy','PaneFileFrame')
if ($NrBridge) {
    Assert-PanevantaExports $NrBridge @('PaneNrCreate','PaneNrProcess','PaneNrDestroy','PaneNrConfigureV2','PaneNrResize')
}
if ($CheckExportsOnly) {
    Write-Output 'Required x64 DLL exports verified.'
    return
}
foreach ($file in @((Join-Path $sdk 'bin/NVVideoEffects.dll'), (Join-Path $program 'msvcp140.dll'),
        (Join-Path $program 'vcruntime140.dll'), (Join-Path $program 'vcruntime140_1.dll'))) {
    if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing input file: $file" }
}
if ($NrBridge -and (!$NrSdkLicense -or !(Test-Path -LiteralPath $NrSdkLicense -PathType Leaf))) {
    throw 'Pass the NR bridge and its NVIDIA SDK license file.'
}
if ($NrRuntime) {
    if (!$NrBridge) { throw 'Pass the NR bridge with the runtime.' }
    $NrRuntime = (Resolve-Path -LiteralPath $NrRuntime).ProviderPath
    $version = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($NrRuntime)
    if ([version]::new($version.FileMajorPart, $version.FileMinorPart, $version.FileBuildPart) -lt [version]'310.9.16') {
        throw 'DLSS NR requires NVIDIA runtime 310.9.16 or later.'
    }
    $signature = Get-AuthenticodeSignature -LiteralPath $NrRuntime
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch '(?:^|, )CN=NVIDIA Corporation(?:,|$)') {
        throw 'The portable NR runtime must have a valid NVIDIA signature.'
    }
}
if ($FixedWebView2) {
    $FixedWebView2 = (Resolve-Path -LiteralPath $FixedWebView2).ProviderPath
    if (!(Test-Path -LiteralPath (Join-Path $FixedWebView2 'msedgewebview2.exe') -PathType Leaf)) {
        throw 'FixedWebView2 must contain the extracted Microsoft WebView2 Fixed Version runtime.'
    }
}

Push-Location (Join-Path $PSScriptRoot 'frontend')
try {
    npm ci --no-audit --no-fund
    if ($LASTEXITCODE) { throw "npm ci failed with exit code $LASTEXITCODE" }
    npm run build
    if ($LASTEXITCODE) { throw "Vite build failed with exit code $LASTEXITCODE" }
}
finally { Pop-Location }

$manifest = Join-Path $PSScriptRoot 'Cargo.toml'
cargo build --release --locked --target x86_64-pc-windows-msvc --manifest-path $manifest
if ($LASTEXITCODE) { throw "Cargo build failed with exit code $LASTEXITCODE" }
$metadata = cargo metadata --no-deps --format-version 1 --manifest-path $manifest | ConvertFrom-Json
$executable = Join-Path $metadata.target_directory 'x86_64-pc-windows-msvc/release/rtx-screen-enhancer.exe'

$destination = Join-Path $outputRoot 'Program'
$dependencies = Join-Path $outputRoot 'Dependencies'
$licenses = Join-Path $outputRoot 'Licenses'
New-Item -ItemType Directory -Path $destination,$dependencies,$licenses | Out-Null
Copy-Item -LiteralPath $executable -Destination (Join-Path $destination 'RTX Screen Enhancer.exe')
Copy-Item -LiteralPath $NativeDll -Destination (Join-Path $destination 'Panevanta.Native.dll')
if ($NrBridge) {
    Copy-Item -LiteralPath $NrBridge -Destination (Join-Path $destination 'Panevanta.NR.dll')
    Copy-Item -LiteralPath $NrSdkLicense -Destination (Join-Path $licenses 'NVIDIA-DLSS-SDK-LICENSE.txt')
}
foreach ($name in 'msvcp140.dll','vcruntime140.dll','vcruntime140_1.dll') {
    Copy-Item -LiteralPath (Join-Path $program $name) -Destination $destination
}
Copy-Item -LiteralPath $sdk -Destination $dependencies -Recurse
if (!$FFmpegDirectory) { $FFmpegDirectory = Join-Path $baselineRoot 'Dependencies/FFmpeg' }
$mediaDir = New-Item -ItemType Directory (Join-Path $dependencies 'FFmpeg')
foreach ($file in 'ffmpeg.exe','ffprobe.exe','LICENSE','README.txt') {
    Copy-Item -LiteralPath (Join-Path $FFmpegDirectory $file) -Destination $mediaDir.FullName
}
if ($NrRuntime) {
    $nrDestination = Join-Path $dependencies 'DLSS-NR'
    New-Item -ItemType Directory -Path $nrDestination | Out-Null
    Copy-Item -LiteralPath $NrRuntime -Destination (Join-Path $nrDestination 'nvngx_dlssnr.dll')
}
if ($FixedWebView2) {
    Copy-Item -LiteralPath $FixedWebView2 -Destination (Join-Path $dependencies 'WebView2') -Recurse
}
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'START-HERE.ru.md') -Destination $outputRoot
Copy-Item -LiteralPath (Join-Path $PSScriptRoot '../../docs/qa-0.8.ru.md') -Destination (Join-Path $outputRoot 'QA.ru.md')
Copy-Item -LiteralPath (Join-Path $PSScriptRoot '../../LICENSE') -Destination $licenses
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'THIRD-PARTY.md') -Destination $licenses
$modules = Join-Path $PSScriptRoot 'frontend/node_modules'
foreach ($module in @('react','react-dom','lucide-react','@fontsource-variable/ibm-plex-sans','@radix-ui/react-switch','@radix-ui/react-slot','@radix-ui/react-select','@radix-ui/react-dialog','class-variance-authority','clsx','tailwind-merge','tailwindcss','@tauri-apps/api')) {
    $notice = Get-ChildItem -LiteralPath (Join-Path $modules $module) -File | Where-Object Name -Match '^(LICENSE|LICENCE|COPYING)(\..*)?$'
    foreach ($file in $notice) {
        $name = $module.Replace('/', '-').TrimStart('@') + '-' + $file.Name + '.txt'
        Copy-Item -LiteralPath $file.FullName -Destination (Join-Path $licenses $name)
    }
}
Write-Output "Portable build: $outputRoot"
