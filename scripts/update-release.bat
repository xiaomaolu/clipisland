@echo off
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0update-release.ps1"
if errorlevel 1 (
    echo.
    echo Update failed. Press any key to close...
    pause >nul
)
