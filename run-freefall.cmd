@echo off
setlocal
set "ROOT=%~dp0"
set "APP=%ROOT%clients\target\release\freefall-app.exe"

if exist "%ROOT%.venv\Scripts\python.exe" (
    set "FREEFALL_PYTHON=%ROOT%.venv\Scripts\python.exe"
)

rem Close any stale/old freefall-app.exe so the new UI always launches instead of focusing an old tray instance.
taskkill /IM freefall-app.exe /F >nul 2>&1

if not exist "%APP%" (
    echo Building Freefall for Windows...
    cargo build --manifest-path "%ROOT%clients\Cargo.toml" -p freefall-windows --bin freefall-app --release
    if errorlevel 1 (
        echo Build failed.
        pause
        exit /b 1
    )
)

start "" "%APP%"
exit /b 0
