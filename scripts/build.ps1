[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
$cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
if (-not (Test-Path -LiteralPath $cargo)) { $cargo = 'cargo' }
Push-Location $project
try {
    & $cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'Rust release build failed' }
    Copy-Item -LiteralPath (Join-Path $project 'catalog.toml') -Destination (Join-Path $project 'target\release\catalog.toml')
    Copy-Item -LiteralPath (Join-Path $project 'target\release\wifi-wordlists.exe') -Destination (Join-Path $project 'wifi-wordlists.exe')
} finally { Pop-Location }
