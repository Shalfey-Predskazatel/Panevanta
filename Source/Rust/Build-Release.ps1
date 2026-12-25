#requires -Version 7.2
[CmdletBinding()]
param(
    [string]$RuntimeRoot,
    [string]$OutputDirectory = (Join-Path $PSScriptRoot 'outputs'),
    [switch]$Offline,
    [switch]$TestPackages,
    [switch]$ReuseNodeModules,
    [switch]$Screenshots
)
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$targetBefore = $env:CARGO_TARGET_DIR
$configBefore = $env:TAURI_CONFIG
$dest = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
if ($RuntimeRoot) { $RuntimeRoot = (Resolve-Path -LiteralPath $RuntimeRoot).ProviderPath }
if ($TestPackages -and !$RuntimeRoot) { throw 'Package tests require -RuntimeRoot' }
function Invoke-BuildTool([string]$Tool, [string[]]$ToolArgs) {
    & $Tool @ToolArgs
    if ($LASTEXITCODE -ne 0) { throw "$Tool exited with $LASTEXITCODE" }
}
Push-Location $root
try {
    if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Run from x64 Developer PowerShell on Windows.' }
    if (!$targetBefore) { $env:CARGO_TARGET_DIR = Join-Path $root 'target' }
    else { $env:CARGO_TARGET_DIR = [IO.Path]::GetFullPath($targetBefore, $root) }
    $built = Join-Path $env:CARGO_TARGET_DIR 'release'
    $cache = Join-Path $env:CARGO_TARGET_DIR 'package-cache'
    $env:TAURI_CONFIG = $null
    $lock = @('--release','--locked')
    if ($Offline) { $lock += '--offline' }
    $ver = (Get-Content tauri.conf.json -Raw | ConvertFrom-Json).version
    foreach ($file in 'Cargo.toml','player/Cargo.toml','installer/Cargo.toml') {
        if (!(Select-String -LiteralPath $file -Pattern ('^version\s*=\s*"' + [regex]::Escape($ver) + '"\s*$') -Quiet)) {
            throw "Mismatched version in $file"
        }
    }
    foreach ($file in 'player/tauri.conf.json','installer/tauri.conf.json','frontend/package.json') {
        if ((Get-Content -LiteralPath $file -Raw | ConvertFrom-Json).version -ne $ver) {
            throw "Mismatched version in $file"
        }
    }
    foreach ($dir in 'icons','player/icons','installer/icons','player/ui/optics') {
        [void][IO.Directory]::CreateDirectory((Join-Path $root $dir))
    }
    Invoke-BuildTool node @('make-icon.cjs')
    Invoke-BuildTool node @('frontend/lens-maps.mjs')
    Copy-Item -Path 'frontend/public/optics/*.png' -Destination 'player/ui/optics'
    Push-Location frontend
    try {
        if (!$ReuseNodeModules) {
            $npmArgs = @('ci','--no-audit','--no-fund')
            if ($Offline) { $npmArgs += '--offline' }
            Invoke-BuildTool npm.cmd $npmArgs
        }
        Invoke-BuildTool node @('-e',"require('esbuild').buildSync({entryPoints:['../player/player.jsx'],bundle:true,minify:true,nodePaths:[process.cwd()+'/node_modules'],outfile:'../player/ui/player.js'})")
        Invoke-BuildTool node @('node_modules/vite/bin/vite.js','build')
        Invoke-BuildTool node @('--test','--test-reporter=spec','test/*.test.js')
    } finally { Pop-Location }
    foreach ($cargo in 'Cargo.toml','player/Cargo.toml') {
        Invoke-BuildTool cargo (@('build','--manifest-path',$cargo) + $lock)
        Invoke-BuildTool cargo (@('test','--manifest-path',$cargo) + $lock)
    }
    Copy-Item -LiteralPath icons/icon.ico -Destination installer/icons/screen.ico
    Copy-Item -LiteralPath player/icons/icon.ico -Destination installer/icons/player.ico
    Copy-Item -LiteralPath icons/brand.png -Destination installer/ui/screen.png
    Copy-Item -LiteralPath player/icons/brand.png -Destination installer/ui/player.png
    Copy-Item -LiteralPath player/ui/lat.woff2,player/ui/cyr.woff2 -Destination installer/ui
    foreach ($kind in 'screen','player') {
        $cmd = @('build','--manifest-path','installer/Cargo.toml') + $lock
        if ($kind -eq 'player') {
            $env:TAURI_CONFIG = Get-Content -LiteralPath installer/player.json -Raw
            $cmd += @('--features','player')
        }
        Invoke-BuildTool cargo $cmd
        $env:TAURI_CONFIG = $null
        Copy-Item -LiteralPath "$built/rtx-setup.exe" -Destination "$built/setup-$kind.exe"
    }
    if ($Screenshots) {
        Invoke-BuildTool cargo (@('build','--manifest-path','showcase/Cargo.toml') + $lock)
        $preview = Join-Path $dest 'Preview'
        [void][IO.Directory]::CreateDirectory($preview)
        foreach ($name in 'screen','screen-light','screen-mono','player','player-light','cover','setup-screen','setup-player-light') {
            $process = Start-Process -FilePath "$built/rtx-preview.exe" -ArgumentList @($name,('"'+$preview+'"')) -WorkingDirectory $built -WindowStyle Hidden -PassThru
            if (!$process.WaitForExit(30000) -or $process.ExitCode) { throw "Could not render $name" }
        }
    }
    if ($RuntimeRoot) {
        $lines = @()
        foreach ($kind in 'screen','player') {
            $app = if ($kind -eq 'player') {'RTX Video Player'} else {'RTX Screen Enhancer'}
            $slug = $app.Replace(' ','-')
            $bin = Get-Item -LiteralPath "$built/$slug.exe"
            if ($bin.VersionInfo.ProductName -ne $app -or $bin.VersionInfo.ProductVersion -ne $ver) { throw 'Unexpected product metadata' }
            Invoke-BuildTool node @('release/pack.cjs',$kind,$RuntimeRoot,$built,$dest,$cache)
            foreach ($tail in 'Portable-win-x64.zip','Setup-win-x64.exe') {
                $path = Join-Path $dest "$slug-$ver-$tail"
                $line = (Get-Content -LiteralPath "$path.sha256" -Raw).Trim()
                if ($line -ne ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash + '  ' + [IO.Path]::GetFileName($path))) { throw "Digest mismatch for $path" }
                $lines += $line
            }
            if ($TestPackages) {
                $installer = Join-Path $dest "$slug-$ver-Setup-win-x64.exe"
                $test = Start-Process -FilePath $installer -ArgumentList @('--test-package', ('"'+$cache+'"')) -WorkingDirectory $cache -WindowStyle Hidden -PassThru -Wait
                if ($test.ExitCode) { throw "Installer self-test failed for $app" }
            }
        }
        Set-Content -LiteralPath "$dest/SHA256SUMS.txt" -Value $lines -Encoding ascii
        Write-Host "Verified packages in $dest"
    } else {
        Write-Host "Binaries built in $built. Supply -RuntimeRoot to build ZIP and Setup packages."
    }
} finally {
    $env:CARGO_TARGET_DIR = $targetBefore
    $env:TAURI_CONFIG = $configBefore
    Pop-Location
}