@echo off
setlocal enabledelayedexpansion
title Aavin Vision AI - One-Click Environment Setup
color 0B

echo ===============================================================================
echo        TAMIL NADU GOVT — AAVIN VISION AI PRODUCTION INSTALLER
echo ===============================================================================
echo.
echo Checking for Python on this system...

where python >nul 2>&1
if %errorlevel% neq 0 (
    color 0C
    echo [ERROR] Python was not found on your system!
    echo Please install Python 3.11 or 3.12 from https://www.python.org/downloads/
    echo IMPORTANT: Make sure to check the box "Add python.exe to PATH" during install.
    echo.
    pause
    exit /b 1
)

python --version
echo [OK] Python is available.
echo.

cd /d "%~dp0"

echo -------------------------------------------------------------------------------
echo Step 1/2: Creating isolated virtual environment (.venv)...
echo -------------------------------------------------------------------------------
if not exist ".venv\Scripts\python.exe" (
    python -m venv .venv
    if %errorlevel% neq 0 (
        color 0C
        echo [ERROR] Failed to create .venv virtual environment.
        pause
        exit /b 1
    )
    echo [OK] Virtual environment created.
) else (
    echo [OK] Virtual environment already exists.
)

echo.
echo -------------------------------------------------------------------------------
echo Step 2/2: Choose Hardware Deployment Mode
echo -------------------------------------------------------------------------------
echo.
echo   [1] NVIDIA GPU PC (RTX / GTX graphics card) - High-speed CUDA FP16 (60 FPS)
echo   [2] Standard PC / Office Laptop (CPU / Any PC) - Lightweight ONNX Mode
echo.
set /p MODE="Select mode [1 or 2, default is 1]: "

if "%MODE%"=="" set MODE=1

echo.
echo Upgrading pip...
.venv\Scripts\python.exe -m pip install --upgrade pip

if "%MODE%"=="1" (
    echo Installing PyTorch with CUDA 12.4 support...
    .venv\Scripts\python.exe -m pip install torch torchvision --index-url https://download.pytorch.org/whl/cu124
    echo Installing Vision Dashboard requirements and RF-DETR...
    .venv\Scripts\python.exe -m pip install -r requirements.txt rfdetr
) else (
    echo Installing lightweight CPU requirements (ONNX Runtime)...
    .venv\Scripts\python.exe -m pip install -r requirements.txt
)

if %errorlevel% neq 0 (
    color 0C
    echo.
    echo [WARNING] Some dependencies encountered an issue. Review output above.
    pause
    exit /b 1
)

color 0A
echo.
echo ===============================================================================
echo [SUCCESS] Aavin Vision AI Environment is Ready!
echo ===============================================================================
echo.
echo You can now double-click "launch_dashboard.bat" to start the dashboard!
echo.
pause
