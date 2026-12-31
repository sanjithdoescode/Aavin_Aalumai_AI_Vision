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

Use the first three gates on the exact release commit. The fourth provides supplemental workstation evidence.

1. **Software CI (`.github/workflows/ci.yml`)**
   - `CI Required Gate` passes (`python`, `rust`, `frontend`, `launch`, `ops-and-config`).
2. **Security & CodeQL (`.github/workflows/security.yml`, `.github/workflows/codeql.yml`)**
   - `Security Required Gate` passes (`rust-audit`, `python-audit`, `npm-audit`,
     `python-sast`, `secret-scan`) and CodeQL reports no unresolved high-severity alerts.
3. **GPU & Hardware Validation (`.github/workflows/gpu-hardware-tests.yml`)**
   - Runs on `[self-hosted, linux, gpu]` and passes:
     - `aavin-server` runs `staging_and_lock_tests` serially in release mode. Set `AAVIN_STORAGE_TEST_DIR` to an absolute, private scratch directory on the deployment storage volume, separate from the live data directory. The workflow defaults to the runner temporary directory and the local verifier uses `TMPDIR` or `/tmp`. Confirm the volume before accepting the timing evidence. A memory-backed run only verifies the test logic.
     - `aavin-infer`: `kernel_parity` and `gpu_hardware_tests` (`m5_invalid_cached_ptx_recovers_via_atomic_recompile_and_reuses_valid_cache`, `perf04_scoped_bgr_upload_reuses_pass1_transfer_and_fences_dimension_change`, `perf05_bgr_upload_fault_fences_stale_handle_and_recovers_cleanly`)
     - `aavin-video`: `diagnostics_masking_parsing_and_ring_bound`, `rtsp_reconnect_and_watchdog_stress`, `video_file_5mp_nvdec_multi_loop_soak` (warm & cold GStreamer registry)
     - `aavin-bench`: `all --strict --no-batched-tta` and `all --strict --batched-tta`
       Inspect `batched_pairs` and `primary_rechecks` in the benchmark JSON. Strict batched runs must exercise at least one pair. When the original, mirrored and fused SKU counts disagree, the primary model repeats the crop and supplies all packet boxes and scores. This can add latency on every ambiguous crop. Compare both modes on the target GPU before enabling batching. The strict gate requires verified outcomes and crate logs to match with zero drops. Use `--strict-raw` separately to require exact single-frame counts.
   - Uploads the `hardware-validation-report` workflow artifact containing the
     git SHA, fixture checksums, and per-check pass/fail results.
4. **Local Release Evidence (optional on deployment workstation)**
   - Run `./scripts/verify_release_readiness.sh --with-gpu` to generate a local
     JSON evidence manifest under `/tmp/aavin-release-evidence-<sha>.json`
     recording git revision, model SHA-256, lockfile hashes, and check results.
   - Accept local hardware evidence only for schema version 2, a matching `git.commit`, a clean tree, `profile=hardware`, `overall_status=pass` and `release_eligible=true`. Verify both benchmark identities and the actual batching modes. Software-only passes are useful for development. Missing required checks exit 2 with `incomplete`. Failures exit 1. Use a unique output file per invocation and reject stale evidence.
   - Install FFmpeg, Rust stable with rustfmt and Clippy, ShellCheck, Node, and the Python development environment first. The CPU replay test generates its own temporary clip.

## Admission performance

Software CI checks that an unrelated exit can enter staging while a manual inspection holds a reservation and SQLite is write-locked. Under concurrent HTTP load, both queues must drain and the database must contain exactly 50 automatic exits plus every successful manual inspection.

The hardware workflow and local `--with-gpu` profile also enforce the timing limits. Every automatic exit must finish within 33.33 ms including the file and directory syncs. The separate SQLite contention test requires admission in under 5 ms. The 1 ms p95 and p99 limits apply to the work outside journal I/O, including lock waits, serialization and queueing. The benchmark prints both sets of percentiles. The `aavin_admission_write_seconds_total` counter measures cumulative successful journal write time. Review the `admission` workflow step and the local `storage_admission` result before rollout.

## Recovery and recording

- Stop capture and let the writer drain before backups or cutovers. Acknowledged exits first occupy synced files in `admission/` under the data directory. Budget space for 32 raw frames plus headers and measure fsync latency on deployment storage. Leave unfinished files in place for startup recovery. Preserve `unresolved_exits.jsonl` and all databases together. Resume an interrupted restore using the backup tool’s `recover-swap` command before restarting.
- If both emergency writes fail, stop the conveyor and reconcile from independent records. Invalid fallback bytes are retained in `fallback_evidence_v1` in the pending database. Check quarantine before resuming. Keep the companion `audit_counts_v1.db` with each `audit_log.csv` for offline optical and compensation data. Database reconciliation can rebuild the index. Older CSV-only history may lack these fields.
- Recorder and watcher messages go to stdout and stderr. Configure retention in the service journal. Treat a failed watcher, a failed EOS confirmation or a timeout as an operator alert. Preserve the final fragment for review.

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
