# Repository Hygiene, Legacy Python Retirement & Media Split Record

> [!NOTE]
> Historical record. For current operational instructions, use the [documentation index](../README.md).

## 1. Legacy Python Dual-Stack Retirement Summary

Following confirmation that the 1-week post-cutover rollback window is complete, the retired Python web server stack and duplicate portable/deployment bundles have been removed from `main`:

- **Removed legacy web server & duplicate deployment packages**:
  - `web_dashboard/app.py`, `web_dashboard/gunicorn.conf.py`, `web_dashboard/templates/`, `web_dashboard/static/`
  - `web_dashboard/cctv_stream.py`, `web_dashboard/gst_worker.py`, `web_dashboard/performance.py`
  - `web_dashboard/launch_dashboard.bat`, `web_dashboard/launch_dashboard.ps1`, `launch_dashboard.bat`, `launch_dashboard.ps1`
  - `Aavin_Vision_Portable/`, `aavin_deployment_package/`
  - `scripts/benchmark_gpu_replay.py`, `tests/export_golden_fixtures.py`, `tests/test_p1_security.py`, `tests/test_p1_parity_and_settings.py`, `tests/test_p1_web_resilience.py`
- **Retained active Python storage & vision utilities**:
  - `web_dashboard/db.py`, `web_dashboard/shift_logs.py`
  - `scripts/*.py` (`aavin_inspector.py`, `cctv_stream.py`, `gst_worker.py`, `conveyor_crate_tracker.py`, `db_backup_tool.py`, training/evaluation/export utilities)
  - Storage, outbox journal, shift log reconciliation, tracker, RTSP credential masking, and release-script regression tests under `tests/`
- **Updated launch, service, CI, and documentation**:
  - `launch_dashboard.sh` now launches the compiled Rust `aavin-server` binary directly (rejecting removed `--python` / `--dev` flags) and builds `web_dashboard/frontend/dist/` automatically whenever missing or older than frontend source inputs.
  - `aavin-vision.service`, `scripts/backup_and_cutover.sh`, `scripts/verify_release_readiness.sh`, `launch_webcam_test.*`, `install_dependencies.sh`, `system_doctor.sh`, `requirements.txt`, `.github/workflows/{ci,security}.yml`, `.github/dependabot.yml`, `README.md`, and `CONTRIBUTING.md` were updated for Rust-only serving.

## 2. Compiled Frontend Build Artifacts (`web_dashboard/frontend/dist/`)

- Added `web_dashboard/frontend/dist/` to `.gitignore` and removed the prebuilt bundle from Git tracking via `git rm -r --cached web_dashboard/frontend/dist`.
- Both `launch_dashboard.sh`, `scripts/verify_release_readiness.sh`, and the `rust` job in `.github/workflows/ci.yml` verify/compile `web_dashboard/frontend/dist/` automatically before starting `aavin-server` or running `aavin-server` integration tests.

## 3. Applied Media Deduplication & Artifact Untracking (No History Rewrite)

Applied safe working-tree deduplication without rewriting Git history (`git filter-repo` was not run):

1. **Removed redundant / intermediate audio blobs (`16.56 MiB`)**:
   - Deleted unreferenced generated intermediate WAVs (`aavin_launch_video/public/audio/aavin_instrumental_soundtrack.wav`, `aavin_launch_video/public/audio/aavin_calm_soundtrack.wav`, `7500.0 KiB` each) and duplicate MP3 (`aavin_launch_video/public/audio/aavin_calm_soundtrack.mp3`, `1564.7 KiB`, MD5-identical to `aavin_instrumental_soundtrack.mp3`).
   - Updated `aavin_launch_video/generate_soundtrack.py` and `aavin_launch_video/generate_calm_soundtrack.py` to use script-relative paths, emit `public/audio/aavin_instrumental_soundtrack.mp3` directly, remove temporary `.wav` intermediates, and added `.wav` + `aavin_calm_soundtrack.mp3` ignore rules to `.gitignore`.
2. **Removed exact duplicate images (`2.88 MiB`)**:
   - Deleted unused `web_dashboard/frontend/public/aavin_aalumai_logo.jpg` (`116.8 KiB`; `web_dashboard/frontend/src/assets/aavin_aalumai_logo.jpg` is used by Vite/React).
   - Deleted unreferenced root duplicate copies of Remotion `public/` assets (`conveyor_kiosk.png`, `aavin_delite+.png`, `live_operations.png`, `aavin_teamate+.jpg`, `quality_compliance.png`, `audit_log.png`, `aavin_gold+.jpeg`, totaling `2717.0 KiB`) plus root `aavin_aalumai_logo.jpg` (`116.8 KiB`, updating `docs/cctv_network_spec/build.py` to read `web_dashboard/frontend/src/assets/aavin_aalumai_logo.jpg`).
   - Updated `Aavin-Vision-AI.desktop` icon/exec/path to point to active repository paths (`AAVIN_TRAINED_MODEL_CORE/metadata/aavin_logo.jpg`).
3. **Untracked generated inspection outputs (`4.48 MiB`)**:
   - Added `inspection_results/` to `.gitignore` and ran `git rm -r --cached inspection_results` (preserving local sample images on disk while keeping future inspector outputs out of Git).

### Resulting Tracked Inventory (`git ls-files`)

Tracked files decreased from **279 files / 38.60 MiB** (post-legacy deletion) to **262 files / 15.06 MiB**:

| Top-Level Path | Tracked Files | Tracked Size (MiB) | Primary Contents |
| :--- | ---: | ---: | :--- |
| `rust_backend/` | 87 | 7.23 | Rust workspace crates + deterministic JSON parity/oracle fixtures |
| `aavin_launch_video/` | 25 | 4.51 | Remotion launch video source + single canonical MP3 & UI assets |
| `AAVIN_TRAINED_MODEL_CORE/` | 6 | 1.44 | `sample_crate.jpg` (`1307.2 KiB`), `aavin_logo.jpg` (`148.6 KiB`), model metadata & example script |
| `web_dashboard/` | 87 | 0.84 | React frontend source (`src/`), `db.py`, `shift_logs.py` |
| Root `(root)` | 22 | 0.62 | Docs/scripts + `Aavin_Aalumai_CCTV_Network_Spec.pdf` (`540.8 KiB`) + `Aavin_dairy_logo.svg` (`5.9 KiB`) |
| `docs/`, `scripts/`, `tests/`, `.github/` | 35 | 0.41 | Documentation, Python/shell ops scripts, test suites, workflows |

## 4. Optional Remaining Split (Requires `git-lfs` or Separate Media Repo + Owner Sign-Off)

1. **Externalize promo/PDF media via Git LFS or Release assets**:
   - `git-lfs` is not installed in the current environment (`git lfs` unavailable), so `.gitattributes` LFS filters were intentionally **not** committed to avoid breaking local checkouts or CI (`actions/checkout` requires `lfs: true`).
   - Once `git-lfs` is installed (`sudo apt install git-lfs && git lfs install`), remaining promotional assets (`aavin_launch_video/public/**`, `Aavin_Aalumai_CCTV_Network_Spec.pdf`) can either move to a dedicated media repo / GitHub Release attachments or be tracked via Git LFS while keeping `rust_backend/fixtures/*.json` in standard Git.
2. **Optional Git History Purge (`git filter-repo`) — NOT Executed**:
   - Previously committed blobs (`Aavin_Vision_Portable/`, `aavin_deployment_package/`, `web_dashboard/frontend/dist/`, `inspection_results/`, and launch WAVs) remain in past commits. **Do not rewrite shared history unless all contributors agree to re-clone after a force-push.**
   - When explicitly approved, inspect and rewrite on a fresh `--mirror` clone:

```bash
git clone --mirror <repo-url> aavin-filter-check.git
cd aavin-filter-check.git
git filter-repo --analyze

git filter-repo \
  --path Aavin_Vision_Portable --invert-paths \
  --path aavin_deployment_package --invert-paths \
  --path web_dashboard/frontend/dist --invert-paths \
  --path inspection_results --invert-paths \
  --path-glob 'aavin_launch_video/public/audio/*.wav' --invert-paths
```
