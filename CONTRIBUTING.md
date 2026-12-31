# Contributing Guide

Thank you for maintaining **Aavin Aalumaai AI Vision**. This repository backs
live dairy conveyor inspection, so reliability, deterministic counting, and
reproducible builds are mandatory.

## Development Workflow

1. Branch from `main` using a descriptive prefix (`fix/`, `feat/`, `chore/`, `perf/`, `docs/`).
2. Keep changes focused and atomic. Do not stage runtime state (`*.db*`, `*.csv`, `recordings/`, `uploads/`, `web_dashboard/.aavin_data_dir.lock`) or untracked local handoff notes.
3. Fill out `.github/PULL_REQUEST_TEMPLATE.md` when opening a PR.
4. Update the relevant guide in the [documentation index](docs/README.md) when changing a documented workflow. Keep edition-specific evidence with the release or handover it describes.

## Local Verification (Software Gate)

Run the same checks enforced by `.github/workflows/ci.yml`:

### Python
```bash
ruff check --select E9,F63,F7,F82,B023 \
  web_dashboard/*.py tests/*.py scripts/*.py
python -m compileall -q web_dashboard scripts tests
python -m pytest -v tests/
```

### Rust
```bash
cargo clippy --manifest-path rust_backend/Cargo.toml --workspace --all-targets --locked -- -D warnings
cargo test --manifest-path rust_backend/Cargo.toml --locked \
  -p aavin-core -p aavin-track -p aavin-store -p aavin-server --all-targets
cargo test --manifest-path rust_backend/Cargo.toml --locked -p aavin-infer --lib
cargo test --manifest-path rust_backend/Cargo.toml --locked -p aavin-video --lib
```

### Frontend
```bash
cd web_dashboard/frontend
npm ci
npm run build
npm test
```

### Shell & Config
```bash
bash -n *.sh scripts/*.sh
shellcheck -S error *.sh scripts/*.sh
```

Or run the unified release-readiness script:
```bash
./scripts/verify_release_readiness.sh
```

## Hardware Verification (GPU / NVDEC / RTSP)

Software CI skips hardware-dependent tests (`kernel_parity`, `m5_invalid_cached_ptx_recovers_via_atomic_recompile_and_reuses_valid_cache`, `diagnostics_masking_parsing_and_ring_bound`, `rtsp_reconnect_and_watchdog_stress`, `video_file_5mp_nvdec_multi_loop_soak`).

If you modify CUDA, TensorRT, ONNX inference, NVDEC, RTSP ingest, or 5MP
pipeline code, you **must** run hardware validation before merging or releasing:
- Via GitHub Actions: run `.github/workflows/gpu-hardware-tests.yml` on the `[self-hosted, linux, gpu]` runner, or
- Locally on a GPU workstation: `./scripts/verify_release_readiness.sh --with-gpu`

## Non-Negotiable Operational Invariants

- **Crate packet capacities**: `200ml -> 60 packets`, `500ml -> 24 packets`, `1000ml -> 12 packets`.
- **Replay isolation**: Offline video replay must never pollute live production totals or shift logs.
- **Single-owner data directory lock**: Preserve `flock` semantics on `.aavin_data_dir.lock`.
- **Credential safety**: Never log or return raw RTSP credentials.
