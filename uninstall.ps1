<#
.SYNOPSIS
    Cleanly uninstalls bimplot binaries, PATH entry, and Revit 2024-2026 Bridge add-ins.
    Preserves user presets in %LOCALAPPDATA%\bimplot\presets unless -PurgePresets is passed.
#>
param(
    [switch]$PurgePresets
)
$ErrorActionPreference = 'Stop'

Stop-Process -Name bimplot -Force -ErrorAction SilentlyContinue

$InstallDir = Join-Path $env:LOCALAPPDATA 'bimplot'
foreach ($f in @('bimplot.exe', 'bimplot.exe.old', 'bimplot.com', 'VERSION')) {
    $p = Join-Path $InstallDir $f
    if (Test-Path $p) { Remove-Item -Force $p -ErrorAction SilentlyContinue }
}
if ($PurgePresets -and (Test-Path $InstallDir)) {
    Remove-Item -Recurse -Force $InstallDir -ErrorAction SilentlyContinue
}

foreach ($yr in @('2024', '2025', '2026')) {
    $addins = Join-Path $env:APPDATA "Autodesk\Revit\Addins\$yr"
    $shortYr = $yr.Substring(2)
    $manifest = Join-Path $addins "Bimplot.R$shortYr.addin"
    $dir = Join-Path $addins 'Bimplot'
    if (Test-Path $manifest) { Remove-Item -Force $manifest -ErrorAction SilentlyContinue }
    if (Test-Path $dir) { Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue }
}

$userPath = [Environment]::GetEnvironmentVariable('PATH', 'User')
if ($userPath) {
    $kept = ($userPath -split ';') | Where-Object { $_ -ne '' -and ($_.TrimEnd('\') -ine $InstallDir.TrimEnd('\')) }
    [Environment]::SetEnvironmentVariable('PATH', ($kept -join ';'), 'User')
}

Write-Host 'bimplot uninstalled cleanly.' -ForegroundColor Green
