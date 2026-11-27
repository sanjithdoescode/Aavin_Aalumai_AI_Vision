@echo off
setlocal
title Aavin Live Webcam Packet Inspector
echo ===============================================================================
echo        AAVIN MILK PACKET AND CRATE INSPECTION - LIVE WEBCAM TEST
echo ===============================================================================
echo.
echo Detected Cameras on this PC:
echo   - Camera 0 (640x480 standard webcam)
echo   - Camera 1 (1280x720 HD external webcam)
echo.
echo Select Mode to Run:
echo   [1] Fast RTX 5060 Ti GPU FP16 Mode - 60 FPS [RECOMMENDED]
echo   [2] Standalone ONNX Mode (NVIDIA GPU CUDA Acceleration Active)
echo.
set /p MODE="Enter choice [1 or 2, default is 1]: "
if "%MODE%"=="" set MODE=1

echo.
echo Interactive Keyboard Controls in the Camera Window:
echo   [q] or [ESC] : Quit inspection
echo   [s]          : Save snapshot to inspection_results and log to CSV
echo   [c]          : Toggle between Camera 0 and Camera 1
echo   [+] or [-]   : Adjust detection confidence threshold live [0.10 to 0.95]
echo.

if "%MODE%"=="2" goto RUN_ONNX
goto RUN_GPU

:RUN_ONNX
echo Starting Standalone ONNX Mode on Camera 0 (7-Class Final Model)...
echo ===============================================================================
set ONNX_FILE=D:\Aavin-RFDETR\AAVIN_TRAINED_MODEL_CORE\model\rfdetr-nano-544.onnx
if not exist "%ONNX_FILE%" set ONNX_FILE=D:\Aavin-RFDETR\runs\rfdetr_nano_v2\exported_onnx\rfdetr-nano-544.onnx
"D:\Aavin-RFDETR\.venv\Scripts\python.exe" "D:\Aavin-RFDETR\aavin_deployment_package\aavin_inspector.py" --model "%ONNX_FILE%" --source 0 --output-dir "D:\Aavin-RFDETR\aavin_deployment_package\inspection_results" --conf 0.40
goto DONE

:RUN_GPU
echo Starting RTX 5060 Ti GPU FP16 Mode on Camera 0 (7-Class Final Model)...
echo ===============================================================================
set PTH_FILE=D:\Aavin-RFDETR\AAVIN_TRAINED_MODEL_CORE\model\checkpoint_best_total.pth
if not exist "%PTH_FILE%" set PTH_FILE=D:\Aavin-RFDETR\runs\rfdetr_nano_v2\checkpoint_best_total.pth
if not exist "%PTH_FILE%" set PTH_FILE=D:\Aavin-RFDETR\runs\rfdetr_nano_v2\checkpoint_best_ema.pth
"D:\Aavin-RFDETR\.venv\Scripts\python.exe" "D:\Aavin-RFDETR\aavin_deployment_package\aavin_inspector.py" --model "%PTH_FILE%" --source 0 --output-dir "D:\Aavin-RFDETR\aavin_deployment_package\inspection_results" --conf 0.40
goto DONE

:DONE
echo.
echo Inspection finished.
pause
