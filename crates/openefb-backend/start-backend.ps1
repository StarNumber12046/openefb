# Start the OpenEFB Cloud Service (openefb-backend)
#
# This script launches the standalone self-hostable replacement for the efbX cloud.
# It serves wire-compatible routes the Connector calls (auth, catalogue, assets,
# sign-in/sign-up, etc.) backed by local SQLite accounts.
#
# Usage:
#   .\crates\openefb-backend\start-backend.ps1
#
# Configuration is read from %LOCALAPPDATA%\OpenEFB\openefb-backend.json
# (or OPENEFB_BACKEND_CONFIG). Any OPENEFB_BACKEND_* setting overrides the file.

$ErrorActionPreference = 'Stop'

$scriptDir = Split-Path $PSScriptRoot -Parent

# ---------------------------------------------------------------------------
# Environment checks
# ---------------------------------------------------------------------------

# Ensure the backend binary is built
$backendExe = Join-Path $scriptDir "target/debug/openefb-backend.exe"
if (-not (Test-Path $backendExe)) {
    Write-Host "Building openefb-backend..." -ForegroundColor Cyan
    cargo build -p openefb-backend | Out-Null
    if ($LASTEXITCODE -ne 0) {
        Write-Error "Build failed"
        exit 1
    }
}

# ---------------------------------------------------------------------------
# Start
# ---------------------------------------------------------------------------

Write-Host "Starting openefb-backend..." -ForegroundColor Cyan
cargo run -p openefb-backend
