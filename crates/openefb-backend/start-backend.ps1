# Start the OpenEFB Cloud Service (openefb-backend)
#
# This script launches the standalone self-hostable replacement for the efbX cloud.
# It serves wire-compatible routes the Connector calls (auth, catalogue, assets,
# sign-in/sign-up, etc.) backed by local SQLite accounts.
#
# Usage:
#   .\crates\openefb-backend\start-backend.ps1
#
# Environment variables (all optional, defaults shown):
#   OPENEFB_BACKEND_BIND           Address to bind to  (default: 127.0.0.1:9877)
#   OPENEFB_BACKEND_DATABASE       SQLite database file (default: %LOCALAPPDATA%\OpenEFB\openefb-backend.sqlite)
#   OPENEFB_BACKEND_OPERATOR_CREDENTIAL
#                                  Operator credential JSON file (default: %LOCALAPPDATA%\OpenEFB\operator-credential.json)
#   OPENEFB_BACKEND_VALIDATE_URL   efbX validate endpoint for ingestion (default: https://api2.efbx.io/auth/validate.php)
#   OPENEFB_BACKEND_REFRESH_URL    efbX refresh endpoint for ingestion (default: https://api2.efbx.io/auth/refreshTokens.php)
#   OPENEFB_BACKEND_NAVIGRAPH_CLIENT_ID      Navigraph OAuth client ID for SimBrief login
#   OPENEFB_BACKEND_NAVIGRAPH_CLIENT_SECRET  Navigraph OAuth client secret for SimBrief login

$ErrorActionPreference = 'Stop'

$scriptDir = Split-Path $PSScriptRoot -Parent

# ---------------------------------------------------------------------------
# Configuration (read from environment, with sensible defaults)
# ---------------------------------------------------------------------------
$bindAddress = $env:OPENEFB_BACKEND_BIND -replace '^"|"$' -replace "^'|'$"
if (-not $bindAddress) {
    $bindAddress = "127.0.0.1:9877"
}

$databasePath = $env:OPENEFB_BACKEND_DATABASE -replace '^"|"$' -replace "^'|'$"
if (-not $databasePath) {
    $databasePath = Join-Path $env:LOCALAPPDATA "OpenEFB/openefb-backend.sqlite"
}

$operatorCredential = $env:OPENEFB_BACKEND_OPERATOR_CREDENTIAL -replace '^"|"$' -replace "^'|'$"
if (-not $operatorCredential) {
    $operatorCredential = Join-Path $env:LOCALAPPDATA "OpenEFB/operator-credential.json"
}

$validateUrl = $env:OPENEFB_BACKEND_VALIDATE_URL -replace '^"|"$' -replace "^'|'$"
if (-not $validateUrl) {
    $validateUrl = "https://api2.efbx.io/auth/validate.php"
}

$refreshUrl = $env:OPENEFB_BACKEND_REFRESH_URL -replace '^"|"$' -replace "^'|'$"
if (-not $refreshUrl) {
    $refreshUrl = "https://api2.efbx.io/auth/refreshTokens.php"
}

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

# Ensure the database directory exists
$dbDir = Split-Path $databasePath -Parent
if (-not (Test-Path $dbDir)) {
    New-Item -ItemType Directory -Path $dbDir -Force | Out-Null
}

# Ensure the credential directory exists
$credDir = Split-Path $operatorCredential -Parent
if (-not (Test-Path $credDir)) {
    New-Item -ItemType Directory -Path $credDir -Force | Out-Null
}

# ---------------------------------------------------------------------------
# Start
# ---------------------------------------------------------------------------

Write-Host "Starting openefb-backend..." -ForegroundColor Cyan
Write-Host "  Bind address:     $bindAddress"
Write-Host "  Database:         $databasePath"
Write-Host "  Operator credential: $operatorCredential"
Write-Host "  Validate URL:     $validateUrl"
Write-Host "  Refresh URL:      $refreshUrl"
Write-Host ""

$env:OPENEFB_BACKEND_BIND = $bindAddress
$env:OPENEFB_BACKEND_DATABASE = $databasePath
$env:OPENEFB_BACKEND_OPERATOR_CREDENTIAL = $operatorCredential
$env:OPENEFB_BACKEND_VALIDATE_URL = $validateUrl
$env:OPENEFB_BACKEND_REFRESH_URL = $refreshUrl

cargo run -p openefb-backend
