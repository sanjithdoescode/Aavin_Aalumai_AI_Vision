@echo off
setlocal
cd /d "%~dp0"
title Aavin Dairy Vision AI - Production System
color 0B

echo ===============================================================================
echo        AAVIN MILK VISION AI - QUALITY CONTROL AND CRATE MONITOR SERVER
echo ===============================================================================
echo.
echo Server URLs:
echo   - Localhost Dashboard:  http://localhost:5000
echo   - Overhead Kiosk View:  http://localhost:5000/monitor
echo.

if not exist ".venv\Scripts\python.exe" (
    color 0E
    echo [.venv not found!]
    echo Please run "install_dependencies.bat" first to set up the environment.
    echo.
    pause
    exit /b 1
)

echo Starting Flask web server with Vision AI...
echo Opening browser to http://localhost:5000...
echo.

start "" "http://localhost:5000"

.venv\Scripts\python.exe -u web_dashboard\app.py

pause
