# Aavin Milk Packet & Crate Inspection - Live Webcam PowerShell Launcher
Write-Host "===============================================================================" -ForegroundColor Cyan
Write-Host "       AAVIN MILK PACKET AND CRATE INSPECTION - LIVE WEBCAM TEST" -ForegroundColor Cyan
Write-Host "===============================================================================" -ForegroundColor Cyan
Write-Host ""
Write-Host "Detected Cameras on this PC:" -ForegroundColor Yellow
Write-Host "  - Camera 0 (640x480 standard webcam)"
Write-Host "  - Camera 1 (1280x720 HD external webcam)"
Write-Host ""
Write-Host "Select Mode to Run:"
Write-Host "  [1] Fast RTX 5060 Ti GPU FP16 Mode - 60 FPS [RECOMMENDED]" -ForegroundColor Green
Write-Host "  [2] Standalone ONNX Mode (NVIDIA GPU CUDA Acceleration Active)" -ForegroundColor Cyan
Write-Host ""
$choice = Read-Host "Enter choice [1 or 2, default is 1]"
if ([string]::IsNullOrWhiteSpace($choice)) { $choice = "1" }

Write-Host ""
Write-Host "Interactive Keyboard Controls in the Camera Window:" -ForegroundColor Yellow
Write-Host "  [q] or [ESC] : Quit inspection"
Write-Host "  [s]          : Save snapshot to inspection_results and log to CSV"
Write-Host "  [c]          : Toggle between Camera 0 and Camera 1"
Write-Host "  [+] or [-]   : Adjust detection confidence threshold live (0.10 to 0.95)"
Write-Host ""

$pythonExe = "D:\Aavin-RFDETR\.venv\Scripts\python.exe"
$scriptPath = "D:\Aavin-RFDETR\aavin_deployment_package\aavin_inspector.py"
$outputDir = "D:\Aavin-RFDETR\aavin_deployment_package\inspection_results"

if ($choice -eq "2") {
    $modelPath = "D:\Aavin-RFDETR\aavin_deployment_package\rfdetr-nano-544.onnx"
    Write-Host "Starting Standalone ONNX Mode on Camera 0..." -ForegroundColor Cyan
} else {
    $modelPath = "D:\Aavin-RFDETR\runs\rfdetr_nano_v1\checkpoint_best_total.pth"
    Write-Host "Starting RTX 5060 Ti GPU FP16 Mode on Camera 0..." -ForegroundColor Green
}

Write-Host "===============================================================================" -ForegroundColor Cyan
& $pythonExe $scriptPath --model $modelPath --source 0 --output-dir $outputDir --conf 0.40
