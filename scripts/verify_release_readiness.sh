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
  --with-gpu       Also verify storage latency, CUDA, NVDEC, RTSP, 5MP soak, and aavin-bench --strict
  --strict-git     Fail if the git working tree has uncommitted/untracked changes
  --skip-python    Skip Python ruff, compileall, and pytest checks
  --skip-rust      Skip Rust clippy and CPU workspace tests
  --skip-frontend  Skip frontend npm build and vitest
  --skip-ops       Skip shellcheck, permission, and metadata JSON/YAML checks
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

EVIDENCE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/aavin-release-checks.XXXXXX")"
RESULTS_TSV="$EVIDENCE_DIR/checks"
: > "$RESULTS_TSV"
FRONTEND_META_JSON="$EVIDENCE_DIR/frontend.json"
STAGED_FE_DIR=""
trap 'rm -rf "$EVIDENCE_DIR"; if [[ -n "$STAGED_FE_DIR" ]]; then rm -rf "$STAGED_FE_DIR"; fi' EXIT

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
  local start_ts end_ts duration rc=0
  echo "=== [verify] $name ==="
  start_ts="$(date +%s)"
  # Never invoke "$@" inside `if ...; then`: bash suppresses `set -e` inside
  # `if` conditions across function calls. Run inside an explicit `set -euo pipefail` subshell.
  set +e
  (
    set -euo pipefail
    "$@"
  )
  rc=$?
  set -e
  end_ts="$(date +%s)"
  duration=$((end_ts - start_ts))
  if [[ "$rc" -eq 0 ]]; then
    record_check "$name" "pass" "$duration"
    echo "=== [PASS] $name (${duration}s) ==="
  else
    record_check "$name" "fail" "$duration"
    OVERALL_STATUS="fail"
    echo "=== [FAIL] $name (${duration}s) ===" >&2
  fi
}

# Resolve Python interpreter (prefer .venv_linux, .venv_ci, venv, active virtualenv, then PATH python3)
PYTHON_BIN="$(command -v python3 || echo python3)"
RUFF_BIN="$(command -v ruff || echo ruff)"
for venv_dir in "$ROOT_DIR/.venv_linux" "$ROOT_DIR/.venv_ci" "$ROOT_DIR/venv" "${VIRTUAL_ENV:-}"; do
  if [[ -n "$venv_dir" && -x "$venv_dir/bin/python" ]]; then
    PYTHON_BIN="$venv_dir/bin/python"
    if [[ -x "$venv_dir/bin/ruff" ]]; then
      RUFF_BIN="$venv_dir/bin/ruff"
    fi
    break
  fi
done

# Export CUDA / cuDNN / TensorRT / ONNX Runtime library paths from the active venv when present
SITE_PKGS="$("$PYTHON_BIN" -c 'import site; print(site.getsitepackages()[0])' 2>/dev/null || true)"
if [[ -n "$SITE_PKGS" && -d "$SITE_PKGS" ]]; then
  LD_LIBS="$SITE_PKGS/nvidia/cu13/lib:$SITE_PKGS/nvidia/cudnn/lib:$SITE_PKGS/tensorrt_libs:$SITE_PKGS/onnxruntime/capi:$SITE_PKGS/nvidia/cusparselt/lib:$SITE_PKGS/nvidia/nccl/lib:/usr/lib/x86_64-linux-gnu"
  export LD_LIBRARY_PATH="$LD_LIBS:${LD_LIBRARY_PATH:-}"
fi

# Mirror EngineConfig::resolve_for_root precedence for models, batched TTA, and execution mode.
PRIMARY_ONNX="${AAVIN_MODEL_PATH:-$ROOT_DIR/model/rfdetr-nano-544.onnx}"
DYN_ONNX="${AAVIN_DYN_PASS2_ONNX:-$ROOT_DIR/model/dyn_test/rfdetr-nano-544-dyn.onnx}"

parse_bool_env() {
  local raw="${1:-}"
  case "${raw,,}" in
    1|true|yes|on) echo "true" ;;
    0|false|no|off) echo "false" ;;
    *) echo "" ;;
  esac
}

BATCHED_TTA_PARSED="$(parse_bool_env "${AAVIN_BATCHED_TTA:-}")"
if [[ -n "$BATCHED_TTA_PARSED" ]]; then
  BATCHED_TTA_ACTIVE="$BATCHED_TTA_PARSED"
elif [[ -f "$DYN_ONNX" ]]; then
  BATCHED_TTA_ACTIVE=true
else
  BATCHED_TTA_ACTIVE=false
fi

if [[ "$(parse_bool_env "${AAVIN_NO_INFER:-0}")" == "true" ]]; then
  EXECUTION_MODE="no_infer"
elif [[ "$WITH_GPU" == true ]]; then
  EXECUTION_MODE="gpu"
else
  EXECUTION_MODE="cpu_verify"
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

  # Never overwrite an already-present dist/ directory on a running host;
  # only bootstrap dist/ if missing so Rust integration tests can locate assets.
  if [[ ! -f "$dist_dir/index.html" || ! -f "$dist_dir/monitor.html" ]]; then
    if ! command -v npm >/dev/null 2>&1; then
      echo "ERROR: web_dashboard/frontend/dist is missing and npm is unavailable." >&2
      return 1
    fi
    if [[ ! -d "$frontend_dir/node_modules" ]]; then
      npm --prefix "$frontend_dir" ci
    fi
    npm --prefix "$frontend_dir" run build
  fi
}

if [[ "$RUN_RUST" == true ]]; then
  run_step "ffmpeg_preflight" ffmpeg -version
  run_step "frontend_dist_sync" ensure_frontend_dist
  run_step "rust_format" cargo fmt --manifest-path rust_backend/Cargo.toml --all --check
  run_step "rust_bench_tests" cargo test --manifest-path rust_backend/Cargo.toml --locked -p aavin-bench
  run_step "rust_clippy" cargo clippy --manifest-path rust_backend/Cargo.toml \
    --workspace --all-targets --locked -- -D warnings
  run_step "rust_core_track_store_server_tests" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked \
    -p aavin-core -p aavin-track -p aavin-store -p aavin-server --all-targets
  run_step "rust_infer_lib_tests" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked -p aavin-infer --lib
  run_step "rust_infer_audit_cpu_tests" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked -p aavin-infer --test audit_remediation
  run_step "rust_video_lib_tests" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked -p aavin-video --lib
  run_step "rust_video_cpu_tests" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked -p aavin-video --test video_tests -- \
    --skip diagnostics_masking_parsing_and_ring_bound \
    --skip rtsp_reconnect_and_watchdog_stress \
    --skip video_file_5mp_nvdec_multi_loop_soak
else
  record_check "ffmpeg_preflight" "skipped" "0"
  record_check "rust_format" "skipped" "0"
  record_check "rust_bench_tests" "skipped" "0"
  record_check "frontend_dist_sync" "skipped" "0"
  record_check "rust_clippy" "skipped" "0"
  record_check "rust_core_track_store_server_tests" "skipped" "0"
  record_check "rust_infer_lib_tests" "skipped" "0"
  record_check "rust_infer_audit_cpu_tests" "skipped" "0"
  record_check "rust_video_lib_tests" "skipped" "0"
  record_check "rust_video_cpu_tests" "skipped" "0"
fi

run_frontend_build_and_record() {
  local frontend_dir="$ROOT_DIR/web_dashboard/frontend"
  local dist_dir="$frontend_dir/dist"
  local target_dir="$frontend_dir"
  local mode="direct"

  if [[ -d "$dist_dir" ]]; then
    # Live deployment safety: never overwrite existing dist/; stage a clean copy instead.
    mode="staged"
    target_dir="$STAGED_FE_DIR"
    mkdir -p "$target_dir"
    cp -R "$frontend_dir/src" "$target_dir/src"
    if [[ -d "$frontend_dir/public" ]]; then
      cp -R "$frontend_dir/public" "$target_dir/public"
    fi
    cp "$frontend_dir"/*.html "$frontend_dir"/*.json "$frontend_dir"/*.ts "$target_dir/"
    if [[ -d "$frontend_dir/node_modules" ]]; then
      ln -s "$frontend_dir/node_modules" "$target_dir/node_modules"
    else
      npm --prefix "$target_dir" ci
    fi
  elif [[ ! -d "$frontend_dir/node_modules" ]]; then
    npm --prefix "$frontend_dir" ci
  fi

  npm --prefix "$target_dir" run build

  "$PYTHON_BIN" - "$target_dir/dist" "$dist_dir" "$mode" "$FRONTEND_META_JSON" <<'PY'
import hashlib, json, pathlib, sys

built_dir = pathlib.Path(sys.argv[1])
existing_dir = pathlib.Path(sys.argv[2])
mode = sys.argv[3]
meta_path = pathlib.Path(sys.argv[4])

def manifest_for(root: pathlib.Path) -> tuple[dict[str, str], str] | None:
    if not root.is_dir():
        return None
    files: dict[str, str] = {}
    h_all = hashlib.sha256()
    for p in sorted(root.rglob("*")):
        if p.is_file():
            rel = p.relative_to(root).as_posix()
            digest = hashlib.sha256(p.read_bytes()).hexdigest()
            files[rel] = digest
            h_all.update(rel.encode("utf-8") + b"\0" + digest.encode("ascii") + b"\n")
    return files, h_all.hexdigest()

built_files, built_sha = manifest_for(built_dir)
existing = manifest_for(existing_dir) if mode == "staged" else (built_files, built_sha)
in_sync = bool(existing is not None and existing[0] == built_files)

meta = {
    "mode": mode,
    "manifest_sha256": built_sha,
    "file_count": len(built_files),
    "in_sync_with_existing_dist": in_sync,
}
meta_path.write_text(json.dumps(meta), encoding="utf-8")
PY

  if [[ "${AAVIN_VERIFY_DIST_STRICT:-0}" == "1" && "$mode" == "staged" ]]; then
    "$PYTHON_BIN" -c "import json, pathlib, sys; m=json.loads(pathlib.Path(sys.argv[1]).read_text()); sys.exit(0 if m['in_sync_with_existing_dist'] else 1)" "$FRONTEND_META_JSON"
  fi
}

run_frontend_tests() {
  local target_dir="$ROOT_DIR/web_dashboard/frontend"
  if [[ -n "$STAGED_FE_DIR" && -d "$STAGED_FE_DIR" ]]; then
    target_dir="$STAGED_FE_DIR"
  fi
  npm --prefix "$target_dir" test
}

if [[ "$RUN_FRONTEND" == true ]]; then
  if [[ -d "$ROOT_DIR/web_dashboard/frontend/dist" ]]; then
    STAGED_FE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/aavin-fe-stage.XXXXXX")"
  fi
  run_launch_tests() {
    if [[ ! -d aavin_launch_video/node_modules ]]; then npm --prefix aavin_launch_video ci; fi
    npm --prefix aavin_launch_video test
  }
  run_step "launch_package" run_launch_tests
  run_step "frontend_build" run_frontend_build_and_record
  run_step "frontend_test" run_frontend_tests
else
  record_check "launch_package" "skipped" "0"
  record_check "frontend_build" "skipped" "0"
  record_check "frontend_test" "skipped" "0"
fi

run_ops_checks() {
  shopt -s nullglob
  local scripts=(./*.sh scripts/*.sh)
  local f
  if [[ ${#scripts[@]} -eq 0 ]]; then
    echo "ERROR: No shell scripts found to check." >&2
    return 1
  fi
  for f in "${scripts[@]}"; do
    bash -n "$f"
  done
  if ! command -v shellcheck >/dev/null 2>&1; then
    echo "ERROR: shellcheck is required when ops checks are enabled (pass --skip-ops only for non-ops checks)." >&2
    return 1
  fi
  shellcheck "${scripts[@]}"

  "$PYTHON_BIN" - <<'PY'
import glob, json, pathlib, sys
try:
    import yaml
except ImportError as exc:
    print(f"ERROR: PyYAML is required for YAML metadata/workflow validation: {exc}", file=sys.stderr)
    sys.exit(1)

json_targets = sorted(set(glob.glob("rust_backend/fixtures/*.json") + [
    "AAVIN_TRAINED_MODEL_CORE/metadata/model_metadata.json",
    "aavin_launch_video/package.json",
    "aavin_launch_video/package-lock.json",
    "aavin_launch_video/tsconfig.json",
    "web_dashboard/frontend/package.json",
    "web_dashboard/frontend/package-lock.json",
    "web_dashboard/frontend/tsconfig.json",
    "web_dashboard/frontend/components.json",
]))
for p in json_targets:
    path = pathlib.Path(p)
    if not path.is_file():
        print(f"ERROR: Missing required JSON file: {p}", file=sys.stderr)
        sys.exit(1)
    json.loads(path.read_text(encoding="utf-8"))

yaml_targets = sorted(set(
    glob.glob(".github/workflows/*.yml")
    + glob.glob(".github/workflows/*.yaml")
    + glob.glob("AAVIN_TRAINED_MODEL_CORE/**/*.yml", recursive=True)
    + glob.glob("AAVIN_TRAINED_MODEL_CORE/**/*.yaml", recursive=True)
))
if not yaml_targets:
    print("ERROR: No YAML files found to validate.", file=sys.stderr)
    sys.exit(1)
for p in yaml_targets:
    data = yaml.safe_load(pathlib.Path(p).read_text(encoding="utf-8"))
    if not data:
        print(f"ERROR: Empty or null YAML document: {p}", file=sys.stderr)
        sys.exit(1)
PY

  local bad_perms
  bad_perms="$(find ./*.sh scripts AAVIN_TRAINED_MODEL_CORE rust_backend web_dashboard/frontend/src .github -perm -0002)" || { echo "Failed to enumerate permissions" >&2; return 1; }
  if [[ -n "$bad_perms" ]]; then
    echo "ERROR: World-writable (o+w) tracked directories or files found:" >&2
    echo "$bad_perms" >&2
    return 1
  fi
}

if [[ "$RUN_OPS" == true ]]; then
  run_step "ops_shell_and_json" run_ops_checks
else
  record_check "ops_shell_and_json" "skipped" "0"
fi

verify_gpu_models_present() {
  if [[ ! -f "$PRIMARY_ONNX" ]]; then
    echo "ERROR: Primary ONNX model missing at resolved path: $PRIMARY_ONNX" >&2
    return 1
  fi
  if [[ ! -f "$DYN_ONNX" ]]; then
    echo "ERROR: Batched TTA is enabled, but dynamic Pass-2 ONNX model is missing at: $DYN_ONNX" >&2
    return 1
  fi
}

if [[ "$WITH_GPU" == true ]]; then
  run_step "gpu_model_preflight" verify_gpu_models_present
  run_step "storage_admission" env TMPDIR="${AAVIN_STORAGE_TEST_DIR:-${TMPDIR:-/tmp}}" \
    cargo test --manifest-path rust_backend/Cargo.toml --release --locked -p aavin-server \
    --test staging_and_lock_tests -- --test-threads=1 --nocapture
  run_step "gpu_infer_kernel_parity" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked -p aavin-infer --test kernel_parity
  run_step "gpu_infer_hardware_tests" cargo test \
    --manifest-path rust_backend/Cargo.toml --locked -p aavin-infer --test gpu_hardware_tests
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
    all --strict --no-batched-tta --json-report "$EVIDENCE_DIR/bench-seq.json"
  run_step "gpu_bench_strict_batched" cargo run \
    --manifest-path rust_backend/Cargo.toml --release --locked -p aavin-bench -- \
    all --strict --batched-tta --json-report "$EVIDENCE_DIR/bench-batched.json"
else
  record_check "gpu_model_preflight" "skipped" "0"
  record_check "storage_admission" "skipped" "0"
  record_check "gpu_infer_kernel_parity" "skipped" "0"
  record_check "gpu_infer_hardware_tests" "skipped" "0"
  record_check "gpu_video_diagnostics" "skipped" "0"
  record_check "gpu_video_rtsp_watchdog" "skipped" "0"
  record_check "gpu_video_5mp_nvdec_soak" "skipped" "0"
  record_check "gpu_bench_strict_seq" "skipped" "0"
  record_check "gpu_bench_strict_batched" "skipped" "0"
fi

# Generate structured JSON evidence manifest
"$PYTHON_BIN" - "$RESULTS_TSV" "$OUTPUT_PATH" \
  "$GIT_SHA" "$GIT_BRANCH" "$GIT_TAG" "$GIT_DIRTY" "$WITH_GPU" "$OVERALL_STATUS" \
  "$PRIMARY_ONNX" "$DYN_ONNX" "$BATCHED_TTA_ACTIVE" "$EXECUTION_MODE" "$FRONTEND_META_JSON" <<'PY'
import datetime
import os
import tempfile
from scripts.benchmark_evidence import read_benchmarks
import hashlib
import json
import pathlib
import sys

(
    results_tsv,
    output_path,
    git_sha,
    git_branch,
    git_tag,
    git_dirty,
    with_gpu,
    overall,
    primary_onnx,
    dyn_onnx,
    batched_tta_active,
    execution_mode,
    fe_meta_path,
) = sys.argv[1:14]

def sha256_file(path: pathlib.Path) -> str | None:
    if not path.is_file():
        return None
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()

model_path = pathlib.Path(primary_onnx)
dyn_path = pathlib.Path(dyn_onnx)
fe_meta = None
fe_file = pathlib.Path(fe_meta_path)
if fe_file.is_file() and fe_file.read_text(encoding="utf-8").strip():
    fe_meta = json.loads(fe_file.read_text(encoding="utf-8"))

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

required = set("""python_ruff python_compileall python_pytest ffmpeg_preflight frontend_dist_sync
    rust_format rust_bench_tests rust_clippy rust_core_track_store_server_tests rust_infer_lib_tests
    rust_infer_audit_cpu_tests rust_video_lib_tests rust_video_cpu_tests frontend_build frontend_test
    launch_package ops_shell_and_json""".split())
if with_gpu == "true":
    required.update("""gpu_model_preflight storage_admission gpu_infer_kernel_parity gpu_infer_hardware_tests
        gpu_video_diagnostics gpu_video_rtsp_watchdog gpu_video_5mp_nvdec_soak
        gpu_bench_strict_seq gpu_bench_strict_batched""".split())
statuses = {row["name"]: row["status"] for row in checks}
benchmarks, errors = read_benchmarks(pathlib.Path(results_tsv).parent,
    {key: statuses.get("gpu_bench_strict_" + key) for key in ("seq", "batched")})
incomplete = sorted(k for k in required if statuses.get(k) != "pass")
if errors or "fail" in statuses.values():
    overall = "fail"
elif incomplete:
    overall = "incomplete"
manifest = {
    "schema_version": 2,
    "profile": "hardware" if with_gpu == "true" else "software",
    "required_checks": sorted(required),
    "incomplete_checks": incomplete,
    "release_eligible": overall == "pass" and git_dirty == "false" and with_gpu == "true",
    "benchmarks": benchmarks,
    "evidence_errors": errors,
    "rustflags": os.environ.get("RUSTFLAGS", ""),
    "cargo_target": os.environ.get("CARGO_BUILD_TARGET", "default"),
    "timestamp_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
    "git": {
        "commit": git_sha,
        "branch": git_branch,
        "tag": git_tag or None,
        "dirty": git_dirty == "true",
    },
    "with_gpu": with_gpu == "true",
    "execution_mode": execution_mode,
    "batched_tta_active": batched_tta_active == "true",
    "overall_status": overall,
    "artifacts": {
        "onnx_model_path": str(model_path),
        "onnx_model_sha256": sha256_file(model_path),
        "dyn_pass2_onnx_path": str(dyn_path),
        "dyn_pass2_onnx_sha256": sha256_file(dyn_path),
        "cargo_lock_sha256": sha256_file(pathlib.Path("rust_backend/Cargo.lock")),
        "launch_lock_sha256": sha256_file(pathlib.Path("aavin_launch_video/package-lock.json")),
        "frontend_lock_sha256": sha256_file(pathlib.Path("web_dashboard/frontend/package-lock.json")),
        "frontend_dist": fe_meta,
        "requirements_sha256": sha256_file(pathlib.Path("requirements.txt")),
        "requirements_dev_sha256": sha256_file(pathlib.Path("requirements-dev.txt")),
    },
    "checks": checks,
}

out = pathlib.Path(output_path)
out.parent.mkdir(parents=True, exist_ok=True)
with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=out.parent, delete=False) as tmp:
    temp = pathlib.Path(tmp.name)
    try:
        json.dump(manifest, tmp, indent=2)
        tmp.write("\n")
        tmp.flush()
        os.fsync(tmp.fileno())
        os.replace(temp, out)
    finally:
        temp.unlink(missing_ok=True)
print(f"Release readiness {overall.upper()}. Evidence in {out}")
sys.exit({"pass": 0, "fail": 1, "incomplete": 2}[overall])
PY
