@echo off
setlocal
cd /d "%~dp0.."

echo [ClipIsland] Building native Windows x64 release locally...
cargo build --release -p clipisland-app
if errorlevel 1 (
    echo Build failed! Make sure Rust is installed (https://rustup.rs).
    pause
    exit /b 1
)

echo [ClipIsland] Restarting clipisland.exe...
taskkill /F /IM clipisland.exe >nul 2>&1
timeout /t 1 /nobreak >nul
if not exist "portable-run" mkdir "portable-run"
copy /Y "target\release\clipisland.exe" "portable-run\clipisland.exe" >nul
start "" "portable-run\clipisland.exe" --portable
echo [ClipIsland] Running from portable-run\clipisland.exe!
