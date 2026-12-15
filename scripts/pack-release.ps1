<#
.SYNOPSIS
    Builds and packages a self-contained Windows x64 GitHub Release bundle for bimplot.
#>
param(
    [string]$Version = '',
    [string]$OutDir = '',
    [switch]$SkipBuild,
    [switch]$UseNuGetRevitApi
)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
if (-not $Version) {
    $cargoToml = Get-Content (Join-Path $Root 'src-tauri\Cargo.toml') -Raw
    if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw 'Could not determine version from src-tauri\Cargo.toml; pass -Version explicitly.'
    }
}
$Version = $Version.TrimStart('v', 'V')
if (-not $OutDir) { $OutDir = Join-Path $Root 'release-dist' }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

if (-not $SkipBuild) {
    Write-Host '[1/3] Building Geist frontend (Vite)...' -ForegroundColor Yellow
    Push-Location $Root
    try {
        npm run build
        if ($LASTEXITCODE -ne 0) { throw "npm run build failed ($LASTEXITCODE)" }

        Write-Host '[2/3] Building bimplot.exe (GUI) + bimplot-cli.exe (CLI)...' -ForegroundColor Yellow
        cargo build --release --features custom-protocol --manifest-path src-tauri\Cargo.toml
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }

    Write-Host '[3/3] Building Bimplot.RevitBridge (net48 + net8.0-windows Release)...' -ForegroundColor Yellow
    $dotnetArgs = @('build', (Join-Path $Root 'revit-bridge\Bimplot.RevitBridge.csproj'), '-c', 'Release', "-p:Version=$Version")
    if ($UseNuGetRevitApi) { $dotnetArgs += '-p:UseNuGetRevitApi=true' }
    & dotnet @dotnetArgs
    if ($LASTEXITCODE -ne 0) { throw "dotnet build failed ($LASTEXITCODE)" }
}

$guiExe   = Join-Path $Root 'src-tauri\target\release\bimplot.exe'
$cliExe   = Join-Path $Root 'src-tauri\target\release\bimplot-cli.exe'
$dllNet48 = Join-Path $Root 'revit-bridge\bin\Release\net48\Bimplot.RevitBridge.dll'
$dllNet8  = Join-Path $Root 'revit-bridge\bin\Release\net8.0-windows\Bimplot.RevitBridge.dll'
foreach ($req in @($guiExe, $cliExe, $dllNet48, $dllNet8)) {
    if (-not (Test-Path $req)) { throw "Required release binary missing: $req" }
}

$stageName = "bimplot-v$Version-windows-x64"
$stageRoot = Join-Path $OutDir $stageName
if (Test-Path $stageRoot) { Remove-Item -Recurse -Force $stageRoot }
New-Item -ItemType Directory -Force -Path `
    $stageRoot, `
    (Join-Path $stageRoot 'revit-bridge\net48'), `
    (Join-Path $stageRoot 'revit-bridge\net8.0-windows'), `
    (Join-Path $stageRoot 'schema') | Out-Null

[System.IO.File]::WriteAllText((Join-Path $stageRoot 'VERSION'), "$Version`n", [System.Text.UTF8Encoding]::new($false))
foreach ($f in @('LICENSE', 'README.md', 'install.ps1', 'uninstall.ps1')) {
    Copy-Item -Force (Join-Path $Root $f) (Join-Path $stageRoot $f)
}
Copy-Item -Force $guiExe   (Join-Path $stageRoot 'bimplot.exe')
Copy-Item -Force $cliExe   (Join-Path $stageRoot 'bimplot.com')
Copy-Item -Force $dllNet48 (Join-Path $stageRoot 'revit-bridge\net48\Bimplot.RevitBridge.dll')
Copy-Item -Force $dllNet8  (Join-Path $stageRoot 'revit-bridge\net8.0-windows\Bimplot.RevitBridge.dll')
Copy-Item -Force (Join-Path $Root 'schema\export-preset.v1.json') (Join-Path $stageRoot 'schema\export-preset.v1.json')

$versionedZip = Join-Path $OutDir "$stageName.zip"
$latestZip    = Join-Path $OutDir 'bimplot-windows-x64.zip'
foreach ($z in @($versionedZip, $latestZip)) {
    if (Test-Path $z) { Remove-Item -Force $z }
}
Compress-Archive -Path $stageRoot -DestinationPath $versionedZip -CompressionLevel Optimal
Copy-Item -Force $versionedZip $latestZip

$hash = (Get-FileHash -Path $latestZip -Algorithm SHA256).Hash.ToLowerInvariant()
[System.IO.File]::WriteAllText("$versionedZip.sha256", "$hash  $stageName.zip`n", [System.Text.UTF8Encoding]::new($false))
[System.IO.File]::WriteAllText("$latestZip.sha256",    "$hash  bimplot-windows-x64.zip`n", [System.Text.UTF8Encoding]::new($false))

Remove-Item -Recurse -Force $stageRoot
Write-Host "Packed: $versionedZip ($([math]::Round((Get-Item $versionedZip).Length / 1MB, 2)) MB, sha256=$($hash.Substring(0,12))...)" -ForegroundColor Green
Write-Host "Latest: $latestZip" -ForegroundColor Green
