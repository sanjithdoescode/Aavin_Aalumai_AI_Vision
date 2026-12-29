# Release & Validation Process

This document defines the release gate for **Aavin Aalumaai AI Vision**. No
production dairy cutover should proceed without passing both software CI and
recorded hardware validation.

## Versioning & Tagging

- Use Semantic Versioning: `vMAJOR.MINOR.PATCH` (e.g. `v2.1.0`).
- Use release-candidate tags before production cutover: `vMAJOR.MINOR.PATCH-rc.N`
  (e.g. `v2.1.0-rc.1`).
- Pushing a `v*` tag automatically triggers `.github/workflows/gpu-hardware-tests.yml`
  on the `[self-hosted, linux, gpu]` runner in addition to manual `workflow_dispatch`.

## Mandatory Release Gates

A release candidate is eligible for production cutover only when all four gates
pass on the exact release commit:

1. **Software CI (`.github/workflows/ci.yml`)**
   - `CI Required Gate` passes (`python`, `rust`, `frontend`, `ops-and-config`).
2. **Security & CodeQL (`.github/workflows/security.yml`, `.github/workflows/codeql.yml`)**
   - `Security Required Gate` passes (`rust-audit`, `python-audit`, `npm-audit`,
     `python-sast`, `secret-scan`) and CodeQL reports no unresolved high-severity alerts.
3. **GPU & Hardware Validation (`.github/workflows/gpu-hardware-tests.yml`)**
   - Runs on `[self-hosted, linux, gpu]` and passes:
     - `aavin-infer`: `kernel_parity` and `gpu_hardware_tests` (`m5_invalid_cached_ptx_recovers_via_atomic_recompile_and_reuses_valid_cache`, `perf04_scoped_bgr_upload_reuses_pass1_transfer_and_fences_dimension_change`, `perf05_bgr_upload_fault_fences_stale_handle_and_recovers_cleanly`)
     - `aavin-video`: `diagnostics_masking_parsing_and_ring_bound`, `rtsp_reconnect_and_watchdog_stress`, `video_file_5mp_nvdec_multi_loop_soak` (warm & cold GStreamer registry)
     - `aavin-bench`: `all --strict --no-batched-tta` and `all --strict --batched-tta`
   - Uploads the `hardware-validation-report` workflow artifact containing the
     git SHA, fixture checksums, and per-check pass/fail results.
4. **Local Release Evidence (optional on deployment workstation)**
   - Run `./scripts/verify_release_readiness.sh --with-gpu` to generate a local
     JSON evidence manifest under `/tmp/aavin-release-evidence-<sha>.json`
     recording git revision, model SHA-256, lockfile hashes, and check results.

## Skipped Tests & Exception Policy

- Only the three hardware-dependent `aavin-video` tests explicitly skipped in
  `.github/workflows/ci.yml` and the separate hardware-only integration targets
  (`aavin-infer` `kernel_parity` + `gpu_hardware_tests`) may be deferred from CPU-only CI,
  and **only** because they are executed strictly (with no silent skips) by
  `.github/workflows/gpu-hardware-tests.yml`.
- Any other temporary test skip or dependency advisory waiver (such as
  `CVE-2026-137940` in `.github/workflows/security.yml`) must include:
  - Scope and affected component
  - Why the vulnerable/skipped path is unused or mitigated
  - Owner and target resolution date in the PR description and release notes.

## Release Tagging & Cutover Checklist

1. Ensure `main` is clean and all PRs for the release are merged.
2. Verify `CI Required Gate`, `Security Required Gate`, and CodeQL are green on `main`.
3. Tag the release candidate:
   ```bash
   git tag -a vX.Y.Z-rc.1 -m "Release candidate vX.Y.Z-rc.1"
   git push origin vX.Y.Z-rc.1
   ```
4. Wait for `GPU & Hardware Tests (Self-Hosted)` to pass and archive the
   `hardware-validation-report` artifact.
5. Tag the final release `vX.Y.Z`, record the model artifact version/SHA-256
   (`AAVIN_TRAINED_MODEL_CORE/model/rfdetr-nano-544.onnx`), and execute
   cutover using `scripts/backup_and_cutover.sh`.
