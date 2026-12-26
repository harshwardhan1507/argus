# Persistent, low-RAM, fast voice-only terminal mode for A.R.G.U.S.
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

$py = Join-Path $PSScriptRoot ".venv\Scripts\python.exe"
if (-not (Test-Path $py)) {
    Write-Error "Virtual environment not found at $py"
    exit 1
}

& $py (Join-Path $PSScriptRoot "argus_voice_fast.py")
