param(
    [switch]$SkipBuild,
    [switch]$UseNuGetRevitApi
)
$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $MyInvocation.MyCommand.Path
$Csproj = Join-Path $Root 'Bimplot.RevitBridge.csproj'

if (-not $SkipBuild) {
    $argsList = @('build', $Csproj, '-c', 'Release')
    if ($UseNuGetRevitApi) { $argsList += '-p:UseNuGetRevitApi=true' }
    & dotnet @argsList
    if ($LASTEXITCODE -ne 0) { throw "dotnet build failed ($LASTEXITCODE)" }
}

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

    $srcDll = Join-Path $Root ("bin\Release\" + $rv.Tfm + '\Bimplot.RevitBridge.dll')
    if (-not (Test-Path $srcDll)) { continue }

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
        Write-Warning "Revit $yr is running -> staged $pendingDll (close & restart Revit $yr to activate)."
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
