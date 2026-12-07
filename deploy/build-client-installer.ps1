#!/usr/bin/env pwsh
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$builder = Join-Path $repo 'apps/desktop/tools/build-installer.mjs'
& node $builder @args
exit $LASTEXITCODE
