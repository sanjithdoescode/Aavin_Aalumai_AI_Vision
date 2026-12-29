#!/usr/bin/env bash
set -euo pipefail

# Unified release-readiness verification and evidence generator.
# Runs the software gates (and optionally GPU/NVDEC hardware gates) and writes
# a structured JSON evidence manifest outside the repository working tree.

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

WITH_GPU=false
STRICT_GIT=false
RUN_PYTHON=true
RUN_RUST=true
RUN_FRONTEND=true
RUN_OPS=true
OUTPUT_PATH=""

usage() {
  cat <<'EOF'
Usage: scripts/verify_release_readiness.sh [OPTIONS]

Options:
  --with-gpu       Also run CUDA, NVDEC, RTSP, 5MP soak, and aavin-bench --strict
  --strict-git     Fail if the git working tree has uncommitted/untracked changes
  --skip-python    Skip Python ruff, compileall, and pytest checks
  --skip-rust      Skip Rust clippy and CPU workspace tests
  --skip-frontend  Skip frontend npm build and vitest
  --skip-ops       Skip shellcheck and metadata JSON/YAML checks
  --output PATH    Write JSON evidence manifest to PATH (default: /tmp/aavin-release-evidence-<sha>.json)
  -h, --help       Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --with-gpu) WITH_GPU=true; shift ;;
    --strict-git) STRICT_GIT=true; shift ;;
    --skip-python) RUN_PYTHON=false; shift ;;
    --skip-rust) RUN_RUST=false; shift ;;
    --skip-frontend) RUN_FRONTEND=false; shift ;;
    --skip-ops) RUN_OPS=false; shift ;;
    --output)
      [[ $# -ge 2 ]] || { echo "Missing value for --output" >&2; exit 2; }
      OUTPUT_PATH="$2"
      shift 2
      ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done

GIT_SHA="$(git rev-parse HEAD)"
GIT_SHORT="$(git rev-parse --short HEAD)"
GIT_BRANCH="$(git rev-parse --abbrev-ref HEAD)"
GIT_TAG="$(git describe --tags --exact-match 2>/dev/null || echo "")"
if [[ -n "$(git status --porcelain)" ]]; then
  GIT_DIRTY=true
else
  GIT_DIRTY=false
fi

if [[ "$STRICT_GIT" == true && "$GIT_DIRTY" == true ]]; then
  echo "ERROR: git working tree is dirty (--strict-git enabled)." >&2
  git status --short >&2
  exit 1
fi

if [[ -z "$OUTPUT_PATH" ]]; then
  OUTPUT_PATH="/tmp/aavin-release-evidence-${GIT_SHORT}.json"
fi

RESULTS_TSV="$(mktemp /tmp/aavin-release-checks.XXXXXX)"
trap 'rm -f "$RESULTS_TSV"' EXIT

OVERALL_STATUS="pass"

record_check() {
  local name="$1"
  local status="$2"
  local duration="$3"
  printf '%s\t%s\t%s\n' "$name" "$status" "$duration" >> "$RESULTS_TSV"
}

run_step() {
  local name="$1"
  shift
  local start_ts end_ts duration
  echo "=== [verify] $name ==="
  start_ts="$(date +%s)"
  if "$@"; then
    end_ts="$(date +%s)"
    duration=$((end_ts - start_ts))
    record_check "$name" "pass" "$duration"
    echo "=== [PASS] $name (${duration}s) ==="
  else
    end_ts="$(date +%s)"
    duration=$((end_ts - start_ts))
    record_check "$name" "fail" "$duration"
    OVERALL_STATUS="fail"
    echo "=== [FAIL] $name (${duration}s) ===" >&2
  fi
}

# Resolve Python interpreter (prefer .venv_linux, then venv, then python3)
PYTHON_BIN="python3"
RUFF_BIN="ruff"
if [[ -x "$ROOT_DIR/.venv_linux/bin/python" ]]; then
  PYTHON_BIN="$ROOT_DIR/.venv_linux/bin/python"
  if [[ -x "$ROOT_DIR/.venv_linux/bin/ruff" ]]; then
    RUFF_BIN="$ROOT_DIR/.venv_linux/bin/ruff"
  fi
elif [[ -x "$ROOT_DIR/venv/bin/python" ]]; then
  PYTHON_BIN="$ROOT_DIR/venv/bin/python"
  if [[ -x "$ROOT_DIR/venv/bin/ruff" ]]; then
    RUFF_BIN="$ROOT_DIR/venv/bin/ruff"
  fi
fi

# Export CUDA / cuDNN / TensorRT / ONNX Runtime library paths from the active venv when present
SITE_PKGS="$("$PYTHON_BIN" -c 'import site; print(site.getsitepackages()[0])' 2>/dev/null || true)"
if [[ -n "$SITE_PKGS" && -d "$SITE_PKGS" ]]; then
  LD_LIBS="$SITE_PKGS/nvidia/cu13/lib:$SITE_PKGS/nvidia/cudnn/lib:$SITE_PKGS/tensorrt_libs:$SITE_PKGS/onnxruntime/capi:$SITE_PKGS/nvidia/cusparselt/lib:$SITE_PKGS/nvidia/nccl/lib:/usr/lib/x86_64-linux-gnu"
  export LD_LIBRARY_PATH="$LD_LIBS:${LD_LIBRARY_PATH:-}"
fi

if [[ "$RUN_PYTHON" == true ]]; then
  run_step "python_ruff" "$RUFF_BIN" check --select E9,F63,F7,F82,B023 \
    web_dashboard/*.py tests/*.py scripts/*.py
  run_step "python_compileall" "$PYTHON_BIN" -m compileall -q \
    web_dashboard scripts tests
  run_step "python_pytest" "$PYTHON_BIN" -m pytest -q tests/
else
  record_check "python_ruff" "skipped" "0"
  record_check "python_compileall" "skipped" "0"
  record_check "python_pytest" "skipped" "0"
fi

ensure_frontend_dist() {
  local frontend_dir="$ROOT_DIR/web_dashboard/frontend"
  local dist_dir="$frontend_dir/dist"
  local needs_build=0

  if [[ ! -f "$dist_dir/index.html" || ! -f "$dist_dir/monitor.html" ]]; then
    needs_build=1
  else
    local watch_paths=()
    local candidate
    for candidate in \
      "$frontend_dir/src" \
      "$frontend_dir/index.html" \
      "$frontend_dir/monitor.html" \
      "$frontend_dir/package.json" \
      "$frontend_dir/package-lock.json" \
      "$frontend_dir/vite.config.ts" \
      "$frontend_dir/tsconfig.json"; do
      if [[ -e "$candidate" ]]; then
        watch_paths+=("$candidate")
      fi
    done
    if [[ ${#watch_paths[@]} -gt 0 ]] && [[ -n "$(find "${watch_paths[@]}" -type f \( -newer "$dist_dir/index.html" -o -newer "$dist_dir/monitor.html" \) -print -quit 2>/dev/null)" ]]; then
      needs_build=1
    fi
  fi

  if [[ "$needs_build" -eq 1 ]]; then
    if ! command -v npm >/dev/null 2>&1; then
      echo "ERROR: web_dashboard/frontend/dist is missing or stale and npm is unavailable." >&2
      return 1
    fi
    if [[ ! -d "$frontend_dir/node_modules" ]]; then
      npm --prefix "$frontend_dir" ci
    fi
    npm --prefix "$frontend_dir" run build
  fi
}

if [[ "$RUN_RUST" == true ]]; then
  run_step "frontend_dist_sync" ensure_frontend_dist
  run_step "rust_clippy" cargo clippy --manifest-path rust_backend/Cargo.toml \
    --workspace --all-targets --locked -- -D warnings
  run_step "rust_core_track_store_server_tests" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked \
    -p aavin-core -p aavin-track -p aavin-store -p aavin-server --all-targets
  run_step "rust_infer_lib_tests" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked -p aavin-infer --lib
  run_step "rust_infer_audit_cpu_tests" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked -p aavin-infer --test audit_remediation -- \
    --skip m5_invalid_cached_ptx_recovers_via_atomic_recompile_and_reuses_valid_cache
  run_step "rust_video_lib_tests" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked -p aavin-video --lib
  run_step "rust_video_cpu_tests" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked -p aavin-video --test video_tests -- \
    --skip diagnostics_masking_parsing_and_ring_bound \
    --skip rtsp_reconnect_and_watchdog_stress \
    --skip video_file_5mp_nvdec_multi_loop_soak
else
  record_check "rust_clippy" "skipped" "0"
  record_check "rust_core_track_store_server_tests" "skipped" "0"
  record_check "rust_infer_lib_tests" "skipped" "0"
  record_check "rust_infer_audit_cpu_tests" "skipped" "0"
  record_check "rust_video_lib_tests" "skipped" "0"
  record_check "rust_video_cpu_tests" "skipped" "0"
fi

if [[ "$RUN_FRONTEND" == true ]]; then
  run_step "frontend_build" npm --prefix web_dashboard/frontend run build
  run_step "frontend_test" npm --prefix web_dashboard/frontend test
else
  record_check "frontend_build" "skipped" "0"
  record_check "frontend_test" "skipped" "0"
fi

run_ops_checks() {
  shopt -s nullglob
  local scripts=(*.sh scripts/*.sh)
  local f
  for f in "${scripts[@]}"; do
    bash -n "$f"
  done
  if command -v shellcheck >/dev/null 2>&1; then
    shellcheck -S error "${scripts[@]}"
  else
    echo "WARNING: shellcheck not installed; syntax-checked only" >&2
  fi
  "$PYTHON_BIN" -c '
import glob, json, pathlib
for p in sorted(glob.glob("rust_backend/fixtures/*.json") + [
    "AAVIN_TRAINED_MODEL_CORE/metadata/model_metadata.json",
    "web_dashboard/frontend/package.json",
    "web_dashboard/frontend/tsconfig.json",
    "web_dashboard/frontend/components.json",
]):
    json.loads(pathlib.Path(p).read_text(encoding="utf-8"))
'
}

if [[ "$RUN_OPS" == true ]]; then
  run_step "ops_shell_and_json" run_ops_checks
else
  record_check "ops_shell_and_json" "skipped" "0"
fi

if [[ "$WITH_GPU" == true ]]; then
  run_step "gpu_infer_kernel_parity" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked -p aavin-infer --test kernel_parity
  run_step "gpu_infer_ptx_recovery" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked -p aavin-infer --test audit_remediation \
    m5_invalid_cached_ptx_recovers_via_atomic_recompile_and_reuses_valid_cache
  run_step "gpu_video_diagnostics" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked -p aavin-video --test video_tests \
    diagnostics_masking_parsing_and_ring_bound
  run_step "gpu_video_rtsp_watchdog" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked -p aavin-video --test video_tests \
    rtsp_reconnect_and_watchdog_stress
  run_step "gpu_video_5mp_nvdec_soak" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked -p aavin-video --test video_tests \
    video_file_5mp_nvdec_multi_loop_soak
  run_step "gpu_bench_strict_seq" cargo run \
    --manifest-path rust_backend/Cargo.toml --release --locked -p aavin-bench -- \
    all --strict --no-batched-tta
  run_step "gpu_bench_strict_batched" cargo run \
    --manifest-path rust_backend/Cargo.toml --release --locked -p aavin-bench -- \
    all --strict --batched-tta
else
  record_check "gpu_infer_kernel_parity" "skipped" "0"
  record_check "gpu_infer_ptx_recovery" "skipped" "0"
  record_check "gpu_video_diagnostics" "skipped" "0"
  record_check "gpu_video_rtsp_watchdog" "skipped" "0"
  record_check "gpu_video_5mp_nvdec_soak" "skipped" "0"
  record_check "gpu_bench_strict_seq" "skipped" "0"
  record_check "gpu_bench_strict_batched" "skipped" "0"
fi

# Generate structured JSON evidence manifest
"$PYTHON_BIN" - "$RESULTS_TSV" "$OUTPUT_PATH" \
  "$GIT_SHA" "$GIT_BRANCH" "$GIT_TAG" "$GIT_DIRTY" "$WITH_GPU" "$OVERALL_STATUS" <<'PY'
import datetime
import hashlib
import json
import pathlib
import sys

results_tsv, output_path, git_sha, git_branch, git_tag, git_dirty, with_gpu, overall = sys.argv[1:9]

def sha256_file(path: pathlib.Path) -> str | None:
    if not path.is_file():
        return None
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()

model_candidates = [
    pathlib.Path("AAVIN_TRAINED_MODEL_CORE/model/rfdetr-nano-544.onnx"),
    pathlib.Path("model/rfdetr-nano-544.onnx"),
]
model_path = next((p for p in model_candidates if p.is_file()), None)

checks = []
for line in pathlib.Path(results_tsv).read_text(encoding="utf-8").splitlines():
    if not line.strip():
        continue
    name, status, duration = line.split("\t")
    checks.append({
        "name": name,
        "status": status,
        "duration_seconds": int(duration),
    })

manifest = {
    "timestamp_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
    "git": {
        "commit": git_sha,
        "branch": git_branch,
        "tag": git_tag or None,
        "dirty": git_dirty == "true",
    },
    "with_gpu": with_gpu == "true",
    "overall_status": overall,
    "artifacts": {
        "onnx_model_path": str(model_path) if model_path else None,
        "onnx_model_sha256": sha256_file(model_path) if model_path else None,
        "cargo_lock_sha256": sha256_file(pathlib.Path("rust_backend/Cargo.lock")),
        "frontend_lock_sha256": sha256_file(pathlib.Path("web_dashboard/frontend/package-lock.json")),
        "requirements_sha256": sha256_file(pathlib.Path("requirements.txt")),
        "requirements_dev_sha256": sha256_file(pathlib.Path("requirements-dev.txt")),
    },
    "checks": checks,
}

out = pathlib.Path(output_path)
out.parent.mkdir(parents=True, exist_ok=True)
out.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
print(f"Release evidence written to: {out}")
PY

if [[ "$OVERALL_STATUS" != "pass" ]]; then
  echo "Release readiness check FAILED. See $OUTPUT_PATH for details." >&2
  exit 1
fi
echo "Release readiness check PASSED. Evidence: $OUTPUT_PATH"
