@echo off
echo ============================================================
echo   Aavin Milk Packet Crate Inspector - Standalone Edge Demo
echo ============================================================
echo.

python --version >nul 2>&1
if errorlevel 1 (
    echo [ERROR] Python is not found in PATH!
    echo Please install Python 3.9 - 3.12 and check "Add Python to PATH".
    pause
    exit /b 1
)

echo [1/2] Checking dependencies...
python -c "import onnxruntime, cv2, numpy, PIL" >nul 2>&1
if errorlevel 1 (
    echo Dependencies missing. Installing from requirements.txt...
    pip install -r requirements.txt
)

echo [2/2] Running Aavin Crate Inspector on test samples...
python aavin_inspector.py --model rfdetr-nano-544.onnx --source test_samples --output-dir inspection_results --conf 0.40

echo.
echo ============================================================
echo Inspection Complete!
echo Annotated images & CSV audit log are in 'inspection_results'
echo ============================================================
pause
