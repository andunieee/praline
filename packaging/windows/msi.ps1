# Build the release app and package it for Windows, in dist\: the installer (praline.wxs, needs WiX 3's candle and
# light in PATH) and the portable folder dist\praline (praline.exe), which the release zips.
# Usage: powershell -File packaging\windows\msi.ps1
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..\..")
$version = $env:VERSION
if (-not $version) {
    $version = git describe --tags --abbrev=0 --match "v*" 2>$null
    if ($LASTEXITCODE -ne 0 -or -not $version) { $version = "0.0.0" }
}
$version = $version -replace '^v', ''
cargo build --release --locked --features real-money --bin praline
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory

New-Item -ItemType Directory -Force -Path dist\praline | Out-Null
Copy-Item "$target\release\praline.exe" dist\praline\praline.exe

$obj = Join-Path $env:TEMP "praline.wixobj"
candle -nologo -arch x64 "-dVersion=$version" "-dProductName=Praline" "-dPackage=praline" `
    "-dUpgradeCode=4b26e777-1be0-4ff3-8097-12c8b1a9d5ff" `
    "-dAppGuid=5585ac84-ffe2-41b6-96d8-856565ece632" `
    "-dMenuGuid=7d9636a3-dcf8-45ff-8b8b-00eb503de5a0" `
    "-dExe=dist\praline\praline.exe" "-dIcon=packaging\windows\praline.ico" `
    -out $obj packaging\windows\praline.wxs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
light -nologo -out "dist\praline-$version.msi" $obj
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
