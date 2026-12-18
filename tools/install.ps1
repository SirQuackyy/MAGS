<#
.SYNOPSIS
  One-shot installer for MAGS on Windows 10/11 (x64).

.DESCRIPTION
  1. Installs build prerequisites with winget if missing: Git, Rust (rustup),
     Visual Studio 2022 Build Tools (C++ workload + Windows SDK).
  2. Builds gamedev-studio.exe and gamedev-studio-mcp.exe in release mode
     (rust-toolchain.toml pins Rust 1.100.1; rustup fetches it automatically).
  3. Installs them to %LOCALAPPDATA%\gamedev-studio\app and creates Start Menu
     and Desktop shortcuts.
  4. Launches the app. Everything else (Codex CLI, ChatGPT sign-in, Unity Hub /
     Editor, Blender + MCP add-on, ffmpeg, Git LFS, API keys) is done from the
     app's Setup tab.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File tools\install.ps1
  powershell -ExecutionPolicy Bypass -File tools\install.ps1 -NoLaunch -SkipPrereqs
#>
param(
  [switch]$SkipPrereqs,
  [switch]$NoLaunch,
  [switch]$NoShortcuts
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$dest = Join-Path $env:LOCALAPPDATA 'gamedev-studio\app'

function Step($msg) { Write-Host "`n==> $msg" -ForegroundColor Cyan }
function Have($cmd) { [bool](Get-Command $cmd -ErrorAction SilentlyContinue) }
function Winget($id, $extra = @()) {
  if (-not (Have 'winget')) { throw "winget is missing. Install 'App Installer' from the Microsoft Store, then re-run." }
  Write-Host "    winget install -e --id $id" -ForegroundColor DarkGray
  & winget install -e --id $id --silent --accept-source-agreements --accept-package-agreements @extra
  # -1978335189 (0x8A15002B) = no applicable upgrade, -1978335135 (0x8A150061) = already installed
  if ($LASTEXITCODE -ne 0 -and $LASTEXITCODE -ne -1978335189 -and $LASTEXITCODE -ne -1978335135) { throw "winget install $id failed ($LASTEXITCODE)" }
}
function RefreshPath {
  $env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' + [Environment]::GetEnvironmentVariable('Path', 'User')
  $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
  if (Test-Path $cargoBin) { $env:Path = "$cargoBin;$env:Path" }
}

if (-not $SkipPrereqs) {
  Step 'Checking prerequisites'
  if (-not (Have 'git')) { Winget 'Git.Git'; RefreshPath } else { Write-Host '    Git: ok' }
  if (-not (Have 'cargo')) { Winget 'Rustlang.Rustup'; RefreshPath } else { Write-Host '    Rust: ok' }
  $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
  $hasMsvc = (Test-Path $vswhere) -and (& $vswhere -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath)
  if (-not $hasMsvc) {
    Write-Host '    Installing Visual Studio 2022 Build Tools (C++); this takes a while…'
    Winget 'Microsoft.VisualStudio.2022.BuildTools' @('--override', '--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended')
  } else { Write-Host '    MSVC Build Tools: ok' }
}
RefreshPath
if (-not (Have 'cargo')) { throw 'cargo not found after installing Rust — open a new terminal and re-run.' }

Step "Building (release) in $repo"
Push-Location $repo
try {
  $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
  $release = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath((Join-Path $target 'release'))
  $adapter = Join-Path $release 'AccountSync'
  $node = Join-Path $release 'mags-node.exe'
  if ($env:MAGS_COMPANION_DIGEST -or (Test-Path $adapter) -or (Test-Path $node)) {
    & python tools/portable/companion.py verify $release
    if ($LASTEXITCODE -ne 0) { throw "The staged adapter is incomplete or does not match MAGS_COMPANION_DIGEST." }
  }
  # rust-toolchain.toml pins the compiler; rustup >= 1.28 installs it only on request.
  & rustup toolchain install
  if ($LASTEXITCODE -ne 0) { throw "rustup could not install the pinned toolchain ($LASTEXITCODE)" }
  & cargo build --release -p gamedev-studio -p studio-mcp
  if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
} finally { Pop-Location }

Step "Installing to $dest"
New-Item -ItemType Directory -Force -Path $dest | Out-Null
foreach ($exe in 'gamedev-studio.exe', 'gamedev-studio-mcp.exe') {
  Copy-Item (Join-Path $release $exe) (Join-Path $dest $exe) -Force
}
if ((Test-Path $adapter) -or (Test-Path $node)) {
  if (!(Test-Path (Join-Path $adapter 'manifest.json')) -or !(Test-Path $node)) { throw 'Incomplete MAGS Companion package.' }
  Copy-Item $node -Destination $dest -Force
  Copy-Item $adapter -Destination $dest -Recurse -Force
}
Copy-Item (Join-Path $repo 'README.md') $dest -Force
Copy-Item (Join-Path $repo 'docs\SETUP.md') $dest -Force -ErrorAction SilentlyContinue

if (-not $NoShortcuts) {
  Step 'Creating shortcuts'
  $shell = New-Object -ComObject WScript.Shell
  foreach ($dir in @([Environment]::GetFolderPath('Programs'), [Environment]::GetFolderPath('Desktop'))) {
    $lnk = $shell.CreateShortcut((Join-Path $dir 'MAGS.lnk'))
    $lnk.TargetPath = Join-Path $dest 'gamedev-studio.exe'
    $lnk.WorkingDirectory = $dest
    $lnk.Description = 'MAGS - Multi Agent Game Studio'
    $lnk.Save()
  }
}

Write-Host "`nInstalled: $dest\gamedev-studio.exe" -ForegroundColor Green
Write-Host 'Next: the app opens on the Setup tab — follow its checklist (Codex, ChatGPT sign-in, Unity, Blender…).'
if (-not $NoLaunch) { Start-Process (Join-Path $dest 'gamedev-studio.exe') }
