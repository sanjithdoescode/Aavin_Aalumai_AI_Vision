# Both Windows entry points use this model search order.
$ErrorActionPreference = "Stop"
$python = Join-Path $PSScriptRoot ".venv\Scripts\python.exe"
$script = Join-Path $PSScriptRoot "scripts\aavin_inspector.py"
if (!(Test-Path -LiteralPath $python -PathType Leaf) -or !(Test-Path -LiteralPath $script -PathType Leaf)) {
    Write-Error "Missing .venv interpreter or inspector. Follow the Windows setup instructions."
    exit 1
}
$pth = @(
    "AAVIN_TRAINED_MODEL_CORE\model\checkpoint_best_total.pth"
    "runs\rfdetr_nano_v2\checkpoint_best_total.pth"
    "runs\rfdetr_nano_v2\checkpoint_best_ema.pth"
)
$onnx = @(
    "AAVIN_TRAINED_MODEL_CORE\model\rfdetr-nano-544.onnx"
    "model\rfdetr-nano-544.onnx"
    "runs\rfdetr_nano_v2\exported_onnx\rfdetr-nano-544.onnx"
)
$choice = Read-Host "Choose model [Enter for automatic, 1 for PyTorch, 2 for ONNX]"
switch ($choice) {
    "" { $candidates = $pth + $onnx }
    "1" { $candidates = $pth }
    "2" { $candidates = $onnx }
    default { Write-Error "Unknown model selection"; exit 2 }
}
$model = $candidates | ForEach-Object { Join-Path $PSScriptRoot $_ } |
    Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
if (!$model) { Write-Error "No matching model. Download the published weights first."; exit 1 }
$camera = Read-Host "Camera index [default 0]"
if (!$camera) { $camera = "0" }
if ($camera -notmatch '^[0-9]+$') { Write-Error "Expected a numeric camera index"; exit 2 }
Write-Host "Press q to quit, s to save or c to switch cameras."
& $python $script --model $model --source $camera --output-dir (Join-Path $PSScriptRoot "inspection_results") --conf 0.40
exit $LASTEXITCODE
