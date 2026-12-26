# Lightweight always-on interactive prompt for A.R.G.U.S. (low-RAM mode)
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

if (Test-Path ".env") {
    Get-Content ".env" | ForEach-Object {
        if ($_ -match '^([^#=]+)=(.*)$') {
            [System.Environment]::SetEnvironmentVariable($matches[1].Trim(), $matches[2].Trim(), 'Process')
        }
    }
}

$py = Join-Path $PSScriptRoot ".venv\Scripts\python.exe"
if (-not (Test-Path $py)) {
    Write-Error "Virtual environment not found at $py"
    exit 1
}

Write-Host "A.R.G.U.S. Interactive Mode (OpenRouter + local safety gate, 1 fps, live)" -ForegroundColor Cyan
Write-Host "Type a command and press Enter. Type 'exit' or 'quit' to stop. Press Esc twice during an action to abort." -ForegroundColor DarkGray

while ($true) {
    $prompt = Read-Host "`nA.R.G.U.S.>"
    if ([string]::IsNullOrWhiteSpace($prompt)) { continue }
    if ($prompt -in @("exit", "quit", "q")) { break }

    & $py -m freefall.cli run `
        --provider openrouter:anthropic/claude-haiku-5.5 `
        --decider local `
        --live `
        --yes-live `
        --no-confirm `
        --max-turns 4 `
        --fps 1 `
        --text $prompt
}
