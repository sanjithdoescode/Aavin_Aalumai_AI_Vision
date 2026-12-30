@echo off
setlocal
powershell.exe -NoProfile -File "%~dp0launch_webcam_test.ps1"
set "STATUS=%ERRORLEVEL%"
if not "%STATUS%"=="0" echo Inspection failed with exit code %STATUS%.
pause
exit /b %STATUS%
