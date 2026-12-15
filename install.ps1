<#
.SYNOPSIS
    Installs bimplot (GUI + CLI + standalone Revit 2024-2026 Bridge).
    Works as a one-line remote installer (irm ... | iex), offline from an unpacked release ZIP,
    or directly from a local source checkout.
#>
param(
    [string]$Version = 'latest',
    [string]$Repo = 'mytischi/bimplot',
    [string]$InstallDir = '',
    [switch]$LocalBuild,
    [switch]$NoModifyPath
)

$ErrorActionPreference = 'Stop'
if (-not $InstallDir) { $InstallDir = Join-Path $env:LOCALAPPDATA 'bimplot' }

$ScriptDir = if ($PSCommandPath) { Split-Path -Parent $PSCommandPath } else { '' }
$BundleRoot = $null
$TempDownload = $null

try {
    if ($ScriptDir -and (Test-Path (Join-Path $ScriptDir 'bimplot.exe')) -and (Test-Path (Join-Path $ScriptDir 'bimplot.com'))) {
        # Case 1: Unpacked release bundle
        $BundleRoot = $ScriptDir
    } elseif ($ScriptDir -and (Test-Path (Join-Path $ScriptDir 'src-tauri\Cargo.toml'))) {
        # Case 2: Local source repository
        $srcExe = Join-Path $ScriptDir 'src-tauri\target\release\bimplot.exe'
        $srcCli = Join-Path $ScriptDir 'src-tauri\target\release\bimplot-cli.exe'
        if ($LocalBuild -or -not (Test-Path $srcExe) -or -not (Test-Path $srcCli)) {
            Push-Location $ScriptDir
            try {
                npm run build
                if ($LASTEXITCODE -ne 0) { throw "Frontend build failed ($LASTEXITCODE)" }
                cargo build --release --features custom-protocol --manifest-path src-tauri\Cargo.toml
                if ($LASTEXITCODE -ne 0) { throw "Rust release build failed ($LASTEXITCODE)" }
            } finally {
                Pop-Location
            }
        }
        $BundleRoot = $ScriptDir
    } else {
        # Case 3: Remote one-line install via GitHub Releases
        $TempDownload = Join-Path $env:TEMP ("bimplot_install_" + [Guid]::NewGuid().ToString('N').Substring(0, 8))
        New-Item -ItemType Directory -Force -Path $TempDownload | Out-Null

        $zipName = if ($Version -eq 'latest') { 'bimplot-windows-x64.zip' } else {
            $cleanVer = $Version.TrimStart('v', 'V')
            "bimplot-v$cleanVer-windows-x64.zip"
        }
        $baseUrl = if ($Version -eq 'latest') {
            "https://github.com/$Repo/releases/latest/download"
        } else {
            $tag = if ($Version.StartsWith('v')) { $Version } else { "v$Version" }
            "https://github.com/$Repo/releases/download/$tag"
        }

        $zipPath = Join-Path $TempDownload $zipName
        $shaPath = "$zipPath.sha256"
        Write-Host "Downloading $baseUrl/$zipName ..." -ForegroundColor Cyan
        Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$zipName" -OutFile $zipPath
        Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$zipName.sha256" -OutFile $shaPath

        $expected = ((Get-Content $shaPath -Raw).Trim() -split '\s+')[0].ToLowerInvariant()
        $actual = (Get-FileHash -Path $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($expected -ne $actual) {
            throw "SHA-256 mismatch! Expected $expected, got $actual."
        }
        Write-Host "SHA-256 verified ($($actual.Substring(0, 12))...)" -ForegroundColor Green

        $extractDir = Join-Path $TempDownload 'extract'
        Expand-Archive -Path $zipPath -DestinationPath $extractDir -Force
        $sub = Get-ChildItem $extractDir -Directory | Select-Object -First 1
        $BundleRoot = if ($sub) { $sub.FullName } else { $extractDir }
    }

    $guiSrc = if (Test-Path (Join-Path $BundleRoot 'bimplot.exe')) {
        Join-Path $BundleRoot 'bimplot.exe'
    } else {
        Join-Path $BundleRoot 'src-tauri\target\release\bimplot.exe'
    }
    $cliSrc = if (Test-Path (Join-Path $BundleRoot 'bimplot.com')) {
        Join-Path $BundleRoot 'bimplot.com'
    } else {
        Join-Path $BundleRoot 'src-tauri\target\release\bimplot-cli.exe'
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $BinDest = Join-Path $InstallDir 'bimplot.exe'
    $ComDest = Join-Path $InstallDir 'bimplot.com'

    # Safe hot-swap if bimplot.exe is currently open
    if (Test-Path $BinDest) {
        $old = "$BinDest.old"
        Remove-Item -Force $old -ErrorAction SilentlyContinue
        try { Move-Item -Force $BinDest $old } catch { }
    }
    Copy-Item -Force $guiSrc $BinDest
    Copy-Item -Force $cliSrc $ComDest
    Write-Host "Installed bimplot.exe (GUI) -> $BinDest" -ForegroundColor Green
    Write-Host "Installed bimplot.com (CLI) -> $ComDest" -ForegroundColor Green

    # Install Revit 2024 / 2025 / 2026 Bridge Add-In
    $matrix = @(
        @{ Year = '2024'; Tfm = 'net48';          AddInId = '{9C4A2E71-2024-4B8F-A12E-7D3B5E100101}'; File = 'Bimplot.R24.addin' },
        @{ Year = '2025'; Tfm = 'net8.0-windows'; AddInId = '{9C4A2E71-2025-4B8F-A12E-7D3B5E100102}'; File = 'Bimplot.R25.addin' },
        @{ Year = '2026'; Tfm = 'net8.0-windows'; AddInId = '{9C4A2E71-2026-4B8F-A12E-7D3B5E100103}'; File = 'Bimplot.R26.addin' }
    )
    foreach ($rv in $matrix) {
        $yr = $rv.Year
        $prog = "C:\Program Files\Autodesk\Revit $yr"
        $addins = Join-Path $env:APPDATA "Autodesk\Revit\Addins\$yr"
        if (-not ((Test-Path $prog) -or (Test-Path $addins))) { continue }

        $dllCandidates = @(
            (Join-Path $BundleRoot ("revit-bridge\" + $rv.Tfm + '\Bimplot.RevitBridge.dll')),
            (Join-Path $BundleRoot ("revit-bridge\bin\Release\" + $rv.Tfm + '\Bimplot.RevitBridge.dll'))
        )
        $srcDll = $dllCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
        if (-not $srcDll) { continue }

        $destSub = Join-Path $addins 'Bimplot'
        New-Item -ItemType Directory -Force -Path $destSub | Out-Null
        $destDll = Join-Path $destSub 'Bimplot.RevitBridge.dll'
        $pendingDll = "$destDll.pending"
        try {
            Copy-Item -Force $srcDll $destDll
            if (Test-Path $pendingDll) { Remove-Item -Force $pendingDll -ErrorAction SilentlyContinue }
            Write-Host "Installed Revit $yr bridge ($($rv.Tfm)) -> $destDll" -ForegroundColor Green
        } catch {
            Copy-Item -Force $srcDll $pendingDll
            Write-Warning "Revit $yr is running -> staged $pendingDll (restart Revit $yr to activate)."
        }

        $manifest = @"
<?xml version="1.0" encoding="utf-8"?>
<RevitAddIns>
  <AddIn Type="Application">
    <Name>bimplot ({arch++})</Name>
    <Assembly>Bimplot\Bimplot.RevitBridge.dll</Assembly>
    <FullClassName>Bimplot.RevitBridge.App</FullClassName>
    <AddInId>$($rv.AddInId)</AddInId>
    <VendorId>archplusplus</VendorId>
    <VendorDescription>{arch++} bimplot Read-Only Batch Exporter Bridge</VendorDescription>
  </AddIn>
</RevitAddIns>
"@
        [System.IO.File]::WriteAllText((Join-Path $addins $rv.File), $manifest, [System.Text.UTF8Encoding]::new($false))
    }

    if (-not $NoModifyPath) {
        $userPath = [Environment]::GetEnvironmentVariable('PATH', 'User')
        if ([string]::IsNullOrWhiteSpace($userPath)) { $userPath = '' }
        $parts = $userPath -split ';' | Where-Object { $_ -ne '' }
        if (-not ($parts | Where-Object { $_.TrimEnd('\') -ieq $InstallDir.TrimEnd('\') })) {
            [Environment]::SetEnvironmentVariable('PATH', (($parts + $InstallDir) -join ';'), 'User')
            Write-Host "Added $InstallDir to User PATH" -ForegroundColor Cyan
        }
    }

    Write-Host "Done. Launch 'bimplot' from terminal or Revit -> {arch++} -> bimplot." -ForegroundColor Green
} finally {
    if ($TempDownload -and (Test-Path $TempDownload)) {
        Remove-Item -Recurse -Force $TempDownload -ErrorAction SilentlyContinue
    }
}
