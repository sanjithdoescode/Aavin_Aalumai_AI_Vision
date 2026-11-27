# Aavin Dairy Vision AI - PowerShell Launcher (from web_dashboard)
Write-Host "===============================================================================" -ForegroundColor Cyan
Write-Host "       AAVIN MILK VISION AI - QUALITY CONTROL AND CRATE MONITOR SERVER" -ForegroundColor Cyan
Write-Host "===============================================================================" -ForegroundColor Cyan
Write-Host ""
Write-Host "Server URLs:" -ForegroundColor Yellow
Write-Host "  - Localhost Dashboard:  http://localhost:5000" -ForegroundColor Green
Write-Host "  - Overhead Kiosk View:  http://localhost:5000/monitor" -ForegroundColor Green
Write-Host ""
Write-Host "Starting Flask web server with RF-DETR Vision AI..." -ForegroundColor Yellow

Start-Process "http://localhost:5000"

$pythonExe = "D:\Aavin-RFDETR\.venv\Scripts\python.exe"
$appPath = Join-Path $PSScriptRoot "app.py"

& $pythonExe $appPath
