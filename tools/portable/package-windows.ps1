# Build a flat archive for the Windows updater and test what was actually zipped.
param([switch]$Offline)
$ErrorActionPreference = 'Stop'
$out = "gamedev-studio-windows-x64"
$mode = @()
if ($Offline) { $mode = @('--offline') }
& python tools/portable/companion.py verify target/release @mode
if ($LASTEXITCODE -ne 0) { throw "Unverified Windows Companion package" }

New-Item -ItemType Directory $out | Out-Null
Copy-Item target/release/gamedev-studio.exe, target/release/gamedev-studio-mcp.exe, README.md, LICENSE, NOTICE, docs/SETUP.md $out
if (-not $Offline -or (Test-Path target/release/semantic)) {
    Copy-Item -Recurse target/release/semantic $out
}
if ($env:MAGS_COMPANION_DIGEST) {
    Copy-Item -Recurse target/release/AccountSync $out
    Copy-Item target/release/mags-node.exe $out
}
Compress-Archive -Path "$out/*" -DestinationPath "$out.zip"
$temp = Join-Path ([IO.Path]::GetTempPath()) ("mags-check-" + [guid]::NewGuid())
try {
    Expand-Archive -LiteralPath "$out.zip" -DestinationPath $temp
    & python tools/portable/smoke.py $temp @mode
    if ($LASTEXITCODE -ne 0) { throw "Installed Windows host or adapter checks failed" }
} finally {
    if (Test-Path $temp) { Remove-Item -LiteralPath $temp -Recurse -Force }
}
