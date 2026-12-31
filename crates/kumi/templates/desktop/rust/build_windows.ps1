# Written once by `kumi desktop windows`; yours from here on.
# Compiles the native Windows WebView2 desktop shell and bundles kumi-server.exe beside it.
param(
    [string]$Server = "",
    [switch]$DebugBuild
)
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

$Target = "{{CRATE}}"
$Profile = if ($DebugBuild) { "debug" } else { "release" }

if ($DebugBuild) {
    cargo build
} else {
    cargo build --release
}

$OutDir = "build\$Target"
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
Copy-Item "target\$Profile\$Target.exe" "$OutDir\$Target.exe" -Force

if ($Server -and (Test-Path $Server)) {
    Copy-Item $Server "$OutDir\kumi-server.exe" -Force
}

if (Test-Path "app.ico") {
    Copy-Item "app.ico" "$OutDir\app.ico" -Force
}

Write-Host "Built $OutDir\$Target.exe"
