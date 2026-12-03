<#
.SYNOPSIS
  Developer launcher for EnterpriseAgent Desktop on Windows.

.DESCRIPTION
  Electron downloads its platform binary from GitHub during `npm install`. That host is often
  unreachable from mainland-China networks, leaving node_modules/electron without dist/electron.exe.
  This script defaults ELECTRON_MIRROR to npmmirror, repairs a partially installed Electron binary,
  and retries npm install through the npmmirror registry when the default registry/download fails.

  Requirements: Windows 10/11, Node.js >= 22, and (unless -SkipDaemon/-DaemonUrl is used) a Rust toolchain.

.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\dev.ps1

.EXAMPLE
  .\scripts\dev.ps1 -SkipDaemon

.EXAMPLE
  .\scripts\dev.ps1 -DaemonUrl http://192.168.1.50:9800

.EXAMPLE
  .\scripts\dev.ps1 -NpmRegistry https://registry.npmmirror.com

.NOTES
  Prefer scripts\dev.cmd for double-click or cmd.exe usage; it bypasses the PowerShell execution
  policy for this invocation only.
#>
[CmdletBinding()]
param(
  [switch]$SkipDaemon,
  [switch]$SkipInstall,
  [string]$NpmRegistry = '',
  [string]$NpmRegistryFallback = 'https://registry.npmmirror.com',
  [string]$ElectronMirror = '',
  [string]$DaemonUrl = ''
)

$ErrorActionPreference = 'Stop'

$rootDir = Split-Path -Parent $PSScriptRoot
$desktopDir = Join-Path $rootDir 'apps\desktop'
$nodeModules = Join-Path $desktopDir 'node_modules'
$electronPackage = Join-Path $nodeModules 'electron\package.json'
$electronExe = Join-Path $nodeModules 'electron\dist\electron.exe'
$electronInstallScript = Join-Path $nodeModules 'electron\install.js'

if (-not $ElectronMirror) {
  if ($env:ELECTRON_MIRROR) {
    $ElectronMirror = $env:ELECTRON_MIRROR
  } else {
    $ElectronMirror = 'https://npmmirror.com/mirrors/electron/'
  }
}
$env:ELECTRON_MIRROR = $ElectronMirror

if ($env:ELECTRON_SKIP_BINARY_DOWNLOAD -and $env:ELECTRON_SKIP_BINARY_DOWNLOAD -ne '0') {
  Write-Warning 'ELECTRON_SKIP_BINARY_DOWNLOAD is set; clearing it for this dev launch so Electron can run.'
  Remove-Item Env:ELECTRON_SKIP_BINARY_DOWNLOAD
}

if (-not $NpmRegistry -and $env:EA_NPM_REGISTRY) {
  $NpmRegistry = $env:EA_NPM_REGISTRY
}
if (-not $DaemonUrl -and $env:EA_DAEMON_URL) {
  $DaemonUrl = $env:EA_DAEMON_URL
}
if ($DaemonUrl) {
  $env:EA_DAEMON_URL = $DaemonUrl
}

function Invoke-Npm {
  param([string[]]$NpmArgs)

  Push-Location $desktopDir
  try {
    & $npm @NpmArgs
    if ($LASTEXITCODE -ne 0) {
      throw "npm $($NpmArgs -join ' ') failed with exit code $LASTEXITCODE"
    }
  } finally {
    Pop-Location
  }
}

function Install-NpmDependencies {
  param([string]$Registry = $NpmRegistry)

  $npmArgs = @('install', '--no-audit', '--no-fund')
  if ($Registry) {
    $npmArgs += @('--registry', $Registry)
  }
  Invoke-Npm -NpmArgs $npmArgs
}

function Install-NpmDependenciesWithFallback {
  try {
    Install-NpmDependencies
  } catch {
    if ($NpmRegistry) {
      throw
    }
    Write-Warning "npm install failed: $($_.Exception.Message)"
    Write-Host "  Retrying via npm mirror $NpmRegistryFallback ..."
    Install-NpmDependencies -Registry $NpmRegistryFallback
  }
}

function Repair-ElectronBinary {
  if (Test-Path $electronInstallScript) {
    Write-Host "  Running Electron install script with ELECTRON_MIRROR=$ElectronMirror ..."
    Push-Location $desktopDir
    try {
      & node 'node_modules\electron\install.js'
      if ($LASTEXITCODE -ne 0) {
        Write-Warning "Electron install script exited with code $LASTEXITCODE"
      }
    } finally {
      Pop-Location
    }
  }

  if (-not (Test-Path $electronExe)) {
    Write-Host '  Rebuilding Electron through npm ...'
    try {
      Invoke-Npm -NpmArgs @('rebuild', 'electron')
    } catch {
      Write-Warning "npm rebuild electron failed: $($_.Exception.Message)"
    }
  }
}

Write-Host '[1/3] Preparing Node.js and Electron Desktop dependencies...'

$nodeCommand = Get-Command node -ErrorAction SilentlyContinue
if (-not $nodeCommand) {
  throw 'Node.js >=22 is required. Install it from https://nodejs.org/.'
}

$nodeVersion = (& node --version).Trim()
$nodeMajor = [int](($nodeVersion -replace '^v', '').Split('.')[0])
if ($nodeMajor -lt 22) {
  throw "Node.js >=22 is required; found $nodeVersion."
}

$npmCommand = Get-Command npm.cmd -ErrorAction SilentlyContinue
if (-not $npmCommand) {
  $npmCommand = Get-Command npm -ErrorAction SilentlyContinue
}
if (-not $npmCommand) {
  throw 'npm was not found. Reinstall Node.js (which bundles npm).'
}
$npm = $npmCommand.Path

Write-Host "  Electron mirror: $ElectronMirror"
if ($NpmRegistry) {
  Write-Host "  npm registry:    $NpmRegistry"
}

if ($SkipInstall) {
  if (-not (Test-Path $electronExe)) {
    throw "Electron binary is missing: $electronExe`nRerun without -SkipInstall so the script can repair it."
  }
} else {
  if (-not (Test-Path $nodeModules) -or -not (Test-Path $electronPackage)) {
    Install-NpmDependenciesWithFallback
  }

  if (-not (Test-Path $electronExe)) {
    Write-Host '  Electron binary is missing (common after a failed China-network install).'
    Repair-ElectronBinary
  }

  if (-not (Test-Path $electronExe)) {
    Write-Host '  Electron is still missing; retrying a full npm install ...'
    Install-NpmDependenciesWithFallback
  }

  if (-not (Test-Path $electronExe)) {
    $helpMessage = @(
      "Electron binary is still missing: $electronExe",
      '',
      'Try manually:',
      '  cd apps\desktop',
      "  `$env:ELECTRON_MIRROR = '$ElectronMirror'",
      '  node node_modules\electron\install.js',
      '',
      'If you use a proxy, set HTTP_PROXY and HTTPS_PROXY before running this script.'
    ) -join [Environment]::NewLine
    throw $helpMessage
  }
}

$buildDaemon = -not $SkipDaemon
if ($DaemonUrl) {
  $buildDaemon = $false
  Write-Host "[2/3] Using remote daemon $DaemonUrl; skipping local ea-daemon build."
} elseif (-not $buildDaemon) {
  Write-Host '[2/3] Skipping ea-daemon build (-SkipDaemon).'
} else {
  Write-Host '[2/3] Building ea-daemon (release)...'
  $cargoCommand = Get-Command cargo -ErrorAction SilentlyContinue
  if (-not $cargoCommand) {
    throw 'cargo was not found. Install the Rust toolchain, or use -SkipDaemon / -DaemonUrl with a remote daemon.'
  }

  Push-Location $rootDir
  try {
    & cargo build --release -p ea-daemon
    if ($LASTEXITCODE -ne 0) {
      throw "cargo build failed with exit code $LASTEXITCODE"
    }
  } finally {
    Pop-Location
  }
}

Write-Host '[3/3] Building and launching EnterpriseAgent Desktop...'
$exitCode = 0
Push-Location $desktopDir
try {
  & $npm start
  $exitCode = $LASTEXITCODE
} finally {
  Pop-Location
}

exit $exitCode
