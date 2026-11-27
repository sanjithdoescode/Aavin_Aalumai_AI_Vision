@echo off
setlocal
title Aavin Dairy Vision AI - Web Dashboard Server
echo ===============================================================================
echo        AAVIN MILK VISION AI - QUALITY CONTROL AND CRATE MONITOR SERVER
echo ===============================================================================
echo.
echo Server URLs:
echo   - Localhost Dashboard:  http://localhost:5000
echo   - Overhead Kiosk View:  http://localhost:5000/monitor
echo.
echo Starting Flask web server with RF-DETR Vision AI...
echo Opening browser to http://localhost:5000...
echo.

start "" "http://localhost:5000"

"D:\Aavin-RFDETR\.venv\Scripts\python.exe" "D:\Aavin-RFDETR\web_dashboard\app.py"

pause
