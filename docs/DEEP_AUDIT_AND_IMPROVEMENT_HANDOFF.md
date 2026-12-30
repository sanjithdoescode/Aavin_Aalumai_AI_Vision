# Aavin-RFDETR · Deep audit and improvement handoff

28 December 2026 · Asia/Kolkata · Reviewed through `206fec47e1c5503b3bbc59f3b74095cd0a8e3987` · Audit only

## 1. Executive Summary & Overall Health Assessment

**Hold unattended cutover, destructive recovery and automatic backend fallback.** The sampled factory process was counting at 25.1 FPS with healthy persistence. Isolated failures show that retry, reset and recovery can lose or strand work. There is no evidence here that these faults have already changed factory totals. Keep the running deployment undisturbed pending operator review.

- **REPRODUCED** — A replay filled the last durable slot and blocked the drain. A compression failure consumed an accepted exit. A reset rotated without a pause acknowledgement. An interrupted ROI sequence emitted an exit after at most four consecutive clean frames. Python rollback ignored compressed evidence. A restore replaced a newer pending inspection. Start with BUG-01 through BUG-06 and BUG-24.
- **MEASURED BOTTLENECK** — At 20k rows the healthy 0.91 ms history GET avoided a 72.95 ms unconditional repair path. A 100k export scan cost 69.76 ms. Preserve the measured hot-path improvements. Measure failure-path I/O and frame copies before redesigning inference.
- **OBSERVED ON HOST** — An external restart during the audit replaced a deleted running image. The new process matches disk and returns boot_id. Unit hardening is still missing, several parents remain world writable and a clean locked frontend build differs from tracked dist. The audit did not change the deployment.
- **REPRODUCED** — Final isolated runs passed 132 Rust, 79 Python and 23 frontend tests. Hardware smoke used generated video. Strict recorded-video parity, overnight leak freedom and a complete resolved dependency audit remain **NOT VERIFIED**.

**53 findings, seven P0s.** Jump to the [priority matrix](#priorities), [current baseline](#finalbench), [warning inventory](#warnings), [live samples](#host), [execution order](#phases) or [operator procedure](#window). P0 indicates the potential consequence if the condition occurs, not a measured incident rate.

### Scope and moving checkout

**OBSERVED ON HOST.** Initial `git status --short`, `git branch --show-current` and `git log -n 30 --oneline` placed the checkout on `fix/kiosk-auto-reload` over `1e50ca6` (#65). Initial tracked edits involved Rust routes/state/API tests, App, animated counter test, useCameraFeed, useSSE, KioskApp, LiveOperations, both dist HTML files and a hashed bundle rotation (21 deleted JS and 23 new JS). New useKioskAutoReload and kioskAutoReload test files and the pre-existing untracked `web_dashboard/.aavin_data_dir.lock` were present. **Never remove, stage or replace that lock.**

The checkout changed externally during inspection. The kiosk work became `0750a39` and `0ad8211`. Reviewed the effective diff against `1e50ca6`, including HTML no-store, per-process identity, EventSource/retry changes, monitor reload, rebuilt outputs and tests. `c69d939` then preloaded lazy modules and added a wait in the memoization test. The branch switched to `main` after #82, `5dbd38b` tree-identical to `c69d939`. The #82 non-dist diff versus #65 spans 12 files, +910/−84. Preserve all of it, including [state.rs:49–60](../rust_backend/crates/aavin-server/src/state.rs#L49-L60), [routes.rs:420–445](../rust_backend/crates/aavin-server/src/routes.rs#L420-L445), [api_tests.rs:192–198](../rust_backend/crates/aavin-server/tests/api_tests.rs#L192-L198), [useCameraFeed.ts:16–35](../web_dashboard/frontend/src/hooks/useCameraFeed.ts#L16-L35), [useSSE.ts:414–450](../web_dashboard/frontend/src/hooks/useSSE.ts#L414-L450), [useKioskAutoReload.ts:98–155](../web_dashboard/frontend/src/hooks/useKioskAutoReload.ts#L98-L155) and [statsStore.memoization.test.tsx:209–227](../web_dashboard/frontend/src/__tests__/statsStore.memoization.test.tsx#L209-L227). No outstanding source edits remained at this checkpoint. Recheck status and merge-base if the checkout advances.

**OBSERVED ON HOST.** On resumption, main advanced again to `206fec4` with 19 changed paths relative to #82. Reviewed #66 micro-batched persistence, #83 indexed consensus, #84 safety changes and dependency updates including Rust, Python, launch video and dashboard lockfiles. The pre-existing runtime lock remained the only untracked file before this handoff. No branch switches or commits by the auditor. All linked lines below target the updated checkout.

**CONFIRMED IN SOURCE.** Preserve #84 upload path checks, temporary publication, masked camera labels and safer error responses, and regression cases at [test_security_codeql_fixes.py:31](../tests/test_security_codeql_fixes.py#L31) [test_security_codeql_fixes.py:123](../tests/test_security_codeql_fixes.py#L123) [test_security_codeql_fixes.py:152](../tests/test_security_codeql_fixes.py#L152) [test_security_codeql_fixes.py:193](../tests/test_security_codeql_fixes.py#L193) [test_security_codeql_fixes.py:237](../tests/test_security_codeql_fixes.py#L237). Keep [shift_logs.py:440–463](../web_dashboard/shift_logs.py#L440-L463) safe path handling. Do not equate path validation with valid video content or production eligibility.

**CONFIRMED IN SOURCE.** Read [SYSTEM_MITIGATIONS.md:19–85](../SYSTEM_MITIGATIONS.md#L19-L85), [PRODUCTION_READINESS_AUDIT.md:1–16](../docs/PRODUCTION_READINESS_AUDIT.md#L1-L16), [PRODUCTION_REMEDIATION_REPORT.md:171–174](../docs/PRODUCTION_REMEDIATION_REPORT.md#L171-L174), [README.md:388–400](../README.md#L388-L400) and the four workflow baselines. Followed first-parent work across #19–65 including lazy motion/split UI (#19/#63), refinement (#20), staging (#21), repair gating (#22), pinned memory (#23), CI/security (#24/#56), HUD (#52), async offload (#53), flow (#54), pruner (#55/#64), pooled BGR (#65) and dependency updates. This is a current-tree audit of those changes and older Python, packaging, store and service paths. Historical findings are context, not automatic current failures. No binary model retraining, live fault injection, probing of credentials or unredacted log export was performed.

## 2. Baseline Verification & Metrics Snapshot

**REPRODUCED unless marked otherwise.** Commands below identify the runs and their relevant exact results. Use only a clean disposable archive under `/tmp`, with isolated HOME, temporary files, cache, upload/media, data, socket and build output. Tests can create DBs, videos and generated assets. Never execute these in the production checkout. First pass used `0ad8211`, then frontend `c69d939` with the existing dependencies. Final pass used a fresh git archive of `206fec4` and isolated cargo target, full Python tests and npm ci. Earlier timings are labeled separately. Unchanged-path probes remain valid for the tested branch conditions. Commands omit machine-specific library search paths. Build/test load and clock noise limit single-run comparisons.

### Rust, CUDA and video

Cargo 1.100.1, low priority, two build jobs, incremental off, dev/test debug info disabled, one Rust test thread. CUDA and ORT shared libraries available from the existing Python environment. Commands relative to the isolated project.

```bash
cargo clippy --manifest-path rust_backend/Cargo.toml --workspace --all-targets --locked --offline
cargo test --manifest-path rust_backend/Cargo.toml --workspace --locked --offline
cargo bench --manifest-path rust_backend/Cargo.toml --locked --offline -p aavin-video --bench hud_overlay_bench --bench jpeg_fanout_bench
```

| Check | Exact result |
|---|---|
| Clippy | Exit 0, dev 57.14 s on final tree, 55.03 s initially. 40 warning-prefixed lines including 15 summaries, 25 distinct sites. Track 7 + golden test 1, infer 5, video 2, spikes 6, server 1, bench 1, manifest 2. |
| First workspace test at #82 source | Exit 101, 120 passed, 3 failed, 6 ignored. diagnostics_masking_parsing_and_ring_bound decoder assertion [video_tests.rs:93](../rust_backend/crates/aavin-video/tests/video_tests.rs#L93), rtsp_reconnect_and_watchdog_stress zero frames [video_tests.rs:131](../rust_backend/crates/aavin-video/tests/video_tests.rs#L131), video_file_5mp_nvdec_multi_loop_soak missing MKV [video_tests.rs:45](../rust_backend/crates/aavin-video/tests/video_tests.rs#L45). |
| Recovery | New private GST_REGISTRY, gst-inspect-1.0 nvh265dec, individual diagnostic and reconnect retries passed in 0.01 s and 2.76 s. Root cause of initial discovery failure remains unproven. Generated 320×180 15 FPS 2 s test pattern and 2880×1620 25 FPS 90-frame gray HEVC MKV in scratch only. |
| Repaired test environment at #82 source | Exit 0, **123 passed, 0 failed, 6 ignored**. Includes three kernel_parity cases (area/crop/flip, BGR bilinear, NV12 area), PTX recovery and the three video targets from [gpu-hardware-tests.yml:18–31](../.github/workflows/gpu-hardware-tests.yml#L18-L31). |
| Initial NVDEC repeat | mode=NVDEC epochs=[0, 1, 2] final_epoch=3 total_cuda=270 frames_per_loop=[90, 90, 90] rss_kb_per_loop=[158944, 159028, 159044] elapsed=0.78s, +0.06%. Decode smoke only. |
| **Final workspace at 206fec4** | **Exit 0, 132 passed, 0 failed, 7 ignored** using isolated registry and generated clips, including all GPU workflow filters. Selected suite times — server audit_remediation 37.91 s, staging_and_lock_tests 24.07 s, video_tests 3.65 s. |
| Ignored cases | Five initial benchmark tests passed. See final release results below for the new consensus benchmark. `isolated_production_db_copy_compatibility` **NOT VERIFIED** because it requires a populated production DB. No production DB was opened or copied. |

For a **synthetic decoder-only** rerun, use the CI demo recipe [ci.yml:121–123](../.github/workflows/ci.yml#L121-L123) and generate the required MKV at the first relative candidate [video_tests.rs:28–45](../rust_backend/crates/aavin-video/tests/video_tests.rs#L28-L45) in the disposable archive using `ffmpeg -f lavfi -i color=c=gray:size=2880x1620:rate=25 -frames:v 90 -pix_fmt yuv420p -c:v libx265 -preset ultrafast -x265-params pools=1:frame-threads=1:log-level=error` followed by the scratch destination. Never put this clip in the strict parity job.

**REPRODUCED — regression status after #66.** At `0ad8211` a scratch BEFORE INSERT trigger on pending raised SQLite 1811 with two staged exits. A second flush remained unfinished 500 ms into failure and 500 ms after removing the trigger. At `206fec4` the same two failed calls returned, then a third returned Ok(2), staging 0 and durable 2. [state.rs:1257–1294](../rust_backend/crates/aavin-server/src/state.rs#L1257-L1294) now drops the retry lock before push. **Do not reopen this old self-deadlock** or revert the batch queue. The independent BUG-01 and BUG-02 failures reproduce on current code.

**NOT VERIFIED — `aavin-bench all --strict`.** No authorized independent original recording set was used. Sustained competing TensorRT inference on the factory GPU with active counting and two subscribers was excluded. The tool also lacks p99 output, see HEALTH-06. No live or synthetic value has been substituted. [video_replay_oracle.json:1](../rust_backend/fixtures/video_replay_oracle.json#L1) contains 120 demo and 90 CCTV frames at 25 FPS with 0 and 1 logged crates respectively. [rust_backend/crates/aavin-bench/src/main.rs:288–309](../rust_backend/crates/aavin-bench/src/main.rs#L288-L309) also needs real pixels for recorded detection replay.

| Release workload | p50 ms | p95 ms | p99 ms | FPS |
|---|---:|---:|---:|---:|
| demo_720p | NOT VERIFIED | — | — | — |
| cctv_5mp_mkv | NOT VERIFIED | — | — | — |
| 5MP NVDEC | NOT VERIFIED | — | — | — |

**MEASURED BOTTLENECK — initial release comparisons at 0ad8211.** The requested Criterion targets are custom `harness = false` binaries [rust_backend/crates/aavin-video/Cargo.toml:28–34](../rust_backend/crates/aavin-video/Cargo.toml#L28-L34). Optimized build 1m 36s, both passed. BEFORE and AFTER below are implementations within the same benchmark. They do not compare deployed releases.

```text
HUD Overlay Benchmark (1280x720, 2 crates, 24 packet pills, 100 frames)
Implementation               |  Mean (ms) |   P95 (ms)
--------------------------------------------------------
BEFORE (uncached + f32)      |      1.167 |      1.193
AFTER  (cached + int LUT)    |      0.250 |      0.259
Speedup: 4.66x | Glyph cache entries: 148 | Steady-state rasterizations: 0
JPEG Fan-Out Benchmark (100 frames x 64 KiB payload)
Subs   | Implementation     |  Mean (us) |   P95 (us) |  Bytes / frame |  Allocs/fr
----------------------------------------------------------------------------------
1      | BEFORE (Condvar)   |       16.6 |       20.5 |          66027 |       4.01
1      | AFTER  (watch)     |       14.2 |       16.0 |          65648 |       2.01
----------------------------------------------------------------------------------
8      | BEFORE (Condvar)   |       67.4 |       91.9 |         528163 |      31.93
8      | AFTER  (watch)     |       17.1 |       22.1 |          65648 |       2.01
----------------------------------------------------------------------------------
32     | BEFORE (Condvar)   |      190.9 |      320.4 |        2112630 |     127.69
32     | AFTER  (watch)     |       17.0 |       25.4 |          65648 |       2.01
----------------------------------------------------------------------------------
PASS: O(1) allocation verified (1 sub: 65648 B/frame, 32 subs: 65648 B/frame)
```

Release tests used the respective package/test target with `--release --locked --offline` and `-- --ignored --nocapture` for ignored benchmarks. The staging test is a separate named release filter.

| Workload | Observed result |
|---|---|
| bench_flush_auto_log_exits_50_crates_concurrent_load | 50 × 1280×720, manual_ok=144, csv_ok=264. Admission p50/p95/p99/max 0.021/0.060/0.074/0.074 ms. 0 drops >33.33 ms. Excludes durable completion. |
| bench_logs_hierarchy_dirty_gated_vs_unconditional_reconcile | 100 shifts, 2,000 rows p50 unconditional/healthy/direct warm 11.77/0.92/0.63 ms, 12.8×. 20,000 rows 77.04/0.90/0.68 ms, 85.6×. |
| bench_concurrent_stats_and_sse_under_blocking_io | One-worker sync stats p50/p95/max 0.33/0.37/120.69 ms, max loop gap 131.53 ms. Offloaded 0.38/0.90/3.40 ms, max gap 24.56 ms. Tail improved, median and p95 slightly higher. |
| bench_logs_hierarchy_180_day_cache_speedup | 540 shifts, 270,000 rows. Uncached median 71.67 ms, warm 3.25 ms, 22.1×. |
| bench_wal_pool_and_narrow_csv | Seed/exported, scan ms, writes, mean/max write ms. 10000/10005, 7.94, 9, 0.13/0.30. 50000/50005, 33.18, 20, 0.12/0.27. 100000/100005, 69.49, 37, 0.12/0.32. |
| bench_100_synthetic_textured_frames | update_gray_160x120 2.108 ms/frame (<6.0). ConveyorMotionDetector::update 1280×720 BGR 3.207 ms/frame (<7.0). |

<a id="finalbench"></a>

### Current release repeats at 206fec4

**REPRODUCED.** Exact benchmark lines from the fresh archive. Release filters used `cargo test --manifest-path rust_backend/Cargo.toml --release --locked --offline -p aavin-track -p aavin-server -p aavin-store bench -- --ignored --nocapture`. For [staging_and_lock_tests.rs:183](../rust_backend/crates/aavin-server/tests/staging_and_lock_tests.rs#L183) and [staging_and_lock_tests.rs:816](../rust_backend/crates/aavin-server/tests/staging_and_lock_tests.rs#L816) use the server staging_and_lock_tests target with filters `bench_flush` and `burst_128` separately, omitting --ignored. All six ignored benchmark filters passed. The new benchmark at [consensus_accumulator_tests.rs:738–751](../rust_backend/crates/aavin-track/tests/consensus_accumulator_tests.rs#L738-L751) reports elapsed times, with no assertion on scaling. Compare across multiple runs with matched load before inferring a speedup.

```text
test bench_logs_hierarchy_dirty_gated_vs_unconditional_reconcile ... 100 shifts, 2000 crates: unconditional_reconcile+hierarchy p50 = 10.55 ms | healthy GET /api/logs/hierarchy p50 = 0.92 ms | direct warm build_logs_hierarchy p50 = 0.62 ms | speedup = 11.4x
100 shifts, 20000 crates: unconditional_reconcile+hierarchy p50 = 72.95 ms | healthy GET /api/logs/hierarchy p50 = 0.91 ms | direct warm build_logs_hierarchy p50 = 0.64 ms | speedup = 79.8x
test bench_concurrent_stats_and_sse_under_blocking_io ... BEFORE (sync on 1-worker Tokio): /api/stats p50=0.43ms p95=0.50ms max=120.70ms | loop_gap max=131.66ms
AFTER  (offloaded on 1-worker):  /api/stats p50=0.41ms p95=0.92ms max=1.27ms | loop_gap max=22.34ms
test bench_logs_hierarchy_180_day_cache_speedup ... 180-day synthetic archive (540 shifts, 270,000 rows): uncached median = 68.17 ms, warm cached median = 3.36 ms, speedup = 20.3x
test bench_wal_pool_and_narrow_csv ... POSTFIX rows=10000 exported=10005 scan_ms=8.65 writes=9 avg_write_ms=0.17 max_write_ms=0.30
POSTFIX rows=50000 exported=50005 scan_ms=35.99 writes=21 avg_write_ms=0.14 max_write_ms=0.30
POSTFIX rows=100000 exported=100005 scan_ms=69.76 writes=37 avg_write_ms=0.12 max_write_ms=0.32
test benchmark_300_roi_frames_1_to_4_crates_4_variants ... crates=1: F=50 -> 0.203ms, F=150 -> 0.461ms, F=300 -> 0.684ms (300/50 ratio=3.37x)
crates=2: F=50 -> 0.189ms, F=150 -> 0.595ms, F=300 -> 1.379ms (300/50 ratio=7.31x)
crates=3: F=50 -> 0.273ms, F=150 -> 0.825ms, F=300 -> 1.945ms (300/50 ratio=7.13x)
crates=4: F=50 -> 0.367ms, F=150 -> 1.076ms, F=300 -> 2.801ms (300/50 ratio=7.63x)
test bench_100_synthetic_textured_frames ... update_gray_160x120: 2.117 ms/frame (target < 6.0 ms)
ConveyorMotionDetector::update (1280x720 BGR): 3.050 ms/frame (target < 7.0 ms)
test bench_flush_auto_log_exits_50_crates_concurrent_load ... BENCH flush_auto_log_exits (50x 1280x720 crates, manual_ok=141, csv_ok=260): p50=0.030 ms | p95=0.051 ms | p99=0.102 ms | max=0.102 ms | frame_drops(>33.33ms)=0
test burst_128_crate_exits_drains_batched_without_journal_pause ... BENCH 128-crate burst: live_total=1155.7ms (dir_syncs=128, journal_paused=0) | outbox_push_8x16=1.8ms | outbox_drain_128=20.3ms (dir_syncs=8)
test video_file_5mp_nvdec_multi_loop_soak ... 5MP NVDEC soak: mode=NVDEC epochs=[0, 1, 2] final_epoch=3 total_cuda=270 frames_per_loop=[90, 90, 90] rss_kb_per_loop=[158776, 158868, 158880] elapsed=0.79s
5MP NVDEC soak RSS drift (loop 1 -> loop 3): +0.07%
HUD Overlay Benchmark (1280x720, 2 crates, 24 packet pills, 100 frames)
Implementation               |  Mean (ms) |   P95 (ms)
--------------------------------------------------------
BEFORE (uncached + f32)      |      1.169 |      1.189
AFTER  (cached + int LUT)    |      0.249 |      0.261
Speedup: 4.69x | Glyph cache entries: 148 | Steady-state rasterizations: 0
JPEG Fan-Out Benchmark (100 frames x 64 KiB payload)
Subs   | Implementation     |  Mean (us) |   P95 (us) |  Bytes / frame |  Allocs/fr
----------------------------------------------------------------------------------
1      | BEFORE (Condvar)   |       15.2 |       18.6 |          66027 |       4.01
1      | AFTER  (watch)     |       16.6 |       26.5 |          65648 |       2.01
----------------------------------------------------------------------------------
8      | BEFORE (Condvar)   |       55.3 |       73.9 |         528165 |      31.99
8      | AFTER  (watch)     |       18.8 |       25.5 |          65648 |       2.01
----------------------------------------------------------------------------------
32     | BEFORE (Condvar)   |      189.5 |      266.3 |        2112630 |     127.69
32     | AFTER  (watch)     |       18.5 |       25.4 |          65648 |       2.01
----------------------------------------------------------------------------------
PASS: O(1) allocation verified (1 sub: 65648 B/frame, 32 subs: 65648 B/frame)
```

The 128-exit synthetic live-paced case still performed 128 directory syncs, versus 8 when pending work was already present in 16-entry groups. Budget steady-state durability accordingly. Do not delay individual exits to force batching. The watch implementation had worse single-subscriber p95 in this repeat (26.5 vs 18.6 µs) while retaining its allocation and multi-subscriber advantage. Test repeated paired runs before further changes.

**REPRODUCED — SQLite 3.53.1 scratch EXPLAIN QUERY PLAN.** Extracted schema and indexes from [db.rs:230–301](../rust_backend/crates/aavin-store/src/db.rs#L230-L301) into an empty temporary database. Plans depend on cardinality and SQLite build. No live statistics or WAL inspection via SQLite.

| Statement | Planner detail |
|---|---|
| Recent crates [db.rs:570](../rust_backend/crates/aavin-store/src/db.rs#L570), shift export [db.rs:742](../rust_backend/crates/aavin-store/src/db.rs#L742) | SEARCH crates USING INDEX idx_crates_shift_id (shift_id=?) |
| Recent alerts [db.rs:607](../rust_backend/crates/aavin-store/src/db.rs#L607) | SEARCH alerts USING INDEX idx_alerts_shift_id (shift_id=?) |
| Two IDs in grouped lookup [db.rs:653](../rust_backend/crates/aavin-store/src/db.rs#L653) | SEARCH crates USING INDEX idx_crates_crate_id_created (crate_id=?) + USE TEMP B-TREE FOR ORDER BY |
| Entire export [db.rs:750](../rust_backend/crates/aavin-store/src/db.rs#L750) | SCAN crates |
| Active shift [db.rs:327](../rust_backend/crates/aavin-store/src/db.rs#L327) | SCAN shifts |

Repeat on skewed synthetic data after ANALYZE, including 400 IDs, before adding indexes. Full export must visit all rows. Extra indexes increase WAL and write costs.

### Python, static checks and configuration

Python 3.11.18, pytest 9.2.0, Ruff 0.17.8, Bandit 1.9.4. The scope follows [ci.yml:47–66](../.github/workflows/ci.yml#L47-L66). Run these commands only in a disposable copy with no production environment inherited.

```bash
targets=(web_dashboard/*.py tests/*.py scripts/*.py Aavin_Vision_Portable/ aavin_deployment_package/)
ruff check --select E9,F63,F7,F82 "${targets[@]}"
ruff check --select E,W,F,B,UP,SIM "${targets[@]}"
python -m compileall -q web_dashboard scripts tests Aavin_Vision_Portable aavin_deployment_package
python -m pytest -v tests/
bandit -r web_dashboard scripts Aavin_Vision_Portable aavin_deployment_package -f json
scripts=(*.sh scripts/*.sh Aavin_Vision_Portable/*.sh)
for f in "${scripts[@]}"; do bash -n "$f" || exit 1; done
shellcheck -S error "${scripts[@]}"
shellcheck -f json "${scripts[@]}"
```

- Ruff CI exit 0, 0 diagnostics. Expanded rules exit 1, **2,163** diagnostics (2,144 initially). compileall exit 0, silent. Pytest **79 passed in 37.75s** (74 in 34.25 s initially).
- Bandit exit 1, 13,408 LOC, **106** reports, 104 low, 2 medium B608, 0 high and 0 scan errors. CI high-only [security.yml:94](../.github/workflows/security.yml#L94) would miss the entire set. Classify false positives individually.
- pip-audit 2.10.1 `--disable-pip --no-deps -r` on the initial tree against temporary installed public direct pins from root + dev (13), portable (4) and deployment (3). Each exit 1, “Found 1 known vulnerability in 1 package”, Pillow 13.0.0, CVE-2026-137940 as returned by this tool. Same advisory repeated, ignored by [security.yml:51–57](../.github/workflows/security.yml#L51-L57). Audit warned about unhashed pins. **NOT VERIFIED** final updated requirement resolution, transitives, absent opencv-python, current remediation status, hosted CodeQL, npm audit and cargo audit.
- Gitleaks 8.30.1 verified against workflow checksum, `gitleaks dir --redact --config .gitleaks.toml .` on tracked archive. Exit 0, scanned ~27633540 bytes (27.63 MB) in 1.65s at 206fec4, “no leaks found”. **NOT VERIFIED** history scan and ignored runtime content. No secrets were requested for inspection.
- bash -n 12/12 successful. ShellCheck 0.11.0 error gate exit 0, default six SC2034. `systemd-analyze verify` on a path-substituted temporary copy of [aavin-vision.service:1–40](../aavin-vision.service#L1-L40) exited 0. This does not exercise the installed sandbox. All five Rust fixture JSONs, metadata model_metadata.json and class_labels.yaml and four frontend JSONs parsed successfully.


### Frontend release and profiler

**REPRODUCED.** Node 22.23.4, npm 10.9.9, Vite 8.4.4, Vitest 5.1.2. In each scratch frontend, `npm run build` ran `tsc --noEmit && vite build` with 2,611 modules, exit 0, **0 TypeScript/Vite warnings**. Tracked dist matched byte-for-byte on both of these earlier builds. Initial build 678 ms, follow-up 681 ms. `npm test` ran vitest run, 6 files, 23 passed in 2.58 s then 2.56 s. Bundle 3, profiler 1, statsStore memoization 6, kioskAutoReload 6, animated counter 5, deferred overlays 2. Verbose profiler over 20 ticks measured / and /quality at 0 commits and 0 ms each, /monitor 20 commits at 5.81 then 5.32 ms combined. See PERF-09 for interpretation.

Earlier module scripts + preloads, summed bytes and gzip level 6 respectively, were index **324,554 / 104,714** and monitor **277,791 / 89,591**. These exclude images, CSS, fonts and dynamically loaded routes.

**REPRODUCED at 206fec4.** `npm ci --no-audit --no-fund` installed 186 packages in 5 s. Vite 8.4.6, 2,824 modules, 477 ms, exit 0 and zero TypeScript/Vite warnings. Two clean-output builds were byte-identical to each other. Compared with tracked dist, 22 paths only in new build, 24 only in tracked, two differing HTML files. Initial JS raw / gzip-6 bytes now **324,308 / 104,728** for index and **277,611 / 89,696** for monitor. Vitest 6/6 files, **23/23 tests in 2.53 s**. Separate verbose run, / and /quality zero commits at 0 ms, /monitor 20 commits at 5.30 ms. See HEALTH-07.

<details><summary>Exact Vite asset output for the final tree</summary>

```text
dist/index.html                                                      0.71 kB │ gzip:  0.40 kB
dist/monitor.html                                                    0.71 kB │ gzip:  0.41 kB
dist/assets/source-sans-3-greek-ext-wght-normal-BXZfsJY4.woff2       9.74 kB
dist/assets/source-sans-3-vietnamese-wght-normal-BDs68eHQ.woff2     10.36 kB
dist/assets/source-sans-3-cyrillic-ext-wght-normal-c-5QAGAI.woff2   10.73 kB
dist/assets/source-sans-3-greek-wght-normal-Cc-u-6OI.woff2          14.52 kB
dist/assets/source-sans-3-cyrillic-wght-normal-BMDVbyM7.woff2       18.49 kB
dist/assets/source-sans-3-latin-wght-normal-Bo_j9asI.woff2          28.87 kB
dist/assets/source-sans-3-latin-ext-wght-normal-C8iNium2.woff2      60.08 kB
dist/assets/aavin_aalumai_logo-BbWgxYpo.jpg                        119.63 kB
dist/assets/AuditLog-oG8c_fJ0.css                                    2.00 kB │ gzip:  0.69 kB
dist/assets/main-CzgwaYYE.css                                        3.95 kB │ gzip:  0.80 kB
dist/assets/styles-Cvwli8zj.css                                     68.77 kB │ gzip: 13.74 kB
dist/assets/clock-C5c761pe.js                                        0.19 kB │ gzip:  0.18 kB
dist/assets/gauge-DZnOm5GR.js                                        0.20 kB │ gzip:  0.18 kB
dist/assets/refresh-cw-Diown317.js                                   0.55 kB │ gzip:  0.32 kB
dist/assets/motion-provider-DsiRCA7s.js                              1.25 kB │ gzip:  0.66 kB
dist/assets/use-dismiss-DJWICeFC.js                                  2.10 kB │ gzip:  0.91 kB
dist/assets/AnalyticsView-C8vW8TUV.js                                3.49 kB │ gzip:  1.30 kB
dist/assets/dashboard-confirm-dialog-B-9MLoEx.js                     3.91 kB │ gzip:  1.48 kB
dist/assets/SwitchLayoutGroupContext-DEYRijbD.js                     3.99 kB │ gzip:  1.98 kB
dist/assets/QualityControl-DRaXSUVu.js                               4.70 kB │ gzip:  1.79 kB
dist/assets/notification-stack-BOUugj09.js                           7.81 kB │ gzip:  3.09 kB
dist/assets/react-C-yQa3B0.js                                       11.26 kB │ gzip:  4.85 kB
dist/assets/monitor-i_as9cdN.js                                     16.91 kB │ gzip:  5.21 kB
dist/assets/SettingsView-td_RLfcM.js                                23.34 kB │ gzip:  8.31 kB
dist/assets/load-features-BoeVt0FZ.js                               27.85 kB │ gzip: 10.04 kB
dist/assets/dashboard-shell-tabs-rag8DuLZ.js                        28.50 kB │ gzip:  9.64 kB
dist/assets/dist-COzq_O-C.js                                        41.41 kB │ gzip: 13.29 kB
dist/assets/toast-EjEQVFbQ.js                                       44.35 kB │ gzip: 12.72 kB
dist/assets/main-BKGg-VSB.js                                        63.81 kB │ gzip: 20.58 kB
dist/assets/AuditLog-BOs4roD9.js                                    87.24 kB │ gzip: 28.43 kB
dist/assets/motion-features-CEwxNK2x.js                            100.09 kB │ gzip: 33.92 kB
dist/assets/styles-HRtL13RB.js                                     260.49 kB │ gzip: 85.30 kB
```

</details>

<a id="warnings"></a>

### Complete warning ledger

**REPRODUCED.** This ledger is part of HEALTH-01/02. Every location targets the reviewed checkout. Use the implicated function or import at each linked site. The rule labels give the repair class. JSON output was used to retain repeated findings without copying source text.

<details><summary>Complete diagnostics by source location · expand for the repair checklist</summary>


Each line and column below is one report, including same-line repeats. Use the rule code and file to rerun. Messages containing snippets are omitted for data hygiene.

#### Clippy including manifests

- [cv.rs:74](../rust_backend/crates/aavin-track/src/cv.rs#L74) column 24 · float has excessive precision
- [cv.rs:95](../rust_backend/crates/aavin-track/src/cv.rs#L95) column 24 · using `chunks_exact` with a constant chunk size
- [cv.rs:138](../rust_backend/crates/aavin-track/src/cv.rs#L138) column 47 · float has excessive precision
- [cv.rs:1221](../rust_backend/crates/aavin-track/src/cv.rs#L1221) column 1 · this function has too many arguments (9/7)
- [hungarian.rs:76](../rust_backend/crates/aavin-track/src/hungarian.rs#L76) column 14 · the loop variable `j` is used to index `p`
- [regulator.rs:880](../rust_backend/crates/aavin-track/src/regulator.rs#L880) column 47 · very complex type used. Consider factoring parts into `type` definitions
- [segment.rs:195](../rust_backend/crates/aavin-track/src/segment.rs#L195) column 14 · the loop variable `i` is used to index `out`
- [engine.rs:156](../rust_backend/crates/aavin-infer/src/engine.rs#L156) column 1 · this `impl` can be derived
- [engine.rs:733](../rust_backend/crates/aavin-infer/src/engine.rs#L733) column 5 · this function has too many arguments (11/7)
- [refine.rs:93](../rust_backend/crates/aavin-infer/src/refine.rs#L93) column 1 · this function has too many arguments (8/7)
- [refine.rs:193](../rust_backend/crates/aavin-infer/src/refine.rs#L193) column 6 · very complex type used. Consider factoring parts into `type` definitions
- [refine.rs:184](../rust_backend/crates/aavin-infer/src/refine.rs#L184) column 1 · this function has too many arguments (8/7)
- [file.rs:324](../rust_backend/crates/aavin-video/src/file.rs#L324) column 13 · you seem to be trying to use `match` for destructuring a single pattern. Consider using `if let`
- [rtsp.rs:47](../rust_backend/crates/aavin-video/src/rtsp.rs#L47) column 5 · doc list item without indentation
- [golden_parity.rs:30](../rust_backend/crates/aavin-track/tests/golden_parity.rs#L30) column 10 · using `chunks_exact` with a constant chunk size
- [auth.rs:261](../rust_backend/crates/aavin-server/src/auth.rs#L261) column 25 · using `chunks_exact` with a constant chunk size
- [rust_backend/crates/aavin-bench/src/main.rs:205](../rust_backend/crates/aavin-bench/src/main.rs#L205) column 1 · this function has too many arguments (8/7)
- [rust_backend/crates/phase0-spikes/src/main.rs:173](../rust_backend/crates/phase0-spikes/src/main.rs#L173) column 5 · fields `down_shape` and `down_f32_b64` are never read
- [rust_backend/crates/phase0-spikes/src/main.rs:181](../rust_backend/crates/phase0-spikes/src/main.rs#L181) column 5 · field `demo_720p` is never read
- [rust_backend/crates/phase0-spikes/src/main.rs:194](../rust_backend/crates/phase0-spikes/src/main.rs#L194) column 5 · field `frame_idx` is never read
- [rust_backend/crates/phase0-spikes/src/main.rs:200](../rust_backend/crates/phase0-spikes/src/main.rs#L200) column 5 · fields `boxes` and `scores` are never read
- [rust_backend/crates/phase0-spikes/src/main.rs:299](../rust_backend/crates/phase0-spikes/src/main.rs#L299) column 23 · using `chunks_exact_mut` with a constant chunk size
- [rust_backend/crates/phase0-spikes/src/main.rs:326](../rust_backend/crates/phase0-spikes/src/main.rs#L326) column 10 · using `chunks_exact` with a constant chunk size
- [rust_backend/crates/aavin-core/Cargo.toml:9](../rust_backend/crates/aavin-core/Cargo.toml#L9) column 1 · unused dependency `thiserror`
- [rust_backend/crates/aavin-infer/Cargo.toml:11](../rust_backend/crates/aavin-infer/Cargo.toml#L11) column 1 · unused dependency `fast_image_resize`

#### ShellCheck

SC2034 × 6. Positions use one-based line and column.

**`Aavin_Vision_Portable/install_dependencies.sh`**

`SC2034` YELLOW appears unused (1) — [12:1](../Aavin_Vision_Portable/install_dependencies.sh#L12)

**`Aavin_Vision_Portable/system_doctor.sh`**

`SC2034` HAS_NVIDIA_GPU appears unused (1) — [109:9](../Aavin_Vision_Portable/system_doctor.sh#L109)

**`install_dependencies.sh`**

`SC2034` CUDA_VERSION appears unused (1) — [44:1](../install_dependencies.sh#L44)

`SC2034` HAS_NVIDIA_HARDWARE appears unused (1) — [60:13](../install_dependencies.sh#L60)

`SC2034` MISSING_LIBS appears unused (1) — [162:5](../install_dependencies.sh#L162)

**`system_doctor.sh`**

`SC2034` HAS_NVIDIA_GPU appears unused (1) — [109:9](../system_doctor.sh#L109)

#### Bandit

B110 × 75, B603 × 12, B404 × 6, B607 × 6, B101 × 4, B608 × 2, B112 × 1. Positions use one-based line and column.

**`Aavin_Vision_Portable/scripts/aavin_inspector.py`**

`B110` try_except_pass LOW (3) — [34:17](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L34), [36:5](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L36), [155:17](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L155)

**`Aavin_Vision_Portable/scripts/cctv_stream.py`**

`B110` try_except_pass LOW (2) — [217:17](../Aavin_Vision_Portable/scripts/cctv_stream.py#L217), [259:13](../Aavin_Vision_Portable/scripts/cctv_stream.py#L259)

`B404` blacklist LOW (1) — [15:1](../Aavin_Vision_Portable/scripts/cctv_stream.py#L15)

`B603` subprocess_without_shell_equals_true LOW (2) — [128:19](../Aavin_Vision_Portable/scripts/cctv_stream.py#L128), [155:29](../Aavin_Vision_Portable/scripts/cctv_stream.py#L155)

`B607` start_process_with_partial_path LOW (1) — [128:19](../Aavin_Vision_Portable/scripts/cctv_stream.py#L128)

**`Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py`**

`B101` assert_used LOW (2) — [486:5](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L486), [487:5](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L487)

**`Aavin_Vision_Portable/scripts/train_rfdetr_nano.py`**

`B110` try_except_pass LOW (1) — [48:5](../Aavin_Vision_Portable/scripts/train_rfdetr_nano.py#L48)

**`Aavin_Vision_Portable/scripts/train_rfdetr_nano_v2.py`**

`B110` try_except_pass LOW (1) — [60:5](../Aavin_Vision_Portable/scripts/train_rfdetr_nano_v2.py#L60)

**`Aavin_Vision_Portable/web_dashboard/app.py`**

`B110` try_except_pass LOW (13) — [37:1](../Aavin_Vision_Portable/web_dashboard/app.py#L37), [43:1](../Aavin_Vision_Portable/web_dashboard/app.py#L43), [77:17](../Aavin_Vision_Portable/web_dashboard/app.py#L77), [79:5](../Aavin_Vision_Portable/web_dashboard/app.py#L79), [93:1](../Aavin_Vision_Portable/web_dashboard/app.py#L93), [573:17](../Aavin_Vision_Portable/web_dashboard/app.py#L573), [884:13](../Aavin_Vision_Portable/web_dashboard/app.py#L884), [893:13](../Aavin_Vision_Portable/web_dashboard/app.py#L893), [957:13](../Aavin_Vision_Portable/web_dashboard/app.py#L957), [963:17](../Aavin_Vision_Portable/web_dashboard/app.py#L963), [1201:13](../Aavin_Vision_Portable/web_dashboard/app.py#L1201), [1268:25](../Aavin_Vision_Portable/web_dashboard/app.py#L1268), [1991:5](../Aavin_Vision_Portable/web_dashboard/app.py#L1991)

**`aavin_deployment_package/aavin_inspector.py`**

`B110` try_except_pass LOW (3) — [33:17](../aavin_deployment_package/aavin_inspector.py#L33), [35:5](../aavin_deployment_package/aavin_inspector.py#L35), [126:17](../aavin_deployment_package/aavin_inspector.py#L126)

**`aavin_deployment_package/cctv_stream.py`**

`B110` try_except_pass LOW (2) — [218:17](../aavin_deployment_package/cctv_stream.py#L218), [260:13](../aavin_deployment_package/cctv_stream.py#L260)

`B404` blacklist LOW (1) — [15:1](../aavin_deployment_package/cctv_stream.py#L15)

`B603` subprocess_without_shell_equals_true LOW (2) — [129:19](../aavin_deployment_package/cctv_stream.py#L129), [156:29](../aavin_deployment_package/cctv_stream.py#L156)

`B607` start_process_with_partial_path LOW (1) — [129:19](../aavin_deployment_package/cctv_stream.py#L129)

**`scripts/aavin_inspector.py`**

`B110` try_except_pass LOW (3) — [34:17](../scripts/aavin_inspector.py#L34), [36:5](../scripts/aavin_inspector.py#L36), [155:17](../scripts/aavin_inspector.py#L155)

**`scripts/cctv_stream.py`**

`B110` try_except_pass LOW (3) — [199:9](../scripts/cctv_stream.py#L199), [300:17](../scripts/cctv_stream.py#L300), [355:13](../scripts/cctv_stream.py#L355)

`B404` blacklist LOW (1) — [17:1](../scripts/cctv_stream.py#L17)

`B603` subprocess_without_shell_equals_true LOW (3) — [80:13](../scripts/cctv_stream.py#L80), [87:17](../scripts/cctv_stream.py#L87), [231:29](../scripts/cctv_stream.py#L231)

`B607` start_process_with_partial_path LOW (2) — [80:13](../scripts/cctv_stream.py#L80), [87:17](../scripts/cctv_stream.py#L87)

**`scripts/conveyor_crate_tracker.py`**

`B101` assert_used LOW (2) — [527:5](../scripts/conveyor_crate_tracker.py#L527), [528:5](../scripts/conveyor_crate_tracker.py#L528)

`B110` try_except_pass LOW (1) — [118:13](../scripts/conveyor_crate_tracker.py#L118)

**`scripts/train_rfdetr_nano.py`**

`B110` try_except_pass LOW (1) — [48:5](../scripts/train_rfdetr_nano.py#L48)

**`scripts/train_rfdetr_nano_v2.py`**

`B110` try_except_pass LOW (1) — [60:5](../scripts/train_rfdetr_nano_v2.py#L60)

**`web_dashboard/app.py`**

`B110` try_except_pass LOW (32) — [38:1](../web_dashboard/app.py#L38), [44:1](../web_dashboard/app.py#L44), [84:25](../web_dashboard/app.py#L84), [86:5](../web_dashboard/app.py#L86), [100:1](../web_dashboard/app.py#L100), [741:9](../web_dashboard/app.py#L741), [752:13](../web_dashboard/app.py#L752), [756:9](../web_dashboard/app.py#L756), [1053:17](../web_dashboard/app.py#L1053), [2766:13](../web_dashboard/app.py#L2766), [2775:13](../web_dashboard/app.py#L2775), [2940:9](../web_dashboard/app.py#L2940), [2949:17](../web_dashboard/app.py#L2949), [3018:17](../web_dashboard/app.py#L3018), [3024:13](../web_dashboard/app.py#L3024), [3030:17](../web_dashboard/app.py#L3030), [3101:17](../web_dashboard/app.py#L3101), [3156:13](../web_dashboard/app.py#L3156), [3214:9](../web_dashboard/app.py#L3214), [3560:17](../web_dashboard/app.py#L3560), [3566:13](../web_dashboard/app.py#L3566), [3571:13](../web_dashboard/app.py#L3571), [3603:13](../web_dashboard/app.py#L3603), [3690:37](../web_dashboard/app.py#L3690), [3753:25](../web_dashboard/app.py#L3753), [3806:29](../web_dashboard/app.py#L3806), [3939:25](../web_dashboard/app.py#L3939), [5202:9](../web_dashboard/app.py#L5202), [5206:9](../web_dashboard/app.py#L5206), [5218:13](../web_dashboard/app.py#L5218), [5511:13](../web_dashboard/app.py#L5511), [5522:13](../web_dashboard/app.py#L5522)

`B112` try_except_continue LOW (1) — [3309:13](../web_dashboard/app.py#L3309)

`B404` blacklist LOW (2) — [2877:9](../web_dashboard/app.py#L2877), [3068:9](../web_dashboard/app.py#L3068)

`B603` subprocess_without_shell_equals_true LOW (2) — [2907:20](../web_dashboard/app.py#L2907), [3087:25](../web_dashboard/app.py#L3087)

**`web_dashboard/cctv_stream.py`**

`B110` try_except_pass LOW (5) — [233:9](../web_dashboard/cctv_stream.py#L233), [302:13](../web_dashboard/cctv_stream.py#L302), [380:29](../web_dashboard/cctv_stream.py#L380), [432:17](../web_dashboard/cctv_stream.py#L432), [491:13](../web_dashboard/cctv_stream.py#L491)

`B404` blacklist LOW (1) — [17:1](../web_dashboard/cctv_stream.py#L17)

`B603` subprocess_without_shell_equals_true LOW (3) — [103:13](../web_dashboard/cctv_stream.py#L103), [110:17](../web_dashboard/cctv_stream.py#L110), [351:29](../web_dashboard/cctv_stream.py#L351)

`B607` start_process_with_partial_path LOW (2) — [103:13](../web_dashboard/cctv_stream.py#L103), [110:17](../web_dashboard/cctv_stream.py#L110)

**`web_dashboard/db.py`**

`B110` try_except_pass LOW (1) — [712:17](../web_dashboard/db.py#L712)

`B608` hardcoded_sql_expressions MEDIUM (2) — [343:25](../web_dashboard/db.py#L343), [485:25](../web_dashboard/db.py#L485)

**`web_dashboard/shift_logs.py`**

`B110` try_except_pass LOW (3) — [195:5](../web_dashboard/shift_logs.py#L195), [201:5](../web_dashboard/shift_logs.py#L201), [266:17](../web_dashboard/shift_logs.py#L266)

#### Ruff

E501 × 1431, UP006 × 337, UP045 × 111, E402 × 64, SIM105 × 43, W293 × 31, UP035 × 27, B023 × 22, F401 × 18, B905 × 16, B007 × 14, SIM117 × 9, SIM102 × 7, UP015 × 6, F541 × 5, F841 × 4, E702 × 4, SIM115 × 3, SIM103 × 3, UP042 × 2, E731 × 2, SIM910 × 1, B017 × 1, UP037 × 1, UP012 × 1. Positions use one-based line and column.

**`Aavin_Vision_Portable/scripts/aavin_inspector.py`**

`B905` zip-without-explicit-strict (2) — [269:32](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L269), [323:31](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L323)

`E501` line-too-long (46) — [26:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L26), [29:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L29), [75:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L75), [78:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L78), [88:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L88), [96:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L96), [98:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L98), [144:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L144), [145:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L145), [154:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L154), [162:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L162), [163:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L163), [168:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L168), [172:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L172), [197:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L197), [199:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L199), [212:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L212), [239:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L239), [253:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L253), [265:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L265), [288:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L288), [300:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L300), [303:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L303), [306:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L306), [344:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L344), [346:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L346), [363:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L363), [366:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L366), [367:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L367), [373:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L373), [377:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L377), [378:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L378), [384:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L384), [392:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L392), [417:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L417), [422:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L422), [454:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L454), [479:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L479), [509:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L509), [524:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L524), [538:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L538), [557:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L557), [558:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L558), [559:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L559), [560:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L560), [561:89](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L561)

`F541` f-string-missing-placeholders (1) — [429:15](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L429)

`SIM105` suppressible-exception (1) — [32:17](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L32)

`SIM115` open-file-without-context-manager (1) — [414:16](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L414)

`UP006` non-pep585-annotation (5) — [75:66](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L75), [178:45](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L178), [193:40](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L193), [264:6](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L264), [319:6](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L319)

`UP035` deprecated-import (1) — [19:1](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L19)

**`Aavin_Vision_Portable/scripts/cctv_stream.py`**

`E501` line-too-long (12) — [73:89](../Aavin_Vision_Portable/scripts/cctv_stream.py#L73), [114:89](../Aavin_Vision_Portable/scripts/cctv_stream.py#L114), [128:89](../Aavin_Vision_Portable/scripts/cctv_stream.py#L128), [134:89](../Aavin_Vision_Portable/scripts/cctv_stream.py#L134), [137:89](../Aavin_Vision_Portable/scripts/cctv_stream.py#L137), [141:89](../Aavin_Vision_Portable/scripts/cctv_stream.py#L141), [143:89](../Aavin_Vision_Portable/scripts/cctv_stream.py#L143), [154:89](../Aavin_Vision_Portable/scripts/cctv_stream.py#L154), [156:89](../Aavin_Vision_Portable/scripts/cctv_stream.py#L156), [158:89](../Aavin_Vision_Portable/scripts/cctv_stream.py#L158), [174:89](../Aavin_Vision_Portable/scripts/cctv_stream.py#L174), [246:89](../Aavin_Vision_Portable/scripts/cctv_stream.py#L246)

`SIM105` suppressible-exception (2) — [215:17](../Aavin_Vision_Portable/scripts/cctv_stream.py#L215), [257:13](../Aavin_Vision_Portable/scripts/cctv_stream.py#L257)

`UP006` non-pep585-annotation (3) — [55:39](../Aavin_Vision_Portable/scripts/cctv_stream.py#L55), [231:23](../Aavin_Vision_Portable/scripts/cctv_stream.py#L231), [241:28](../Aavin_Vision_Portable/scripts/cctv_stream.py#L241)

`UP035` deprecated-import (1) — [19:1](../Aavin_Vision_Portable/scripts/cctv_stream.py#L19)

`UP045` non-pep604-annotation-optional (7) — [72:28](../Aavin_Vision_Portable/scripts/cctv_stream.py#L72), [95:19](../Aavin_Vision_Portable/scripts/cctv_stream.py#L95), [108:28](../Aavin_Vision_Portable/scripts/cctv_stream.py#L108), [111:20](../Aavin_Vision_Portable/scripts/cctv_stream.py#L111), [192:52](../Aavin_Vision_Portable/scripts/cctv_stream.py#L192), [231:35](../Aavin_Vision_Portable/scripts/cctv_stream.py#L231), [241:34](../Aavin_Vision_Portable/scripts/cctv_stream.py#L241)

`W293` blank-line-with-whitespace (1) — [88:1](../Aavin_Vision_Portable/scripts/cctv_stream.py#L88)

**`Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py`**

`B007` unused-loop-control-variable (2) — [198:20](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L198), [471:9](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L471)

`B905` zip-without-explicit-strict (1) — [172:32](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L172)

`E501` line-too-long (38) — [4:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L4), [5:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L5), [6:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L6), [7:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L7), [64:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L64), [75:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L75), [76:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L76), [77:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L77), [82:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L82), [84:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L84), [90:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L90), [164:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L164), [185:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L185), [253:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L253), [279:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L279), [282:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L282), [287:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L287), [289:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L289), [291:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L291), [294:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L294), [295:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L295), [303:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L303), [321:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L321), [353:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L353), [354:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L354), [390:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L390), [411:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L411), [412:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L412), [421:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L421), [425:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L425), [426:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L426), [427:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L427), [457:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L457), [464:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L464), [465:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L465), [483:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L483), [484:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L484), [488:89](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L488)

`F841` unused-variable (1) — [92:33](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L92)

`UP006` non-pep585-annotation (22) — [42:15](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L42), [44:26](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L44), [44:31](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L44), [48:23](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L48), [64:74](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L64), [148:29](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L148), [155:35](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L155), [155:40](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L155), [163:10](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L163), [169:26](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L169), [169:31](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L169), [170:27](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L170), [195:30](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L195), [249:31](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L249), [263:30](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L263), [263:35](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L263), [353:60](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L353), [353:65](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L353), [353:85](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L353), [384:17](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L384), [384:22](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L384), [385:18](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L385)

`UP035` deprecated-import (3) — [16:1](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L16), [16:1](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L16), [16:1](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L16)

`UP042` manual-str-enum (1) — [22:7](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L22)

`UP045` non-pep604-annotation-optional (1) — [60:25](../Aavin_Vision_Portable/scripts/conveyor_crate_tracker.py#L60)

**`Aavin_Vision_Portable/scripts/gst_worker.py`**

`E402` module-import-not-at-top-of-file (1) — [8:1](../Aavin_Vision_Portable/scripts/gst_worker.py#L8)

`E501` line-too-long (1) — [14:89](../Aavin_Vision_Portable/scripts/gst_worker.py#L14)

**`Aavin_Vision_Portable/scripts/train_rfdetr_nano.py`**

`E501` line-too-long (7) — [56:89](../Aavin_Vision_Portable/scripts/train_rfdetr_nano.py#L56), [57:89](../Aavin_Vision_Portable/scripts/train_rfdetr_nano.py#L57), [74:89](../Aavin_Vision_Portable/scripts/train_rfdetr_nano.py#L74), [83:89](../Aavin_Vision_Portable/scripts/train_rfdetr_nano.py#L83), [87:89](../Aavin_Vision_Portable/scripts/train_rfdetr_nano.py#L87), [91:89](../Aavin_Vision_Portable/scripts/train_rfdetr_nano.py#L91), [124:89](../Aavin_Vision_Portable/scripts/train_rfdetr_nano.py#L124)

`SIM105` suppressible-exception (1) — [45:5](../Aavin_Vision_Portable/scripts/train_rfdetr_nano.py#L45)

**`Aavin_Vision_Portable/scripts/train_rfdetr_nano_v2.py`**

`E501` line-too-long (7) — [68:89](../Aavin_Vision_Portable/scripts/train_rfdetr_nano_v2.py#L68), [69:89](../Aavin_Vision_Portable/scripts/train_rfdetr_nano_v2.py#L69), [70:89](../Aavin_Vision_Portable/scripts/train_rfdetr_nano_v2.py#L70), [90:89](../Aavin_Vision_Portable/scripts/train_rfdetr_nano_v2.py#L90), [94:89](../Aavin_Vision_Portable/scripts/train_rfdetr_nano_v2.py#L94), [98:89](../Aavin_Vision_Portable/scripts/train_rfdetr_nano_v2.py#L98), [108:89](../Aavin_Vision_Portable/scripts/train_rfdetr_nano_v2.py#L108)

`SIM105` suppressible-exception (1) — [57:5](../Aavin_Vision_Portable/scripts/train_rfdetr_nano_v2.py#L57)

**`Aavin_Vision_Portable/web_dashboard/app.py`**

`B007` unused-loop-control-variable (6) — [1381:24](../Aavin_Vision_Portable/web_dashboard/app.py#L1381), [1381:33](../Aavin_Vision_Portable/web_dashboard/app.py#L1381), [1635:17](../Aavin_Vision_Portable/web_dashboard/app.py#L1635), [1648:13](../Aavin_Vision_Portable/web_dashboard/app.py#L1648), [1696:28](../Aavin_Vision_Portable/web_dashboard/app.py#L1696), [1696:37](../Aavin_Vision_Portable/web_dashboard/app.py#L1696)

`B905` zip-without-explicit-strict (1) — [1367:32](../Aavin_Vision_Portable/web_dashboard/app.py#L1367)

`E402` module-import-not-at-top-of-file (23) — [46:1](../Aavin_Vision_Portable/web_dashboard/app.py#L46), [47:1](../Aavin_Vision_Portable/web_dashboard/app.py#L47), [48:1](../Aavin_Vision_Portable/web_dashboard/app.py#L48), [49:1](../Aavin_Vision_Portable/web_dashboard/app.py#L49), [50:1](../Aavin_Vision_Portable/web_dashboard/app.py#L50), [51:1](../Aavin_Vision_Portable/web_dashboard/app.py#L51), [52:1](../Aavin_Vision_Portable/web_dashboard/app.py#L52), [53:1](../Aavin_Vision_Portable/web_dashboard/app.py#L53), [54:1](../Aavin_Vision_Portable/web_dashboard/app.py#L54), [55:1](../Aavin_Vision_Portable/web_dashboard/app.py#L55), [56:1](../Aavin_Vision_Portable/web_dashboard/app.py#L56), [57:1](../Aavin_Vision_Portable/web_dashboard/app.py#L57), [58:1](../Aavin_Vision_Portable/web_dashboard/app.py#L58), [59:1](../Aavin_Vision_Portable/web_dashboard/app.py#L59), [60:1](../Aavin_Vision_Portable/web_dashboard/app.py#L60), [61:1](../Aavin_Vision_Portable/web_dashboard/app.py#L61), [62:1](../Aavin_Vision_Portable/web_dashboard/app.py#L62), [63:1](../Aavin_Vision_Portable/web_dashboard/app.py#L63), [65:1](../Aavin_Vision_Portable/web_dashboard/app.py#L65), [96:1](../Aavin_Vision_Portable/web_dashboard/app.py#L96), [97:1](../Aavin_Vision_Portable/web_dashboard/app.py#L97), [98:1](../Aavin_Vision_Portable/web_dashboard/app.py#L98), [99:1](../Aavin_Vision_Portable/web_dashboard/app.py#L99)

`E501` line-too-long (150) — [15:89](../Aavin_Vision_Portable/web_dashboard/app.py#L15), [16:89](../Aavin_Vision_Portable/web_dashboard/app.py#L16), [69:89](../Aavin_Vision_Portable/web_dashboard/app.py#L69), [72:89](../Aavin_Vision_Portable/web_dashboard/app.py#L72), [96:89](../Aavin_Vision_Portable/web_dashboard/app.py#L96), [164:89](../Aavin_Vision_Portable/web_dashboard/app.py#L164), [169:89](../Aavin_Vision_Portable/web_dashboard/app.py#L169), [182:89](../Aavin_Vision_Portable/web_dashboard/app.py#L182), [188:89](../Aavin_Vision_Portable/web_dashboard/app.py#L188), [249:89](../Aavin_Vision_Portable/web_dashboard/app.py#L249), [445:89](../Aavin_Vision_Portable/web_dashboard/app.py#L445), [482:89](../Aavin_Vision_Portable/web_dashboard/app.py#L482), [539:89](../Aavin_Vision_Portable/web_dashboard/app.py#L539), [549:89](../Aavin_Vision_Portable/web_dashboard/app.py#L549), [562:89](../Aavin_Vision_Portable/web_dashboard/app.py#L562), [564:89](../Aavin_Vision_Portable/web_dashboard/app.py#L564), [572:89](../Aavin_Vision_Portable/web_dashboard/app.py#L572), [575:89](../Aavin_Vision_Portable/web_dashboard/app.py#L575), [586:89](../Aavin_Vision_Portable/web_dashboard/app.py#L586), [587:89](../Aavin_Vision_Portable/web_dashboard/app.py#L587), [588:89](../Aavin_Vision_Portable/web_dashboard/app.py#L588), [596:89](../Aavin_Vision_Portable/web_dashboard/app.py#L596), [598:89](../Aavin_Vision_Portable/web_dashboard/app.py#L598), [599:89](../Aavin_Vision_Portable/web_dashboard/app.py#L599), [603:89](../Aavin_Vision_Portable/web_dashboard/app.py#L603), [604:88](../Aavin_Vision_Portable/web_dashboard/app.py#L604), [605:89](../Aavin_Vision_Portable/web_dashboard/app.py#L605), [612:89](../Aavin_Vision_Portable/web_dashboard/app.py#L612), [615:89](../Aavin_Vision_Portable/web_dashboard/app.py#L615), [617:89](../Aavin_Vision_Portable/web_dashboard/app.py#L617), [632:89](../Aavin_Vision_Portable/web_dashboard/app.py#L632), [640:89](../Aavin_Vision_Portable/web_dashboard/app.py#L640), [641:89](../Aavin_Vision_Portable/web_dashboard/app.py#L641), [647:89](../Aavin_Vision_Portable/web_dashboard/app.py#L647), [666:89](../Aavin_Vision_Portable/web_dashboard/app.py#L666), [677:89](../Aavin_Vision_Portable/web_dashboard/app.py#L677), [680:89](../Aavin_Vision_Portable/web_dashboard/app.py#L680), [683:89](../Aavin_Vision_Portable/web_dashboard/app.py#L683), [693:89](../Aavin_Vision_Portable/web_dashboard/app.py#L693), [699:89](../Aavin_Vision_Portable/web_dashboard/app.py#L699), [707:89](../Aavin_Vision_Portable/web_dashboard/app.py#L707), [709:89](../Aavin_Vision_Portable/web_dashboard/app.py#L709), [732:89](../Aavin_Vision_Portable/web_dashboard/app.py#L732), [739:89](../Aavin_Vision_Portable/web_dashboard/app.py#L739), [742:89](../Aavin_Vision_Portable/web_dashboard/app.py#L742), [743:89](../Aavin_Vision_Portable/web_dashboard/app.py#L743), [744:89](../Aavin_Vision_Portable/web_dashboard/app.py#L744), [746:89](../Aavin_Vision_Portable/web_dashboard/app.py#L746), [747:89](../Aavin_Vision_Portable/web_dashboard/app.py#L747), [748:89](../Aavin_Vision_Portable/web_dashboard/app.py#L748), [752:89](../Aavin_Vision_Portable/web_dashboard/app.py#L752), [814:89](../Aavin_Vision_Portable/web_dashboard/app.py#L814), [819:89](../Aavin_Vision_Portable/web_dashboard/app.py#L819), [906:89](../Aavin_Vision_Portable/web_dashboard/app.py#L906), [950:89](../Aavin_Vision_Portable/web_dashboard/app.py#L950), [987:89](../Aavin_Vision_Portable/web_dashboard/app.py#L987), [1014:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1014), [1045:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1045), [1049:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1049), [1052:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1052), [1055:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1055), [1066:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1066), [1075:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1075), [1094:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1094), [1113:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1113), [1116:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1116), [1131:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1131), [1192:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1192), [1194:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1194), [1209:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1209), [1224:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1224), [1235:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1235), [1246:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1246), [1249:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1249), [1254:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1254), [1258:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1258), [1260:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1260), [1262:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1262), [1263:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1263), [1290:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1290), [1291:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1291), [1307:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1307), [1315:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1315), [1317:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1317), [1318:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1318), [1323:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1323), [1326:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1326), [1330:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1330), [1339:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1339), [1379:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1379), [1419:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1419), [1426:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1426), [1434:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1434), [1460:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1460), [1466:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1466), [1468:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1468), [1483:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1483), [1550:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1550), [1568:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1568), [1569:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1569), [1578:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1578), [1582:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1582), [1588:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1588), [1593:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1593), [1637:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1637), [1670:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1670), [1673:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1673), [1674:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1674), [1685:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1685), [1686:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1686), [1687:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1687), [1690:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1690), [1693:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1693), [1694:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1694), [1707:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1707), [1708:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1708), [1714:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1714), [1715:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1715), [1719:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1719), [1720:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1720), [1750:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1750), [1752:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1752), [1754:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1754), [1756:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1756), [1757:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1757), [1762:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1762), [1767:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1767), [1768:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1768), [1771:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1771), [1797:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1797), [1809:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1809), [1835:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1835), [1845:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1845), [1846:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1846), [1861:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1861), [1915:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1915), [1928:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1928), [1938:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1938), [1971:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1971), [1995:89](../Aavin_Vision_Portable/web_dashboard/app.py#L1995), [2005:89](../Aavin_Vision_Portable/web_dashboard/app.py#L2005), [2018:89](../Aavin_Vision_Portable/web_dashboard/app.py#L2018), [2020:89](../Aavin_Vision_Portable/web_dashboard/app.py#L2020), [2024:89](../Aavin_Vision_Portable/web_dashboard/app.py#L2024), [2062:89](../Aavin_Vision_Portable/web_dashboard/app.py#L2062), [2143:89](../Aavin_Vision_Portable/web_dashboard/app.py#L2143), [2146:89](../Aavin_Vision_Portable/web_dashboard/app.py#L2146), [2153:89](../Aavin_Vision_Portable/web_dashboard/app.py#L2153), [2205:89](../Aavin_Vision_Portable/web_dashboard/app.py#L2205), [2285:89](../Aavin_Vision_Portable/web_dashboard/app.py#L2285)

`E731` lambda-assignment (1) — [253:5](../Aavin_Vision_Portable/web_dashboard/app.py#L253)

`F401` unused-import (3) — [54:8](../Aavin_Vision_Portable/web_dashboard/app.py#L54), [55:8](../Aavin_Vision_Portable/web_dashboard/app.py#L55), [59:8](../Aavin_Vision_Portable/web_dashboard/app.py#L59)

`F841` unused-variable (3) — [1559:13](../Aavin_Vision_Portable/web_dashboard/app.py#L1559), [1560:13](../Aavin_Vision_Portable/web_dashboard/app.py#L1560), [1564:13](../Aavin_Vision_Portable/web_dashboard/app.py#L1564)

`SIM102` collapsible-if (2) — [194:5](../Aavin_Vision_Portable/web_dashboard/app.py#L194), [1835:13](../Aavin_Vision_Portable/web_dashboard/app.py#L1835)

`SIM103` needless-bool (1) — [201:5](../Aavin_Vision_Portable/web_dashboard/app.py#L201)

`SIM105` suppressible-exception (3) — [75:17](../Aavin_Vision_Portable/web_dashboard/app.py#L75), [955:13](../Aavin_Vision_Portable/web_dashboard/app.py#L955), [961:17](../Aavin_Vision_Portable/web_dashboard/app.py#L961)

`SIM910` dict-get-with-none-default (1) — [1821:25](../Aavin_Vision_Portable/web_dashboard/app.py#L1821)

`UP006` non-pep585-annotation (24) — [137:17](../Aavin_Vision_Portable/web_dashboard/app.py#L137), [137:27](../Aavin_Vision_Portable/web_dashboard/app.py#L137), [612:64](../Aavin_Vision_Portable/web_dashboard/app.py#L612), [680:65](../Aavin_Vision_Portable/web_dashboard/app.py#L680), [718:11](../Aavin_Vision_Portable/web_dashboard/app.py#L718), [719:13](../Aavin_Vision_Portable/web_dashboard/app.py#L719), [757:22](../Aavin_Vision_Portable/web_dashboard/app.py#L757), [763:27](../Aavin_Vision_Portable/web_dashboard/app.py#L763), [763:32](../Aavin_Vision_Portable/web_dashboard/app.py#L763), [765:10](../Aavin_Vision_Portable/web_dashboard/app.py#L765), [765:15](../Aavin_Vision_Portable/web_dashboard/app.py#L765), [859:28](../Aavin_Vision_Portable/web_dashboard/app.py#L859), [859:45](../Aavin_Vision_Portable/web_dashboard/app.py#L859), [870:34](../Aavin_Vision_Portable/web_dashboard/app.py#L870), [870:39](../Aavin_Vision_Portable/web_dashboard/app.py#L870), [946:28](../Aavin_Vision_Portable/web_dashboard/app.py#L946), [1065:40](../Aavin_Vision_Portable/web_dashboard/app.py#L1065), [1364:10](../Aavin_Vision_Portable/web_dashboard/app.py#L1364), [1364:15](../Aavin_Vision_Portable/web_dashboard/app.py#L1364), [1545:10](../Aavin_Vision_Portable/web_dashboard/app.py#L1545), [1545:28](../Aavin_Vision_Portable/web_dashboard/app.py#L1545), [1809:48](../Aavin_Vision_Portable/web_dashboard/app.py#L1809), [1845:34](../Aavin_Vision_Portable/web_dashboard/app.py#L1845), [1845:80](../Aavin_Vision_Portable/web_dashboard/app.py#L1845)

`UP015` redundant-open-modes (1) — [2280:30](../Aavin_Vision_Portable/web_dashboard/app.py#L2280)

`UP035` deprecated-import (3) — [63:1](../Aavin_Vision_Portable/web_dashboard/app.py#L63), [63:1](../Aavin_Vision_Portable/web_dashboard/app.py#L63), [63:1](../Aavin_Vision_Portable/web_dashboard/app.py#L63)

`UP045` non-pep604-annotation-optional (6) — [219:44](../Aavin_Vision_Portable/web_dashboard/app.py#L219), [482:73](../Aavin_Vision_Portable/web_dashboard/app.py#L482), [912:28](../Aavin_Vision_Portable/web_dashboard/app.py#L912), [946:34](../Aavin_Vision_Portable/web_dashboard/app.py#L946), [970:22](../Aavin_Vision_Portable/web_dashboard/app.py#L970), [974:34](../Aavin_Vision_Portable/web_dashboard/app.py#L974)

`W293` blank-line-with-whitespace (16) — [363:1](../Aavin_Vision_Portable/web_dashboard/app.py#L363), [371:1](../Aavin_Vision_Portable/web_dashboard/app.py#L371), [389:1](../Aavin_Vision_Portable/web_dashboard/app.py#L389), [413:1](../Aavin_Vision_Portable/web_dashboard/app.py#L413), [417:1](../Aavin_Vision_Portable/web_dashboard/app.py#L417), [422:1](../Aavin_Vision_Portable/web_dashboard/app.py#L422), [444:1](../Aavin_Vision_Portable/web_dashboard/app.py#L444), [725:1](../Aavin_Vision_Portable/web_dashboard/app.py#L725), [740:1](../Aavin_Vision_Portable/web_dashboard/app.py#L740), [780:1](../Aavin_Vision_Portable/web_dashboard/app.py#L780), [977:1](../Aavin_Vision_Portable/web_dashboard/app.py#L977), [980:1](../Aavin_Vision_Portable/web_dashboard/app.py#L980), [985:1](../Aavin_Vision_Portable/web_dashboard/app.py#L985), [1051:1](../Aavin_Vision_Portable/web_dashboard/app.py#L1051), [1208:1](../Aavin_Vision_Portable/web_dashboard/app.py#L1208), [2229:1](../Aavin_Vision_Portable/web_dashboard/app.py#L2229)

**`aavin_deployment_package/aavin_inspector.py`**

`B905` zip-without-explicit-strict (1) — [238:31](../aavin_deployment_package/aavin_inspector.py#L238)

`E501` line-too-long (37) — [25:89](../aavin_deployment_package/aavin_inspector.py#L25), [28:89](../aavin_deployment_package/aavin_inspector.py#L28), [115:89](../aavin_deployment_package/aavin_inspector.py#L115), [116:89](../aavin_deployment_package/aavin_inspector.py#L116), [125:89](../aavin_deployment_package/aavin_inspector.py#L125), [133:89](../aavin_deployment_package/aavin_inspector.py#L133), [134:89](../aavin_deployment_package/aavin_inspector.py#L134), [139:89](../aavin_deployment_package/aavin_inspector.py#L139), [143:89](../aavin_deployment_package/aavin_inspector.py#L143), [168:89](../aavin_deployment_package/aavin_inspector.py#L168), [170:89](../aavin_deployment_package/aavin_inspector.py#L170), [183:89](../aavin_deployment_package/aavin_inspector.py#L183), [210:89](../aavin_deployment_package/aavin_inspector.py#L210), [239:89](../aavin_deployment_package/aavin_inspector.py#L239), [251:89](../aavin_deployment_package/aavin_inspector.py#L251), [271:89](../aavin_deployment_package/aavin_inspector.py#L271), [272:89](../aavin_deployment_package/aavin_inspector.py#L272), [275:89](../aavin_deployment_package/aavin_inspector.py#L275), [276:89](../aavin_deployment_package/aavin_inspector.py#L276), [282:89](../aavin_deployment_package/aavin_inspector.py#L282), [286:89](../aavin_deployment_package/aavin_inspector.py#L286), [287:89](../aavin_deployment_package/aavin_inspector.py#L287), [293:89](../aavin_deployment_package/aavin_inspector.py#L293), [295:89](../aavin_deployment_package/aavin_inspector.py#L295), [301:89](../aavin_deployment_package/aavin_inspector.py#L301), [326:89](../aavin_deployment_package/aavin_inspector.py#L326), [331:89](../aavin_deployment_package/aavin_inspector.py#L331), [371:89](../aavin_deployment_package/aavin_inspector.py#L371), [396:89](../aavin_deployment_package/aavin_inspector.py#L396), [426:89](../aavin_deployment_package/aavin_inspector.py#L426), [441:89](../aavin_deployment_package/aavin_inspector.py#L441), [455:89](../aavin_deployment_package/aavin_inspector.py#L455), [462:89](../aavin_deployment_package/aavin_inspector.py#L462), [463:89](../aavin_deployment_package/aavin_inspector.py#L463), [464:89](../aavin_deployment_package/aavin_inspector.py#L464), [465:89](../aavin_deployment_package/aavin_inspector.py#L465), [466:89](../aavin_deployment_package/aavin_inspector.py#L466)

`F541` f-string-missing-placeholders (1) — [346:15](../aavin_deployment_package/aavin_inspector.py#L346)

`SIM105` suppressible-exception (1) — [31:17](../aavin_deployment_package/aavin_inspector.py#L31)

`SIM115` open-file-without-context-manager (1) — [323:16](../aavin_deployment_package/aavin_inspector.py#L323)

`UP006` non-pep585-annotation (3) — [149:45](../aavin_deployment_package/aavin_inspector.py#L149), [164:40](../aavin_deployment_package/aavin_inspector.py#L164), [233:6](../aavin_deployment_package/aavin_inspector.py#L233)

`UP035` deprecated-import (1) — [18:1](../aavin_deployment_package/aavin_inspector.py#L18)

**`aavin_deployment_package/cctv_stream.py`**

`E501` line-too-long (12) — [74:89](../aavin_deployment_package/cctv_stream.py#L74), [115:89](../aavin_deployment_package/cctv_stream.py#L115), [129:89](../aavin_deployment_package/cctv_stream.py#L129), [135:89](../aavin_deployment_package/cctv_stream.py#L135), [138:89](../aavin_deployment_package/cctv_stream.py#L138), [142:89](../aavin_deployment_package/cctv_stream.py#L142), [144:89](../aavin_deployment_package/cctv_stream.py#L144), [155:89](../aavin_deployment_package/cctv_stream.py#L155), [157:89](../aavin_deployment_package/cctv_stream.py#L157), [159:89](../aavin_deployment_package/cctv_stream.py#L159), [175:89](../aavin_deployment_package/cctv_stream.py#L175), [247:89](../aavin_deployment_package/cctv_stream.py#L247)

`SIM105` suppressible-exception (2) — [216:17](../aavin_deployment_package/cctv_stream.py#L216), [258:13](../aavin_deployment_package/cctv_stream.py#L258)

`UP006` non-pep585-annotation (3) — [56:39](../aavin_deployment_package/cctv_stream.py#L56), [232:23](../aavin_deployment_package/cctv_stream.py#L232), [242:28](../aavin_deployment_package/cctv_stream.py#L242)

`UP035` deprecated-import (1) — [19:1](../aavin_deployment_package/cctv_stream.py#L19)

`UP045` non-pep604-annotation-optional (7) — [73:28](../aavin_deployment_package/cctv_stream.py#L73), [96:19](../aavin_deployment_package/cctv_stream.py#L96), [109:28](../aavin_deployment_package/cctv_stream.py#L109), [112:20](../aavin_deployment_package/cctv_stream.py#L112), [193:52](../aavin_deployment_package/cctv_stream.py#L193), [232:35](../aavin_deployment_package/cctv_stream.py#L232), [242:34](../aavin_deployment_package/cctv_stream.py#L242)

`W293` blank-line-with-whitespace (1) — [89:1](../aavin_deployment_package/cctv_stream.py#L89)

**`aavin_deployment_package/gst_worker.py`**

`E402` module-import-not-at-top-of-file (1) — [8:1](../aavin_deployment_package/gst_worker.py#L8)

`E501` line-too-long (1) — [14:89](../aavin_deployment_package/gst_worker.py#L14)

**`scripts/aavin_inspector.py`**

`B905` zip-without-explicit-strict (2) — [269:32](../scripts/aavin_inspector.py#L269), [323:31](../scripts/aavin_inspector.py#L323)

`E501` line-too-long (46) — [26:89](../scripts/aavin_inspector.py#L26), [29:89](../scripts/aavin_inspector.py#L29), [75:89](../scripts/aavin_inspector.py#L75), [78:89](../scripts/aavin_inspector.py#L78), [88:89](../scripts/aavin_inspector.py#L88), [96:89](../scripts/aavin_inspector.py#L96), [98:89](../scripts/aavin_inspector.py#L98), [144:89](../scripts/aavin_inspector.py#L144), [145:89](../scripts/aavin_inspector.py#L145), [154:89](../scripts/aavin_inspector.py#L154), [162:89](../scripts/aavin_inspector.py#L162), [163:89](../scripts/aavin_inspector.py#L163), [168:89](../scripts/aavin_inspector.py#L168), [172:89](../scripts/aavin_inspector.py#L172), [197:89](../scripts/aavin_inspector.py#L197), [199:89](../scripts/aavin_inspector.py#L199), [212:89](../scripts/aavin_inspector.py#L212), [239:89](../scripts/aavin_inspector.py#L239), [253:89](../scripts/aavin_inspector.py#L253), [265:89](../scripts/aavin_inspector.py#L265), [288:89](../scripts/aavin_inspector.py#L288), [300:89](../scripts/aavin_inspector.py#L300), [303:89](../scripts/aavin_inspector.py#L303), [306:89](../scripts/aavin_inspector.py#L306), [344:89](../scripts/aavin_inspector.py#L344), [346:89](../scripts/aavin_inspector.py#L346), [363:89](../scripts/aavin_inspector.py#L363), [366:89](../scripts/aavin_inspector.py#L366), [367:89](../scripts/aavin_inspector.py#L367), [373:89](../scripts/aavin_inspector.py#L373), [377:89](../scripts/aavin_inspector.py#L377), [378:89](../scripts/aavin_inspector.py#L378), [384:89](../scripts/aavin_inspector.py#L384), [392:89](../scripts/aavin_inspector.py#L392), [417:89](../scripts/aavin_inspector.py#L417), [422:89](../scripts/aavin_inspector.py#L422), [454:89](../scripts/aavin_inspector.py#L454), [479:89](../scripts/aavin_inspector.py#L479), [509:89](../scripts/aavin_inspector.py#L509), [524:89](../scripts/aavin_inspector.py#L524), [538:89](../scripts/aavin_inspector.py#L538), [557:89](../scripts/aavin_inspector.py#L557), [558:89](../scripts/aavin_inspector.py#L558), [559:89](../scripts/aavin_inspector.py#L559), [560:89](../scripts/aavin_inspector.py#L560), [561:89](../scripts/aavin_inspector.py#L561)

`F541` f-string-missing-placeholders (1) — [429:15](../scripts/aavin_inspector.py#L429)

`SIM105` suppressible-exception (1) — [32:17](../scripts/aavin_inspector.py#L32)

`SIM115` open-file-without-context-manager (1) — [414:16](../scripts/aavin_inspector.py#L414)

`UP006` non-pep585-annotation (5) — [75:66](../scripts/aavin_inspector.py#L75), [178:45](../scripts/aavin_inspector.py#L178), [193:40](../scripts/aavin_inspector.py#L193), [264:6](../scripts/aavin_inspector.py#L264), [319:6](../scripts/aavin_inspector.py#L319)

`UP035` deprecated-import (1) — [19:1](../scripts/aavin_inspector.py#L19)

**`scripts/benchmark_gpu_replay.py`**

`B023` function-uses-loop-variable (1) — [70:21](../scripts/benchmark_gpu_replay.py#L70)

`E501` line-too-long (14) — [17:89](../scripts/benchmark_gpu_replay.py#L17), [18:89](../scripts/benchmark_gpu_replay.py#L18), [24:89](../scripts/benchmark_gpu_replay.py#L24), [32:89](../scripts/benchmark_gpu_replay.py#L32), [35:89](../scripts/benchmark_gpu_replay.py#L35), [36:89](../scripts/benchmark_gpu_replay.py#L36), [52:89](../scripts/benchmark_gpu_replay.py#L52), [70:89](../scripts/benchmark_gpu_replay.py#L70), [84:89](../scripts/benchmark_gpu_replay.py#L84), [94:89](../scripts/benchmark_gpu_replay.py#L94), [96:89](../scripts/benchmark_gpu_replay.py#L96), [98:89](../scripts/benchmark_gpu_replay.py#L98), [99:89](../scripts/benchmark_gpu_replay.py#L99), [102:89](../scripts/benchmark_gpu_replay.py#L102)

**`scripts/cctv_stream.py`**

`E501` line-too-long (18) — [29:89](../scripts/cctv_stream.py#L29), [80:89](../scripts/cctv_stream.py#L80), [87:89](../scripts/cctv_stream.py#L87), [128:89](../scripts/cctv_stream.py#L128), [179:89](../scripts/cctv_stream.py#L179), [203:89](../scripts/cctv_stream.py#L203), [208:89](../scripts/cctv_stream.py#L208), [209:89](../scripts/cctv_stream.py#L209), [217:89](../scripts/cctv_stream.py#L217), [227:89](../scripts/cctv_stream.py#L227), [230:89](../scripts/cctv_stream.py#L230), [232:89](../scripts/cctv_stream.py#L232), [234:89](../scripts/cctv_stream.py#L234), [244:89](../scripts/cctv_stream.py#L244), [253:89](../scripts/cctv_stream.py#L253), [328:89](../scripts/cctv_stream.py#L328), [333:89](../scripts/cctv_stream.py#L333), [340:89](../scripts/cctv_stream.py#L340)

`SIM105` suppressible-exception (1) — [353:13](../scripts/cctv_stream.py#L353)

`UP006` non-pep585-annotation (7) — [46:29](../scripts/cctv_stream.py#L46), [62:30](../scripts/cctv_stream.py#L62), [68:66](../scripts/cctv_stream.py#L68), [111:39](../scripts/cctv_stream.py#L111), [313:23](../scripts/cctv_stream.py#L313), [323:28](../scripts/cctv_stream.py#L323), [330:32](../scripts/cctv_stream.py#L330)

`UP035` deprecated-import (3) — [21:1](../scripts/cctv_stream.py#L21), [21:1](../scripts/cctv_stream.py#L21), [21:1](../scripts/cctv_stream.py#L21)

`UP045` non-pep604-annotation-optional (8) — [46:20](../scripts/cctv_stream.py#L46), [127:28](../scripts/cctv_stream.py#L127), [155:19](../scripts/cctv_stream.py#L155), [168:28](../scripts/cctv_stream.py#L168), [171:20](../scripts/cctv_stream.py#L171), [274:52](../scripts/cctv_stream.py#L274), [313:35](../scripts/cctv_stream.py#L313), [323:34](../scripts/cctv_stream.py#L323)

`W293` blank-line-with-whitespace (1) — [143:1](../scripts/cctv_stream.py#L143)

**`scripts/conveyor_crate_tracker.py`**

`B007` unused-loop-control-variable (2) — [235:20](../scripts/conveyor_crate_tracker.py#L235), [512:9](../scripts/conveyor_crate_tracker.py#L512)

`B905` zip-without-explicit-strict (1) — [209:32](../scripts/conveyor_crate_tracker.py#L209)

`E501` line-too-long (44) — [4:89](../scripts/conveyor_crate_tracker.py#L4), [5:89](../scripts/conveyor_crate_tracker.py#L5), [6:89](../scripts/conveyor_crate_tracker.py#L6), [7:89](../scripts/conveyor_crate_tracker.py#L7), [77:89](../scripts/conveyor_crate_tracker.py#L77), [78:89](../scripts/conveyor_crate_tracker.py#L78), [79:89](../scripts/conveyor_crate_tracker.py#L79), [83:89](../scripts/conveyor_crate_tracker.py#L83), [95:89](../scripts/conveyor_crate_tracker.py#L95), [96:89](../scripts/conveyor_crate_tracker.py#L96), [98:89](../scripts/conveyor_crate_tracker.py#L98), [100:89](../scripts/conveyor_crate_tracker.py#L100), [109:89](../scripts/conveyor_crate_tracker.py#L109), [116:89](../scripts/conveyor_crate_tracker.py#L116), [117:89](../scripts/conveyor_crate_tracker.py#L117), [131:89](../scripts/conveyor_crate_tracker.py#L131), [182:89](../scripts/conveyor_crate_tracker.py#L182), [201:89](../scripts/conveyor_crate_tracker.py#L201), [222:89](../scripts/conveyor_crate_tracker.py#L222), [290:89](../scripts/conveyor_crate_tracker.py#L290), [316:89](../scripts/conveyor_crate_tracker.py#L316), [319:89](../scripts/conveyor_crate_tracker.py#L319), [324:89](../scripts/conveyor_crate_tracker.py#L324), [326:89](../scripts/conveyor_crate_tracker.py#L326), [328:89](../scripts/conveyor_crate_tracker.py#L328), [331:89](../scripts/conveyor_crate_tracker.py#L331), [332:89](../scripts/conveyor_crate_tracker.py#L332), [340:89](../scripts/conveyor_crate_tracker.py#L340), [362:89](../scripts/conveyor_crate_tracker.py#L362), [394:89](../scripts/conveyor_crate_tracker.py#L394), [395:89](../scripts/conveyor_crate_tracker.py#L395), [431:89](../scripts/conveyor_crate_tracker.py#L431), [452:89](../scripts/conveyor_crate_tracker.py#L452), [453:89](../scripts/conveyor_crate_tracker.py#L453), [462:89](../scripts/conveyor_crate_tracker.py#L462), [466:89](../scripts/conveyor_crate_tracker.py#L466), [467:89](../scripts/conveyor_crate_tracker.py#L467), [468:89](../scripts/conveyor_crate_tracker.py#L468), [498:89](../scripts/conveyor_crate_tracker.py#L498), [505:89](../scripts/conveyor_crate_tracker.py#L505), [506:89](../scripts/conveyor_crate_tracker.py#L506), [524:89](../scripts/conveyor_crate_tracker.py#L524), [525:89](../scripts/conveyor_crate_tracker.py#L525), [529:89](../scripts/conveyor_crate_tracker.py#L529)

`UP006` non-pep585-annotation (20) — [44:15](../scripts/conveyor_crate_tracker.py#L44), [50:23](../scripts/conveyor_crate_tracker.py#L50), [72:30](../scripts/conveyor_crate_tracker.py#L72), [74:33](../scripts/conveyor_crate_tracker.py#L74), [74:38](../scripts/conveyor_crate_tracker.py#L74), [185:29](../scripts/conveyor_crate_tracker.py#L185), [200:10](../scripts/conveyor_crate_tracker.py#L200), [206:26](../scripts/conveyor_crate_tracker.py#L206), [206:31](../scripts/conveyor_crate_tracker.py#L206), [207:27](../scripts/conveyor_crate_tracker.py#L207), [232:30](../scripts/conveyor_crate_tracker.py#L232), [286:31](../scripts/conveyor_crate_tracker.py#L286), [300:30](../scripts/conveyor_crate_tracker.py#L300), [300:35](../scripts/conveyor_crate_tracker.py#L300), [394:60](../scripts/conveyor_crate_tracker.py#L394), [394:65](../scripts/conveyor_crate_tracker.py#L394), [394:85](../scripts/conveyor_crate_tracker.py#L394), [425:17](../scripts/conveyor_crate_tracker.py#L425), [425:22](../scripts/conveyor_crate_tracker.py#L425), [426:18](../scripts/conveyor_crate_tracker.py#L426)

`UP035` deprecated-import (3) — [18:1](../scripts/conveyor_crate_tracker.py#L18), [18:1](../scripts/conveyor_crate_tracker.py#L18), [18:1](../scripts/conveyor_crate_tracker.py#L18)

`UP042` manual-str-enum (1) — [24:7](../scripts/conveyor_crate_tracker.py#L24)

`UP045` non-pep604-annotation-optional (4) — [64:25](../scripts/conveyor_crate_tracker.py#L64), [73:13](../scripts/conveyor_crate_tracker.py#L73), [74:24](../scripts/conveyor_crate_tracker.py#L74), [176:26](../scripts/conveyor_crate_tracker.py#L176)

**`scripts/deploy_aavin_inspector.py`**

`B905` zip-without-explicit-strict (1) — [96:58](../scripts/deploy_aavin_inspector.py#L96)

`E501` line-too-long (10) — [29:89](../scripts/deploy_aavin_inspector.py#L29), [81:89](../scripts/deploy_aavin_inspector.py#L81), [87:89](../scripts/deploy_aavin_inspector.py#L87), [96:89](../scripts/deploy_aavin_inspector.py#L96), [97:89](../scripts/deploy_aavin_inspector.py#L97), [98:89](../scripts/deploy_aavin_inspector.py#L98), [121:89](../scripts/deploy_aavin_inspector.py#L121), [126:89](../scripts/deploy_aavin_inspector.py#L126), [131:89](../scripts/deploy_aavin_inspector.py#L131), [132:89](../scripts/deploy_aavin_inspector.py#L132)

`F401` unused-import (1) — [12:8](../scripts/deploy_aavin_inspector.py#L12)

**`scripts/evaluate_rfdetr.py`**

`E501` line-too-long (2) — [22:89](../scripts/evaluate_rfdetr.py#L22), [66:89](../scripts/evaluate_rfdetr.py#L66)

`F401` unused-import (1) — [6:8](../scripts/evaluate_rfdetr.py#L6)

`F541` f-string-missing-placeholders (2) — [44:11](../scripts/evaluate_rfdetr.py#L44), [46:11](../scripts/evaluate_rfdetr.py#L46)

**`scripts/export_rfdetr.py`**

`E501` line-too-long (2) — [19:89](../scripts/export_rfdetr.py#L19), [69:89](../scripts/export_rfdetr.py#L69)

**`scripts/gst_worker.py`**

`E402` module-import-not-at-top-of-file (1) — [8:1](../scripts/gst_worker.py#L8)

`E501` line-too-long (1) — [14:89](../scripts/gst_worker.py#L14)

**`scripts/recorder.py`**

`E501` line-too-long (3) — [52:89](../scripts/recorder.py#L52), [94:89](../scripts/recorder.py#L94), [105:89](../scripts/recorder.py#L105)

**`scripts/train_rfdetr_nano.py`**

`E501` line-too-long (7) — [56:89](../scripts/train_rfdetr_nano.py#L56), [57:89](../scripts/train_rfdetr_nano.py#L57), [74:89](../scripts/train_rfdetr_nano.py#L74), [83:89](../scripts/train_rfdetr_nano.py#L83), [87:89](../scripts/train_rfdetr_nano.py#L87), [91:89](../scripts/train_rfdetr_nano.py#L91), [124:89](../scripts/train_rfdetr_nano.py#L124)

`SIM105` suppressible-exception (1) — [45:5](../scripts/train_rfdetr_nano.py#L45)

**`scripts/train_rfdetr_nano_v2.py`**

`E501` line-too-long (7) — [68:89](../scripts/train_rfdetr_nano_v2.py#L68), [69:89](../scripts/train_rfdetr_nano_v2.py#L69), [70:89](../scripts/train_rfdetr_nano_v2.py#L70), [90:89](../scripts/train_rfdetr_nano_v2.py#L90), [94:89](../scripts/train_rfdetr_nano_v2.py#L94), [98:89](../scripts/train_rfdetr_nano_v2.py#L98), [108:89](../scripts/train_rfdetr_nano_v2.py#L108)

`SIM105` suppressible-exception (1) — [57:5](../scripts/train_rfdetr_nano_v2.py#L57)

**`tests/conftest.py`**

`E501` line-too-long (2) — [1:89](../tests/conftest.py#L1), [21:89](../tests/conftest.py#L21)

`F401` unused-import (1) — [7:21](../tests/conftest.py#L7)

`SIM105` suppressible-exception (1) — [27:17](../tests/conftest.py#L27)

**`tests/export_golden_fixtures.py`**

`B023` function-uses-loop-variable (1) — [531:61](../tests/export_golden_fixtures.py#L531)

`E501` line-too-long (48) — [36:89](../tests/export_golden_fixtures.py#L36), [78:89](../tests/export_golden_fixtures.py#L78), [91:89](../tests/export_golden_fixtures.py#L91), [94:89](../tests/export_golden_fixtures.py#L94), [96:89](../tests/export_golden_fixtures.py#L96), [99:89](../tests/export_golden_fixtures.py#L99), [105:89](../tests/export_golden_fixtures.py#L105), [146:89](../tests/export_golden_fixtures.py#L146), [155:89](../tests/export_golden_fixtures.py#L155), [173:89](../tests/export_golden_fixtures.py#L173), [177:89](../tests/export_golden_fixtures.py#L177), [223:89](../tests/export_golden_fixtures.py#L223), [226:89](../tests/export_golden_fixtures.py#L226), [228:89](../tests/export_golden_fixtures.py#L228), [234:89](../tests/export_golden_fixtures.py#L234), [236:89](../tests/export_golden_fixtures.py#L236), [248:89](../tests/export_golden_fixtures.py#L248), [254:89](../tests/export_golden_fixtures.py#L254), [257:89](../tests/export_golden_fixtures.py#L257), [268:89](../tests/export_golden_fixtures.py#L268), [270:89](../tests/export_golden_fixtures.py#L270), [271:89](../tests/export_golden_fixtures.py#L271), [272:89](../tests/export_golden_fixtures.py#L272), [275:89](../tests/export_golden_fixtures.py#L275), [284:89](../tests/export_golden_fixtures.py#L284), [287:89](../tests/export_golden_fixtures.py#L287), [292:89](../tests/export_golden_fixtures.py#L292), [314:89](../tests/export_golden_fixtures.py#L314), [315:89](../tests/export_golden_fixtures.py#L315), [358:89](../tests/export_golden_fixtures.py#L358), [363:89](../tests/export_golden_fixtures.py#L363), [368:89](../tests/export_golden_fixtures.py#L368), [375:89](../tests/export_golden_fixtures.py#L375), [395:89](../tests/export_golden_fixtures.py#L395), [404:89](../tests/export_golden_fixtures.py#L404), [425:89](../tests/export_golden_fixtures.py#L425), [429:89](../tests/export_golden_fixtures.py#L429), [439:89](../tests/export_golden_fixtures.py#L439), [445:89](../tests/export_golden_fixtures.py#L445), [448:89](../tests/export_golden_fixtures.py#L448), [450:89](../tests/export_golden_fixtures.py#L450), [469:89](../tests/export_golden_fixtures.py#L469), [486:89](../tests/export_golden_fixtures.py#L486), [507:89](../tests/export_golden_fixtures.py#L507), [508:89](../tests/export_golden_fixtures.py#L508), [561:89](../tests/export_golden_fixtures.py#L561), [562:89](../tests/export_golden_fixtures.py#L562), [575:89](../tests/export_golden_fixtures.py#L575)

`E702` multiple-statements-on-one-line-semicolon (4) — [249:26](../tests/export_golden_fixtures.py#L249), [249:42](../tests/export_golden_fixtures.py#L249), [255:30](../tests/export_golden_fixtures.py#L255), [255:46](../tests/export_golden_fixtures.py#L255)

**`tests/test_audit_remediation.py`**

`B017` assert-raises-exception-or-base-exception (1) — [278:18](../tests/test_audit_remediation.py#L278)

`B023` function-uses-loop-variable (5) — [276:71](../tests/test_audit_remediation.py#L276), [1134:17](../tests/test_audit_remediation.py#L1134), [1135:17](../tests/test_audit_remediation.py#L1135), [1136:40](../tests/test_audit_remediation.py#L1136), [1181:13](../tests/test_audit_remediation.py#L1181)

`E501` line-too-long (104) — [17:89](../tests/test_audit_remediation.py#L17), [40:89](../tests/test_audit_remediation.py#L40), [65:89](../tests/test_audit_remediation.py#L65), [66:89](../tests/test_audit_remediation.py#L66), [88:89](../tests/test_audit_remediation.py#L88), [100:89](../tests/test_audit_remediation.py#L100), [146:89](../tests/test_audit_remediation.py#L146), [162:89](../tests/test_audit_remediation.py#L162), [164:89](../tests/test_audit_remediation.py#L164), [189:89](../tests/test_audit_remediation.py#L189), [203:89](../tests/test_audit_remediation.py#L203), [215:89](../tests/test_audit_remediation.py#L215), [222:89](../tests/test_audit_remediation.py#L222), [245:89](../tests/test_audit_remediation.py#L245), [317:89](../tests/test_audit_remediation.py#L317), [339:89](../tests/test_audit_remediation.py#L339), [345:89](../tests/test_audit_remediation.py#L345), [352:89](../tests/test_audit_remediation.py#L352), [356:89](../tests/test_audit_remediation.py#L356), [359:89](../tests/test_audit_remediation.py#L359), [362:89](../tests/test_audit_remediation.py#L362), [365:89](../tests/test_audit_remediation.py#L365), [390:89](../tests/test_audit_remediation.py#L390), [412:89](../tests/test_audit_remediation.py#L412), [417:89](../tests/test_audit_remediation.py#L417), [430:89](../tests/test_audit_remediation.py#L430), [452:89](../tests/test_audit_remediation.py#L452), [580:89](../tests/test_audit_remediation.py#L580), [612:89](../tests/test_audit_remediation.py#L612), [630:89](../tests/test_audit_remediation.py#L630), [633:89](../tests/test_audit_remediation.py#L633), [684:89](../tests/test_audit_remediation.py#L684), [688:89](../tests/test_audit_remediation.py#L688), [692:89](../tests/test_audit_remediation.py#L692), [693:89](../tests/test_audit_remediation.py#L693), [694:89](../tests/test_audit_remediation.py#L694), [701:89](../tests/test_audit_remediation.py#L701), [703:89](../tests/test_audit_remediation.py#L703), [718:89](../tests/test_audit_remediation.py#L718), [719:89](../tests/test_audit_remediation.py#L719), [720:89](../tests/test_audit_remediation.py#L720), [721:89](../tests/test_audit_remediation.py#L721), [722:89](../tests/test_audit_remediation.py#L722), [733:89](../tests/test_audit_remediation.py#L733), [745:89](../tests/test_audit_remediation.py#L745), [748:89](../tests/test_audit_remediation.py#L748), [756:89](../tests/test_audit_remediation.py#L756), [758:89](../tests/test_audit_remediation.py#L758), [765:89](../tests/test_audit_remediation.py#L765), [767:89](../tests/test_audit_remediation.py#L767), [768:89](../tests/test_audit_remediation.py#L768), [769:89](../tests/test_audit_remediation.py#L769), [789:89](../tests/test_audit_remediation.py#L789), [794:89](../tests/test_audit_remediation.py#L794), [795:89](../tests/test_audit_remediation.py#L795), [815:89](../tests/test_audit_remediation.py#L815), [820:89](../tests/test_audit_remediation.py#L820), [825:89](../tests/test_audit_remediation.py#L825), [828:89](../tests/test_audit_remediation.py#L828), [834:89](../tests/test_audit_remediation.py#L834), [844:89](../tests/test_audit_remediation.py#L844), [872:89](../tests/test_audit_remediation.py#L872), [876:89](../tests/test_audit_remediation.py#L876), [877:89](../tests/test_audit_remediation.py#L877), [879:89](../tests/test_audit_remediation.py#L879), [880:89](../tests/test_audit_remediation.py#L880), [885:89](../tests/test_audit_remediation.py#L885), [888:89](../tests/test_audit_remediation.py#L888), [890:89](../tests/test_audit_remediation.py#L890), [896:89](../tests/test_audit_remediation.py#L896), [915:89](../tests/test_audit_remediation.py#L915), [968:89](../tests/test_audit_remediation.py#L968), [982:89](../tests/test_audit_remediation.py#L982), [1019:89](../tests/test_audit_remediation.py#L1019), [1044:89](../tests/test_audit_remediation.py#L1044), [1045:89](../tests/test_audit_remediation.py#L1045), [1051:89](../tests/test_audit_remediation.py#L1051), [1065:89](../tests/test_audit_remediation.py#L1065), [1068:89](../tests/test_audit_remediation.py#L1068), [1084:89](../tests/test_audit_remediation.py#L1084), [1085:89](../tests/test_audit_remediation.py#L1085), [1094:89](../tests/test_audit_remediation.py#L1094), [1095:89](../tests/test_audit_remediation.py#L1095), [1097:89](../tests/test_audit_remediation.py#L1097), [1104:89](../tests/test_audit_remediation.py#L1104), [1196:89](../tests/test_audit_remediation.py#L1196), [1202:89](../tests/test_audit_remediation.py#L1202), [1210:89](../tests/test_audit_remediation.py#L1210), [1212:89](../tests/test_audit_remediation.py#L1212), [1233:89](../tests/test_audit_remediation.py#L1233), [1235:89](../tests/test_audit_remediation.py#L1235), [1248:89](../tests/test_audit_remediation.py#L1248), [1255:89](../tests/test_audit_remediation.py#L1255), [1274:89](../tests/test_audit_remediation.py#L1274), [1276:89](../tests/test_audit_remediation.py#L1276), [1312:89](../tests/test_audit_remediation.py#L1312), [1316:89](../tests/test_audit_remediation.py#L1316), [1319:89](../tests/test_audit_remediation.py#L1319), [1327:89](../tests/test_audit_remediation.py#L1327), [1330:89](../tests/test_audit_remediation.py#L1330), [1337:89](../tests/test_audit_remediation.py#L1337), [1340:89](../tests/test_audit_remediation.py#L1340), [1347:89](../tests/test_audit_remediation.py#L1347), [1350:89](../tests/test_audit_remediation.py#L1350)

`F401` unused-import (2) — [734:12](../tests/test_audit_remediation.py#L734), [1055:12](../tests/test_audit_remediation.py#L1055)

**`tests/test_h9_h10_h11.py`**

`E501` line-too-long (10) — [1:89](../tests/test_h9_h10_h11.py#L1), [19:89](../tests/test_h9_h10_h11.py#L19), [21:89](../tests/test_h9_h10_h11.py#L21), [40:89](../tests/test_h9_h10_h11.py#L40), [112:89](../tests/test_h9_h10_h11.py#L112), [122:89](../tests/test_h9_h10_h11.py#L122), [131:89](../tests/test_h9_h10_h11.py#L131), [137:89](../tests/test_h9_h10_h11.py#L137), [179:89](../tests/test_h9_h10_h11.py#L179), [184:89](../tests/test_h9_h10_h11.py#L184)

**`tests/test_production_pipeline.py`**

`E402` module-import-not-at-top-of-file (3) — [30:1](../tests/test_production_pipeline.py#L30), [31:1](../tests/test_production_pipeline.py#L31), [32:1](../tests/test_production_pipeline.py#L32)

`E501` line-too-long (106) — [31:89](../tests/test_production_pipeline.py#L31), [78:89](../tests/test_production_pipeline.py#L78), [79:89](../tests/test_production_pipeline.py#L79), [80:89](../tests/test_production_pipeline.py#L80), [86:89](../tests/test_production_pipeline.py#L86), [88:89](../tests/test_production_pipeline.py#L88), [99:89](../tests/test_production_pipeline.py#L99), [175:89](../tests/test_production_pipeline.py#L175), [176:89](../tests/test_production_pipeline.py#L176), [238:89](../tests/test_production_pipeline.py#L238), [254:89](../tests/test_production_pipeline.py#L254), [264:89](../tests/test_production_pipeline.py#L264), [267:89](../tests/test_production_pipeline.py#L267), [270:89](../tests/test_production_pipeline.py#L270), [278:89](../tests/test_production_pipeline.py#L278), [301:89](../tests/test_production_pipeline.py#L301), [334:89](../tests/test_production_pipeline.py#L334), [338:89](../tests/test_production_pipeline.py#L338), [384:89](../tests/test_production_pipeline.py#L384), [396:89](../tests/test_production_pipeline.py#L396), [402:89](../tests/test_production_pipeline.py#L402), [413:89](../tests/test_production_pipeline.py#L413), [422:89](../tests/test_production_pipeline.py#L422), [452:89](../tests/test_production_pipeline.py#L452), [465:89](../tests/test_production_pipeline.py#L465), [469:89](../tests/test_production_pipeline.py#L469), [470:89](../tests/test_production_pipeline.py#L470), [475:89](../tests/test_production_pipeline.py#L475), [481:89](../tests/test_production_pipeline.py#L481), [483:89](../tests/test_production_pipeline.py#L483), [485:89](../tests/test_production_pipeline.py#L485), [489:89](../tests/test_production_pipeline.py#L489), [490:89](../tests/test_production_pipeline.py#L490), [494:89](../tests/test_production_pipeline.py#L494), [499:89](../tests/test_production_pipeline.py#L499), [530:89](../tests/test_production_pipeline.py#L530), [537:89](../tests/test_production_pipeline.py#L537), [561:89](../tests/test_production_pipeline.py#L561), [567:89](../tests/test_production_pipeline.py#L567), [575:89](../tests/test_production_pipeline.py#L575), [589:89](../tests/test_production_pipeline.py#L589), [596:89](../tests/test_production_pipeline.py#L596), [620:89](../tests/test_production_pipeline.py#L620), [625:89](../tests/test_production_pipeline.py#L625), [626:89](../tests/test_production_pipeline.py#L626), [640:89](../tests/test_production_pipeline.py#L640), [680:89](../tests/test_production_pipeline.py#L680), [702:89](../tests/test_production_pipeline.py#L702), [706:89](../tests/test_production_pipeline.py#L706), [707:89](../tests/test_production_pipeline.py#L707), [715:89](../tests/test_production_pipeline.py#L715), [718:89](../tests/test_production_pipeline.py#L718), [720:89](../tests/test_production_pipeline.py#L720), [725:89](../tests/test_production_pipeline.py#L725), [744:89](../tests/test_production_pipeline.py#L744), [761:89](../tests/test_production_pipeline.py#L761), [786:89](../tests/test_production_pipeline.py#L786), [787:89](../tests/test_production_pipeline.py#L787), [803:89](../tests/test_production_pipeline.py#L803), [804:89](../tests/test_production_pipeline.py#L804), [820:89](../tests/test_production_pipeline.py#L820), [821:89](../tests/test_production_pipeline.py#L821), [868:89](../tests/test_production_pipeline.py#L868), [880:89](../tests/test_production_pipeline.py#L880), [881:89](../tests/test_production_pipeline.py#L881), [951:89](../tests/test_production_pipeline.py#L951), [966:89](../tests/test_production_pipeline.py#L966), [970:89](../tests/test_production_pipeline.py#L970), [991:89](../tests/test_production_pipeline.py#L991), [1016:89](../tests/test_production_pipeline.py#L1016), [1023:89](../tests/test_production_pipeline.py#L1023), [1024:89](../tests/test_production_pipeline.py#L1024), [1028:89](../tests/test_production_pipeline.py#L1028), [1029:89](../tests/test_production_pipeline.py#L1029), [1036:89](../tests/test_production_pipeline.py#L1036), [1044:89](../tests/test_production_pipeline.py#L1044), [1047:89](../tests/test_production_pipeline.py#L1047), [1083:89](../tests/test_production_pipeline.py#L1083), [1084:89](../tests/test_production_pipeline.py#L1084), [1091:89](../tests/test_production_pipeline.py#L1091), [1105:89](../tests/test_production_pipeline.py#L1105), [1112:89](../tests/test_production_pipeline.py#L1112), [1134:89](../tests/test_production_pipeline.py#L1134), [1137:89](../tests/test_production_pipeline.py#L1137), [1138:89](../tests/test_production_pipeline.py#L1138), [1146:89](../tests/test_production_pipeline.py#L1146), [1151:89](../tests/test_production_pipeline.py#L1151), [1155:89](../tests/test_production_pipeline.py#L1155), [1158:89](../tests/test_production_pipeline.py#L1158), [1166:89](../tests/test_production_pipeline.py#L1166), [1167:89](../tests/test_production_pipeline.py#L1167), [1199:89](../tests/test_production_pipeline.py#L1199), [1255:89](../tests/test_production_pipeline.py#L1255), [1274:89](../tests/test_production_pipeline.py#L1274), [1277:89](../tests/test_production_pipeline.py#L1277), [1296:89](../tests/test_production_pipeline.py#L1296), [1322:89](../tests/test_production_pipeline.py#L1322), [1331:89](../tests/test_production_pipeline.py#L1331), [1333:89](../tests/test_production_pipeline.py#L1333), [1353:89](../tests/test_production_pipeline.py#L1353), [1382:89](../tests/test_production_pipeline.py#L1382), [1393:89](../tests/test_production_pipeline.py#L1393), [1411:89](../tests/test_production_pipeline.py#L1411), [1466:89](../tests/test_production_pipeline.py#L1466), [1469:89](../tests/test_production_pipeline.py#L1469), [1476:89](../tests/test_production_pipeline.py#L1476)

`F401` unused-import (1) — [13:8](../tests/test_production_pipeline.py#L13)

**`tests/test_rtsp_credential_masking.py`**

`B023` function-uses-loop-variable (4) — [92:21](../tests/test_rtsp_credential_masking.py#L92), [93:21](../tests/test_rtsp_credential_masking.py#L93), [94:44](../tests/test_rtsp_credential_masking.py#L94), [131:17](../tests/test_rtsp_credential_masking.py#L131)

`E501` line-too-long (7) — [39:89](../tests/test_rtsp_credential_masking.py#L39), [63:89](../tests/test_rtsp_credential_masking.py#L63), [138:89](../tests/test_rtsp_credential_masking.py#L138), [192:89](../tests/test_rtsp_credential_masking.py#L192), [207:89](../tests/test_rtsp_credential_masking.py#L207), [241:89](../tests/test_rtsp_credential_masking.py#L241), [286:89](../tests/test_rtsp_credential_masking.py#L286)

`F401` unused-import (2) — [6:8](../tests/test_rtsp_credential_masking.py#L6), [7:8](../tests/test_rtsp_credential_masking.py#L7)

`SIM117` multiple-with-statements (1) — [134:13](../tests/test_rtsp_credential_masking.py#L134)

**`tests/test_security_codeql_fixes.py`**

`E501` line-too-long (8) — [77:89](../tests/test_security_codeql_fixes.py#L77), [86:89](../tests/test_security_codeql_fixes.py#L86), [97:89](../tests/test_security_codeql_fixes.py#L97), [101:89](../tests/test_security_codeql_fixes.py#L101), [108:89](../tests/test_security_codeql_fixes.py#L108), [174:89](../tests/test_security_codeql_fixes.py#L174), [247:89](../tests/test_security_codeql_fixes.py#L247), [255:89](../tests/test_security_codeql_fixes.py#L255)

`F401` unused-import (3) — [5:8](../tests/test_security_codeql_fixes.py#L5), [12:8](../tests/test_security_codeql_fixes.py#L12), [16:8](../tests/test_security_codeql_fixes.py#L16)

**`tests/test_shift_logs.py`**

`E402` module-import-not-at-top-of-file (1) — [14:1](../tests/test_shift_logs.py#L14)

`E501` line-too-long (27) — [27:89](../tests/test_shift_logs.py#L27), [30:89](../tests/test_shift_logs.py#L30), [31:89](../tests/test_shift_logs.py#L31), [43:89](../tests/test_shift_logs.py#L43), [111:89](../tests/test_shift_logs.py#L111), [114:89](../tests/test_shift_logs.py#L114), [121:89](../tests/test_shift_logs.py#L121), [130:89](../tests/test_shift_logs.py#L130), [170:89](../tests/test_shift_logs.py#L170), [171:89](../tests/test_shift_logs.py#L171), [174:89](../tests/test_shift_logs.py#L174), [175:89](../tests/test_shift_logs.py#L175), [176:89](../tests/test_shift_logs.py#L176), [179:89](../tests/test_shift_logs.py#L179), [180:89](../tests/test_shift_logs.py#L180), [181:89](../tests/test_shift_logs.py#L181), [186:89](../tests/test_shift_logs.py#L186), [187:89](../tests/test_shift_logs.py#L187), [188:89](../tests/test_shift_logs.py#L188), [191:89](../tests/test_shift_logs.py#L191), [193:89](../tests/test_shift_logs.py#L193), [211:89](../tests/test_shift_logs.py#L211), [212:89](../tests/test_shift_logs.py#L212), [217:89](../tests/test_shift_logs.py#L217), [218:89](../tests/test_shift_logs.py#L218), [221:89](../tests/test_shift_logs.py#L221), [222:89](../tests/test_shift_logs.py#L222)

**`web_dashboard/app.py`**

`B007` unused-loop-control-variable (4) — [4584:24](../web_dashboard/app.py#L4584), [4584:33](../web_dashboard/app.py#L4584), [4944:32](../web_dashboard/app.py#L4944), [4944:41](../web_dashboard/app.py#L4944)

`B023` function-uses-loop-variable (10) — [4163:27](../web_dashboard/app.py#L4163), [4164:27](../web_dashboard/app.py#L4164), [4165:25](../web_dashboard/app.py#L4165), [4166:25](../web_dashboard/app.py#L4166), [4178:30](../web_dashboard/app.py#L4178), [4178:44](../web_dashboard/app.py#L4178), [4178:54](../web_dashboard/app.py#L4178), [4178:68](../web_dashboard/app.py#L4178), [4180:58](../web_dashboard/app.py#L4180), [5552:108](../web_dashboard/app.py#L5552)

`B905` zip-without-explicit-strict (6) — [1471:23](../web_dashboard/app.py#L1471), [2288:25](../web_dashboard/app.py#L2288), [4167:35](../web_dashboard/app.py#L4167), [4408:29](../web_dashboard/app.py#L4408), [4459:25](../web_dashboard/app.py#L4459), [4570:32](../web_dashboard/app.py#L4570)

`E402` module-import-not-at-top-of-file (33) — [47:1](../web_dashboard/app.py#L47), [48:1](../web_dashboard/app.py#L48), [49:1](../web_dashboard/app.py#L49), [50:1](../web_dashboard/app.py#L50), [51:1](../web_dashboard/app.py#L51), [52:1](../web_dashboard/app.py#L52), [53:1](../web_dashboard/app.py#L53), [54:1](../web_dashboard/app.py#L54), [55:1](../web_dashboard/app.py#L55), [56:1](../web_dashboard/app.py#L56), [57:1](../web_dashboard/app.py#L57), [58:1](../web_dashboard/app.py#L58), [59:1](../web_dashboard/app.py#L59), [60:1](../web_dashboard/app.py#L60), [61:1](../web_dashboard/app.py#L61), [62:1](../web_dashboard/app.py#L62), [63:1](../web_dashboard/app.py#L63), [64:1](../web_dashboard/app.py#L64), [65:1](../web_dashboard/app.py#L65), [66:1](../web_dashboard/app.py#L66), [67:1](../web_dashboard/app.py#L67), [68:1](../web_dashboard/app.py#L68), [70:1](../web_dashboard/app.py#L70), [103:1](../web_dashboard/app.py#L103), [104:1](../web_dashboard/app.py#L104), [105:1](../web_dashboard/app.py#L105), [106:1](../web_dashboard/app.py#L106), [107:1](../web_dashboard/app.py#L107), [291:1](../web_dashboard/app.py#L291), [292:1](../web_dashboard/app.py#L292), [293:1](../web_dashboard/app.py#L293), [5492:1](../web_dashboard/app.py#L5492), [5493:1](../web_dashboard/app.py#L5493)

`E501` line-too-long (525) — [15:89](../web_dashboard/app.py#L15), [16:89](../web_dashboard/app.py#L16), [74:89](../web_dashboard/app.py#L74), [77:89](../web_dashboard/app.py#L77), [103:89](../web_dashboard/app.py#L103), [142:89](../web_dashboard/app.py#L142), [156:89](../web_dashboard/app.py#L156), [170:89](../web_dashboard/app.py#L170), [174:89](../web_dashboard/app.py#L174), [179:89](../web_dashboard/app.py#L179), [180:89](../web_dashboard/app.py#L180), [211:89](../web_dashboard/app.py#L211), [216:89](../web_dashboard/app.py#L216), [229:89](../web_dashboard/app.py#L229), [235:89](../web_dashboard/app.py#L235), [292:89](../web_dashboard/app.py#L292), [313:89](../web_dashboard/app.py#L313), [333:89](../web_dashboard/app.py#L333), [344:89](../web_dashboard/app.py#L344), [399:89](../web_dashboard/app.py#L399), [444:89](../web_dashboard/app.py#L444), [650:89](../web_dashboard/app.py#L650), [665:89](../web_dashboard/app.py#L665), [666:89](../web_dashboard/app.py#L666), [671:89](../web_dashboard/app.py#L671), [673:89](../web_dashboard/app.py#L673), [675:89](../web_dashboard/app.py#L675), [681:89](../web_dashboard/app.py#L681), [686:89](../web_dashboard/app.py#L686), [693:89](../web_dashboard/app.py#L693), [721:89](../web_dashboard/app.py#L721), [740:89](../web_dashboard/app.py#L740), [744:89](../web_dashboard/app.py#L744), [871:89](../web_dashboard/app.py#L871), [885:89](../web_dashboard/app.py#L885), [903:89](../web_dashboard/app.py#L903), [915:89](../web_dashboard/app.py#L915), [980:89](../web_dashboard/app.py#L980), [989:89](../web_dashboard/app.py#L989), [990:89](../web_dashboard/app.py#L990), [997:89](../web_dashboard/app.py#L997), [1007:89](../web_dashboard/app.py#L1007), [1016:89](../web_dashboard/app.py#L1016), [1022:89](../web_dashboard/app.py#L1022), [1024:89](../web_dashboard/app.py#L1024), [1042:89](../web_dashboard/app.py#L1042), [1044:89](../web_dashboard/app.py#L1044), [1052:89](../web_dashboard/app.py#L1052), [1055:89](../web_dashboard/app.py#L1055), [1066:89](../web_dashboard/app.py#L1066), [1067:89](../web_dashboard/app.py#L1067), [1068:89](../web_dashboard/app.py#L1068), [1076:89](../web_dashboard/app.py#L1076), [1078:89](../web_dashboard/app.py#L1078), [1079:89](../web_dashboard/app.py#L1079), [1081:88](../web_dashboard/app.py#L1081), [1082:89](../web_dashboard/app.py#L1082), [1090:89](../web_dashboard/app.py#L1090), [1119:89](../web_dashboard/app.py#L1119), [1122:89](../web_dashboard/app.py#L1122), [1126:89](../web_dashboard/app.py#L1126), [1152:89](../web_dashboard/app.py#L1152), [1153:89](../web_dashboard/app.py#L1153), [1156:89](../web_dashboard/app.py#L1156), [1160:89](../web_dashboard/app.py#L1160), [1176:89](../web_dashboard/app.py#L1176), [1178:89](../web_dashboard/app.py#L1178), [1182:89](../web_dashboard/app.py#L1182), [1194:89](../web_dashboard/app.py#L1194), [1196:89](../web_dashboard/app.py#L1196), [1212:89](../web_dashboard/app.py#L1212), [1227:89](../web_dashboard/app.py#L1227), [1234:89](../web_dashboard/app.py#L1234), [1249:89](../web_dashboard/app.py#L1249), [1256:89](../web_dashboard/app.py#L1256), [1283:89](../web_dashboard/app.py#L1283), [1285:89](../web_dashboard/app.py#L1285), [1286:89](../web_dashboard/app.py#L1286), [1287:89](../web_dashboard/app.py#L1287), [1289:89](../web_dashboard/app.py#L1289), [1307:89](../web_dashboard/app.py#L1307), [1338:89](../web_dashboard/app.py#L1338), [1340:89](../web_dashboard/app.py#L1340), [1347:89](../web_dashboard/app.py#L1347), [1352:89](../web_dashboard/app.py#L1352), [1359:89](../web_dashboard/app.py#L1359), [1362:89](../web_dashboard/app.py#L1362), [1369:89](../web_dashboard/app.py#L1369), [1371:89](../web_dashboard/app.py#L1371), [1382:89](../web_dashboard/app.py#L1382), [1398:89](../web_dashboard/app.py#L1398), [1400:89](../web_dashboard/app.py#L1400), [1410:89](../web_dashboard/app.py#L1410), [1411:89](../web_dashboard/app.py#L1411), [1438:89](../web_dashboard/app.py#L1438), [1439:89](../web_dashboard/app.py#L1439), [1440:89](../web_dashboard/app.py#L1440), [1446:89](../web_dashboard/app.py#L1446), [1447:89](../web_dashboard/app.py#L1447), [1479:89](../web_dashboard/app.py#L1479), [1518:89](../web_dashboard/app.py#L1518), [1519:89](../web_dashboard/app.py#L1519), [1520:89](../web_dashboard/app.py#L1520), [1535:89](../web_dashboard/app.py#L1535), [1542:89](../web_dashboard/app.py#L1542), [1543:89](../web_dashboard/app.py#L1543), [1545:89](../web_dashboard/app.py#L1545), [1547:89](../web_dashboard/app.py#L1547), [1566:89](../web_dashboard/app.py#L1566), [1579:89](../web_dashboard/app.py#L1579), [1580:89](../web_dashboard/app.py#L1580), [1643:89](../web_dashboard/app.py#L1643), [1644:89](../web_dashboard/app.py#L1644), [1686:89](../web_dashboard/app.py#L1686), [1696:89](../web_dashboard/app.py#L1696), [1698:89](../web_dashboard/app.py#L1698), [1729:89](../web_dashboard/app.py#L1729), [1733:89](../web_dashboard/app.py#L1733), [1734:89](../web_dashboard/app.py#L1734), [1748:89](../web_dashboard/app.py#L1748), [1768:89](../web_dashboard/app.py#L1768), [1780:89](../web_dashboard/app.py#L1780), [1781:89](../web_dashboard/app.py#L1781), [1792:89](../web_dashboard/app.py#L1792), [1823:89](../web_dashboard/app.py#L1823), [1852:89](../web_dashboard/app.py#L1852), [1861:89](../web_dashboard/app.py#L1861), [1870:89](../web_dashboard/app.py#L1870), [1872:89](../web_dashboard/app.py#L1872), [1873:89](../web_dashboard/app.py#L1873), [1875:89](../web_dashboard/app.py#L1875), [1899:89](../web_dashboard/app.py#L1899), [1900:89](../web_dashboard/app.py#L1900), [1905:89](../web_dashboard/app.py#L1905), [1910:89](../web_dashboard/app.py#L1910), [1912:89](../web_dashboard/app.py#L1912), [1913:89](../web_dashboard/app.py#L1913), [1914:89](../web_dashboard/app.py#L1914), [1926:89](../web_dashboard/app.py#L1926), [1927:89](../web_dashboard/app.py#L1927), [1931:89](../web_dashboard/app.py#L1931), [1945:89](../web_dashboard/app.py#L1945), [1953:89](../web_dashboard/app.py#L1953), [1961:89](../web_dashboard/app.py#L1961), [1963:89](../web_dashboard/app.py#L1963), [1970:89](../web_dashboard/app.py#L1970), [1979:89](../web_dashboard/app.py#L1979), [1984:89](../web_dashboard/app.py#L1984), [1992:89](../web_dashboard/app.py#L1992), [1995:89](../web_dashboard/app.py#L1995), [2010:89](../web_dashboard/app.py#L2010), [2016:89](../web_dashboard/app.py#L2016), [2034:89](../web_dashboard/app.py#L2034), [2041:89](../web_dashboard/app.py#L2041), [2059:89](../web_dashboard/app.py#L2059), [2066:89](../web_dashboard/app.py#L2066), [2070:89](../web_dashboard/app.py#L2070), [2084:89](../web_dashboard/app.py#L2084), [2085:89](../web_dashboard/app.py#L2085), [2089:89](../web_dashboard/app.py#L2089), [2091:89](../web_dashboard/app.py#L2091), [2103:89](../web_dashboard/app.py#L2103), [2107:89](../web_dashboard/app.py#L2107), [2109:89](../web_dashboard/app.py#L2109), [2124:89](../web_dashboard/app.py#L2124), [2132:89](../web_dashboard/app.py#L2132), [2159:89](../web_dashboard/app.py#L2159), [2160:89](../web_dashboard/app.py#L2160), [2162:89](../web_dashboard/app.py#L2162), [2166:89](../web_dashboard/app.py#L2166), [2178:89](../web_dashboard/app.py#L2178), [2193:89](../web_dashboard/app.py#L2193), [2204:89](../web_dashboard/app.py#L2204), [2243:89](../web_dashboard/app.py#L2243), [2272:89](../web_dashboard/app.py#L2272), [2280:89](../web_dashboard/app.py#L2280), [2329:89](../web_dashboard/app.py#L2329), [2331:89](../web_dashboard/app.py#L2331), [2332:89](../web_dashboard/app.py#L2332), [2335:89](../web_dashboard/app.py#L2335), [2342:89](../web_dashboard/app.py#L2342), [2343:89](../web_dashboard/app.py#L2343), [2344:89](../web_dashboard/app.py#L2344), [2350:89](../web_dashboard/app.py#L2350), [2351:89](../web_dashboard/app.py#L2351), [2417:89](../web_dashboard/app.py#L2417), [2427:89](../web_dashboard/app.py#L2427), [2428:89](../web_dashboard/app.py#L2428), [2457:89](../web_dashboard/app.py#L2457), [2483:89](../web_dashboard/app.py#L2483), [2484:89](../web_dashboard/app.py#L2484), [2487:89](../web_dashboard/app.py#L2487), [2498:89](../web_dashboard/app.py#L2498), [2518:89](../web_dashboard/app.py#L2518), [2528:89](../web_dashboard/app.py#L2528), [2536:89](../web_dashboard/app.py#L2536), [2568:89](../web_dashboard/app.py#L2568), [2597:89](../web_dashboard/app.py#L2597), [2603:89](../web_dashboard/app.py#L2603), [2632:89](../web_dashboard/app.py#L2632), [2635:89](../web_dashboard/app.py#L2635), [2636:89](../web_dashboard/app.py#L2636), [2639:89](../web_dashboard/app.py#L2639), [2640:89](../web_dashboard/app.py#L2640), [2642:89](../web_dashboard/app.py#L2642), [2644:89](../web_dashboard/app.py#L2644), [2661:89](../web_dashboard/app.py#L2661), [2664:89](../web_dashboard/app.py#L2664), [2677:89](../web_dashboard/app.py#L2677), [2684:89](../web_dashboard/app.py#L2684), [2719:89](../web_dashboard/app.py#L2719), [2721:89](../web_dashboard/app.py#L2721), [2730:89](../web_dashboard/app.py#L2730), [2731:89](../web_dashboard/app.py#L2731), [2787:89](../web_dashboard/app.py#L2787), [2811:89](../web_dashboard/app.py#L2811), [2813:89](../web_dashboard/app.py#L2813), [2814:89](../web_dashboard/app.py#L2814), [2815:89](../web_dashboard/app.py#L2815), [2826:89](../web_dashboard/app.py#L2826), [2831:89](../web_dashboard/app.py#L2831), [2876:89](../web_dashboard/app.py#L2876), [2892:89](../web_dashboard/app.py#L2892), [2907:89](../web_dashboard/app.py#L2907), [2921:89](../web_dashboard/app.py#L2921), [2931:89](../web_dashboard/app.py#L2931), [2992:89](../web_dashboard/app.py#L2992), [3036:89](../web_dashboard/app.py#L3036), [3049:89](../web_dashboard/app.py#L3049), [3077:89](../web_dashboard/app.py#L3077), [3087:89](../web_dashboard/app.py#L3087), [3133:89](../web_dashboard/app.py#L3133), [3188:89](../web_dashboard/app.py#L3188), [3195:89](../web_dashboard/app.py#L3195), [3196:89](../web_dashboard/app.py#L3196), [3226:89](../web_dashboard/app.py#L3226), [3243:89](../web_dashboard/app.py#L3243), [3266:89](../web_dashboard/app.py#L3266), [3267:89](../web_dashboard/app.py#L3267), [3268:89](../web_dashboard/app.py#L3268), [3270:89](../web_dashboard/app.py#L3270), [3287:89](../web_dashboard/app.py#L3287), [3288:89](../web_dashboard/app.py#L3288), [3292:89](../web_dashboard/app.py#L3292), [3313:89](../web_dashboard/app.py#L3313), [3319:89](../web_dashboard/app.py#L3319), [3327:89](../web_dashboard/app.py#L3327), [3346:89](../web_dashboard/app.py#L3346), [3377:89](../web_dashboard/app.py#L3377), [3381:89](../web_dashboard/app.py#L3381), [3384:89](../web_dashboard/app.py#L3384), [3387:89](../web_dashboard/app.py#L3387), [3398:89](../web_dashboard/app.py#L3398), [3406:89](../web_dashboard/app.py#L3406), [3412:89](../web_dashboard/app.py#L3412), [3414:89](../web_dashboard/app.py#L3414), [3434:89](../web_dashboard/app.py#L3434), [3454:89](../web_dashboard/app.py#L3454), [3457:89](../web_dashboard/app.py#L3457), [3467:89](../web_dashboard/app.py#L3467), [3473:89](../web_dashboard/app.py#L3473), [3534:89](../web_dashboard/app.py#L3534), [3536:89](../web_dashboard/app.py#L3536), [3543:89](../web_dashboard/app.py#L3543), [3549:89](../web_dashboard/app.py#L3549), [3574:89](../web_dashboard/app.py#L3574), [3579:89](../web_dashboard/app.py#L3579), [3618:89](../web_dashboard/app.py#L3618), [3678:89](../web_dashboard/app.py#L3678), [3684:89](../web_dashboard/app.py#L3684), [3686:89](../web_dashboard/app.py#L3686), [3694:89](../web_dashboard/app.py#L3694), [3695:89](../web_dashboard/app.py#L3695), [3696:89](../web_dashboard/app.py#L3696), [3698:89](../web_dashboard/app.py#L3698), [3701:89](../web_dashboard/app.py#L3701), [3715:89](../web_dashboard/app.py#L3715), [3728:89](../web_dashboard/app.py#L3728), [3735:89](../web_dashboard/app.py#L3735), [3739:89](../web_dashboard/app.py#L3739), [3741:89](../web_dashboard/app.py#L3741), [3742:89](../web_dashboard/app.py#L3742), [3744:89](../web_dashboard/app.py#L3744), [3746:89](../web_dashboard/app.py#L3746), [3762:89](../web_dashboard/app.py#L3762), [3788:89](../web_dashboard/app.py#L3788), [3795:89](../web_dashboard/app.py#L3795), [3796:89](../web_dashboard/app.py#L3796), [3811:89](../web_dashboard/app.py#L3811), [3826:89](../web_dashboard/app.py#L3826), [3843:89](../web_dashboard/app.py#L3843), [3845:89](../web_dashboard/app.py#L3845), [3846:89](../web_dashboard/app.py#L3846), [3864:89](../web_dashboard/app.py#L3864), [3868:89](../web_dashboard/app.py#L3868), [3876:89](../web_dashboard/app.py#L3876), [3906:89](../web_dashboard/app.py#L3906), [3916:89](../web_dashboard/app.py#L3916), [3919:89](../web_dashboard/app.py#L3919), [3921:89](../web_dashboard/app.py#L3921), [3957:89](../web_dashboard/app.py#L3957), [3978:89](../web_dashboard/app.py#L3978), [4003:89](../web_dashboard/app.py#L4003), [4022:89](../web_dashboard/app.py#L4022), [4023:89](../web_dashboard/app.py#L4023), [4034:89](../web_dashboard/app.py#L4034), [4083:89](../web_dashboard/app.py#L4083), [4091:89](../web_dashboard/app.py#L4091), [4141:89](../web_dashboard/app.py#L4141), [4156:89](../web_dashboard/app.py#L4156), [4161:89](../web_dashboard/app.py#L4161), [4169:89](../web_dashboard/app.py#L4169), [4187:89](../web_dashboard/app.py#L4187), [4213:89](../web_dashboard/app.py#L4213), [4217:89](../web_dashboard/app.py#L4217), [4220:89](../web_dashboard/app.py#L4220), [4255:89](../web_dashboard/app.py#L4255), [4261:89](../web_dashboard/app.py#L4261), [4262:89](../web_dashboard/app.py#L4262), [4263:89](../web_dashboard/app.py#L4263), [4275:89](../web_dashboard/app.py#L4275), [4283:89](../web_dashboard/app.py#L4283), [4287:89](../web_dashboard/app.py#L4287), [4337:89](../web_dashboard/app.py#L4337), [4389:89](../web_dashboard/app.py#L4389), [4404:89](../web_dashboard/app.py#L4404), [4405:89](../web_dashboard/app.py#L4405), [4410:89](../web_dashboard/app.py#L4410), [4416:89](../web_dashboard/app.py#L4416), [4426:89](../web_dashboard/app.py#L4426), [4431:89](../web_dashboard/app.py#L4431), [4444:89](../web_dashboard/app.py#L4444), [4451:89](../web_dashboard/app.py#L4451), [4454:89](../web_dashboard/app.py#L4454), [4483:89](../web_dashboard/app.py#L4483), [4504:89](../web_dashboard/app.py#L4504), [4505:89](../web_dashboard/app.py#L4505), [4508:89](../web_dashboard/app.py#L4508), [4516:89](../web_dashboard/app.py#L4516), [4524:89](../web_dashboard/app.py#L4524), [4549:89](../web_dashboard/app.py#L4549), [4582:89](../web_dashboard/app.py#L4582), [4613:89](../web_dashboard/app.py#L4613), [4621:89](../web_dashboard/app.py#L4621), [4624:89](../web_dashboard/app.py#L4624), [4627:89](../web_dashboard/app.py#L4627), [4631:89](../web_dashboard/app.py#L4631), [4655:89](../web_dashboard/app.py#L4655), [4665:89](../web_dashboard/app.py#L4665), [4683:89](../web_dashboard/app.py#L4683), [4684:89](../web_dashboard/app.py#L4684), [4702:89](../web_dashboard/app.py#L4702), [4708:89](../web_dashboard/app.py#L4708), [4713:89](../web_dashboard/app.py#L4713), [4763:89](../web_dashboard/app.py#L4763), [4768:89](../web_dashboard/app.py#L4768), [4769:89](../web_dashboard/app.py#L4769), [4773:89](../web_dashboard/app.py#L4773), [4808:89](../web_dashboard/app.py#L4808), [4816:89](../web_dashboard/app.py#L4816), [4819:89](../web_dashboard/app.py#L4819), [4828:89](../web_dashboard/app.py#L4828), [4838:89](../web_dashboard/app.py#L4838), [4857:89](../web_dashboard/app.py#L4857), [4863:89](../web_dashboard/app.py#L4863), [4882:89](../web_dashboard/app.py#L4882), [4883:89](../web_dashboard/app.py#L4883), [4885:89](../web_dashboard/app.py#L4885), [4888:89](../web_dashboard/app.py#L4888), [4889:89](../web_dashboard/app.py#L4889), [4890:89](../web_dashboard/app.py#L4890), [4904:89](../web_dashboard/app.py#L4904), [4905:89](../web_dashboard/app.py#L4905), [4906:89](../web_dashboard/app.py#L4906), [4907:89](../web_dashboard/app.py#L4907), [4908:89](../web_dashboard/app.py#L4908), [4909:89](../web_dashboard/app.py#L4909), [4910:89](../web_dashboard/app.py#L4910), [4911:89](../web_dashboard/app.py#L4911), [4916:89](../web_dashboard/app.py#L4916), [4917:89](../web_dashboard/app.py#L4917), [4918:89](../web_dashboard/app.py#L4918), [4920:89](../web_dashboard/app.py#L4920), [4921:89](../web_dashboard/app.py#L4921), [4931:89](../web_dashboard/app.py#L4931), [4932:89](../web_dashboard/app.py#L4932), [4933:89](../web_dashboard/app.py#L4933), [4936:89](../web_dashboard/app.py#L4936), [4937:89](../web_dashboard/app.py#L4937), [4939:89](../web_dashboard/app.py#L4939), [4940:89](../web_dashboard/app.py#L4940), [4941:89](../web_dashboard/app.py#L4941), [4942:89](../web_dashboard/app.py#L4942), [4946:89](../web_dashboard/app.py#L4946), [4955:89](../web_dashboard/app.py#L4955), [4956:89](../web_dashboard/app.py#L4956), [4962:89](../web_dashboard/app.py#L4962), [4963:89](../web_dashboard/app.py#L4963), [4967:89](../web_dashboard/app.py#L4967), [4968:89](../web_dashboard/app.py#L4968), [5004:89](../web_dashboard/app.py#L5004), [5012:89](../web_dashboard/app.py#L5012), [5014:89](../web_dashboard/app.py#L5014), [5015:89](../web_dashboard/app.py#L5015), [5016:89](../web_dashboard/app.py#L5016), [5019:89](../web_dashboard/app.py#L5019), [5021:89](../web_dashboard/app.py#L5021), [5025:89](../web_dashboard/app.py#L5025), [5026:89](../web_dashboard/app.py#L5026), [5027:89](../web_dashboard/app.py#L5027), [5028:89](../web_dashboard/app.py#L5028), [5029:89](../web_dashboard/app.py#L5029), [5030:89](../web_dashboard/app.py#L5030), [5032:89](../web_dashboard/app.py#L5032), [5045:89](../web_dashboard/app.py#L5045), [5046:89](../web_dashboard/app.py#L5046), [5049:89](../web_dashboard/app.py#L5049), [5054:89](../web_dashboard/app.py#L5054), [5056:89](../web_dashboard/app.py#L5056), [5086:89](../web_dashboard/app.py#L5086), [5095:89](../web_dashboard/app.py#L5095), [5106:89](../web_dashboard/app.py#L5106), [5130:89](../web_dashboard/app.py#L5130), [5136:89](../web_dashboard/app.py#L5136), [5137:89](../web_dashboard/app.py#L5137), [5161:89](../web_dashboard/app.py#L5161), [5171:89](../web_dashboard/app.py#L5171), [5186:89](../web_dashboard/app.py#L5186), [5244:89](../web_dashboard/app.py#L5244), [5248:89](../web_dashboard/app.py#L5248), [5252:89](../web_dashboard/app.py#L5252), [5280:89](../web_dashboard/app.py#L5280), [5284:89](../web_dashboard/app.py#L5284), [5288:89](../web_dashboard/app.py#L5288), [5296:89](../web_dashboard/app.py#L5296), [5299:89](../web_dashboard/app.py#L5299), [5303:89](../web_dashboard/app.py#L5303), [5312:89](../web_dashboard/app.py#L5312), [5320:89](../web_dashboard/app.py#L5320), [5338:89](../web_dashboard/app.py#L5338), [5350:89](../web_dashboard/app.py#L5350), [5365:89](../web_dashboard/app.py#L5365), [5366:89](../web_dashboard/app.py#L5366), [5368:89](../web_dashboard/app.py#L5368), [5370:89](../web_dashboard/app.py#L5370), [5371:89](../web_dashboard/app.py#L5371), [5388:89](../web_dashboard/app.py#L5388), [5404:89](../web_dashboard/app.py#L5404), [5415:89](../web_dashboard/app.py#L5415), [5419:89](../web_dashboard/app.py#L5419), [5444:89](../web_dashboard/app.py#L5444), [5468:89](../web_dashboard/app.py#L5468), [5486:89](../web_dashboard/app.py#L5486), [5490:89](../web_dashboard/app.py#L5490), [5552:89](../web_dashboard/app.py#L5552), [5604:89](../web_dashboard/app.py#L5604), [5634:89](../web_dashboard/app.py#L5634), [5638:89](../web_dashboard/app.py#L5638), [5652:89](../web_dashboard/app.py#L5652), [5653:89](../web_dashboard/app.py#L5653), [5665:89](../web_dashboard/app.py#L5665), [5685:89](../web_dashboard/app.py#L5685), [5695:89](../web_dashboard/app.py#L5695), [5741:89](../web_dashboard/app.py#L5741), [5855:89](../web_dashboard/app.py#L5855), [5857:89](../web_dashboard/app.py#L5857), [5861:89](../web_dashboard/app.py#L5861), [5899:89](../web_dashboard/app.py#L5899), [5941:89](../web_dashboard/app.py#L5941), [5961:89](../web_dashboard/app.py#L5961), [5965:89](../web_dashboard/app.py#L5965), [5966:89](../web_dashboard/app.py#L5966), [5968:89](../web_dashboard/app.py#L5968), [5970:89](../web_dashboard/app.py#L5970), [5980:89](../web_dashboard/app.py#L5980), [5982:89](../web_dashboard/app.py#L5982), [5994:89](../web_dashboard/app.py#L5994), [6000:89](../web_dashboard/app.py#L6000), [6042:89](../web_dashboard/app.py#L6042), [6093:89](../web_dashboard/app.py#L6093), [6096:89](../web_dashboard/app.py#L6096), [6097:89](../web_dashboard/app.py#L6097), [6099:89](../web_dashboard/app.py#L6099), [6100:89](../web_dashboard/app.py#L6100), [6102:89](../web_dashboard/app.py#L6102), [6103:89](../web_dashboard/app.py#L6103), [6104:89](../web_dashboard/app.py#L6104), [6105:89](../web_dashboard/app.py#L6105), [6106:89](../web_dashboard/app.py#L6106), [6107:89](../web_dashboard/app.py#L6107), [6108:89](../web_dashboard/app.py#L6108), [6113:89](../web_dashboard/app.py#L6113), [6128:89](../web_dashboard/app.py#L6128), [6133:89](../web_dashboard/app.py#L6133), [6146:89](../web_dashboard/app.py#L6146), [6151:89](../web_dashboard/app.py#L6151), [6161:89](../web_dashboard/app.py#L6161), [6162:89](../web_dashboard/app.py#L6162), [6166:89](../web_dashboard/app.py#L6166), [6167:89](../web_dashboard/app.py#L6167), [6171:89](../web_dashboard/app.py#L6171), [6175:89](../web_dashboard/app.py#L6175), [6179:89](../web_dashboard/app.py#L6179), [6203:89](../web_dashboard/app.py#L6203), [6216:89](../web_dashboard/app.py#L6216), [6241:89](../web_dashboard/app.py#L6241), [6267:89](../web_dashboard/app.py#L6267), [6293:89](../web_dashboard/app.py#L6293), [6296:89](../web_dashboard/app.py#L6296), [6299:89](../web_dashboard/app.py#L6299), [6302:89](../web_dashboard/app.py#L6302), [6305:89](../web_dashboard/app.py#L6305), [6307:89](../web_dashboard/app.py#L6307), [6310:89](../web_dashboard/app.py#L6310), [6311:89](../web_dashboard/app.py#L6311), [6313:89](../web_dashboard/app.py#L6313), [6316:89](../web_dashboard/app.py#L6316), [6319:89](../web_dashboard/app.py#L6319), [6331:89](../web_dashboard/app.py#L6331), [6345:89](../web_dashboard/app.py#L6345), [6356:89](../web_dashboard/app.py#L6356), [6365:89](../web_dashboard/app.py#L6365), [6371:89](../web_dashboard/app.py#L6371), [6378:89](../web_dashboard/app.py#L6378), [6402:89](../web_dashboard/app.py#L6402)

`E731` lambda-assignment (1) — [448:5](../web_dashboard/app.py#L448)

`F401` unused-import (1) — [53:8](../web_dashboard/app.py#L53)

`SIM102` collapsible-if (4) — [241:5](../web_dashboard/app.py#L241), [2109:13](../web_dashboard/app.py#L2109), [2334:29](../web_dashboard/app.py#L2334), [2831:13](../web_dashboard/app.py#L2831)

`SIM103` needless-bool (2) — [248:5](../web_dashboard/app.py#L248), [1573:5](../web_dashboard/app.py#L1573)

`SIM105` suppressible-exception (19) — [82:25](../web_dashboard/app.py#L82), [739:9](../web_dashboard/app.py#L739), [750:13](../web_dashboard/app.py#L750), [754:9](../web_dashboard/app.py#L754), [2947:17](../web_dashboard/app.py#L2947), [3016:17](../web_dashboard/app.py#L3016), [3022:13](../web_dashboard/app.py#L3022), [3028:17](../web_dashboard/app.py#L3028), [3154:13](../web_dashboard/app.py#L3154), [3558:17](../web_dashboard/app.py#L3558), [3564:13](../web_dashboard/app.py#L3564), [3569:13](../web_dashboard/app.py#L3569), [3688:37](../web_dashboard/app.py#L3688), [3804:29](../web_dashboard/app.py#L3804), [3937:25](../web_dashboard/app.py#L3937), [5204:9](../web_dashboard/app.py#L5204), [5216:13](../web_dashboard/app.py#L5216), [5509:13](../web_dashboard/app.py#L5509), [5926:9](../web_dashboard/app.py#L5926)

`UP006` non-pep585-annotation (163) — [184:17](../web_dashboard/app.py#L184), [184:27](../web_dashboard/app.py#L184), [774:23](../web_dashboard/app.py#L774), [857:30](../web_dashboard/app.py#L857), [976:42](../web_dashboard/app.py#L976), [1175:10](../web_dashboard/app.py#L1175), [1193:10](../web_dashboard/app.py#L1193), [1248:10](../web_dashboard/app.py#L1248), [1347:73](../web_dashboard/app.py#L1347), [1362:78](../web_dashboard/app.py#L1362), [1381:6](../web_dashboard/app.py#L1381), [1437:6](../web_dashboard/app.py#L1437), [1515:6](../web_dashboard/app.py#L1515), [1550:14](../web_dashboard/app.py#L1550), [1578:63](../web_dashboard/app.py#L1578), [1604:30](../web_dashboard/app.py#L1604), [1619:26](../web_dashboard/app.py#L1619), [1626:28](../web_dashboard/app.py#L1626), [1642:27](../web_dashboard/app.py#L1642), [1647:25](../web_dashboard/app.py#L1647), [1651:27](../web_dashboard/app.py#L1651), [1658:11](../web_dashboard/app.py#L1658), [1659:13](../web_dashboard/app.py#L1659), [1661:15](../web_dashboard/app.py#L1661), [1667:28](../web_dashboard/app.py#L1667), [1689:29](../web_dashboard/app.py#L1689), [1691:26](../web_dashboard/app.py#L1691), [1700:22](../web_dashboard/app.py#L1700), [1701:29](../web_dashboard/app.py#L1701), [1701:39](../web_dashboard/app.py#L1701), [1742:10](../web_dashboard/app.py#L1742), [1760:43](../web_dashboard/app.py#L1760), [1763:46](../web_dashboard/app.py#L1763), [1763:51](../web_dashboard/app.py#L1763), [1763:62](../web_dashboard/app.py#L1763), [1764:18](../web_dashboard/app.py#L1764), [1764:23](../web_dashboard/app.py#L1764), [1764:34](../web_dashboard/app.py#L1764), [1780:43](../web_dashboard/app.py#L1780), [1780:49](../web_dashboard/app.py#L1780), [1780:54](../web_dashboard/app.py#L1780), [1780:66](../web_dashboard/app.py#L1780), [1780:71](../web_dashboard/app.py#L1780), [1782:23](../web_dashboard/app.py#L1782), [1782:28](../web_dashboard/app.py#L1782), [1783:20](../web_dashboard/app.py#L1783), [1783:25](../web_dashboard/app.py#L1783), [1803:42](../web_dashboard/app.py#L1803), [1803:47](../web_dashboard/app.py#L1803), [1822:10](../web_dashboard/app.py#L1822), [1867:24](../web_dashboard/app.py#L1867), [1946:30](../web_dashboard/app.py#L1946), [2076:62](../web_dashboard/app.py#L2076), [2102:10](../web_dashboard/app.py#L2102), [2102:15](../web_dashboard/app.py#L2102), [2104:17](../web_dashboard/app.py#L2104), [2104:22](../web_dashboard/app.py#L2104), [2118:15](../web_dashboard/app.py#L2118), [2123:10](../web_dashboard/app.py#L2123), [2171:15](../web_dashboard/app.py#L2171), [2226:27](../web_dashboard/app.py#L2226), [2226:32](../web_dashboard/app.py#L2226), [2234:10](../web_dashboard/app.py#L2234), [2234:16](../web_dashboard/app.py#L2234), [2234:21](../web_dashboard/app.py#L2234), [2234:38](../web_dashboard/app.py#L2234), [2234:51](../web_dashboard/app.py#L2234), [2234:56](../web_dashboard/app.py#L2234), [2251:26](../web_dashboard/app.py#L2251), [2251:36](../web_dashboard/app.py#L2251), [2262:23](../web_dashboard/app.py#L2262), [2295:24](../web_dashboard/app.py#L2295), [2296:18](../web_dashboard/app.py#L2296), [2296:23](../web_dashboard/app.py#L2296), [2677:54](../web_dashboard/app.py#L2677), [2741:28](../web_dashboard/app.py#L2741), [2741:45](../web_dashboard/app.py#L2741), [2752:34](../web_dashboard/app.py#L2752), [2752:39](../web_dashboard/app.py#L2752), [3043:29](../web_dashboard/app.py#L3043), [3188:37](../web_dashboard/app.py#L3188), [3188:42](../web_dashboard/app.py#L3188), [3188:63](../web_dashboard/app.py#L3188), [3200:46](../web_dashboard/app.py#L3200), [3235:38](../web_dashboard/app.py#L3235), [3236:41](../web_dashboard/app.py#L3236), [3397:40](../web_dashboard/app.py#L3397), [3974:37](../web_dashboard/app.py#L3974), [3974:42](../web_dashboard/app.py#L3974), [3975:35](../web_dashboard/app.py#L3975), [3975:40](../web_dashboard/app.py#L3975), [3977:10](../web_dashboard/app.py#L3977), [4008:29](../web_dashboard/app.py#L4008), [4009:24](../web_dashboard/app.py#L4009), [4009:34](../web_dashboard/app.py#L4009), [4071:21](../web_dashboard/app.py#L4071), [4071:26](../web_dashboard/app.py#L4071), [4072:26](../web_dashboard/app.py#L4072), [4103:24](../web_dashboard/app.py#L4103), [4104:25](../web_dashboard/app.py#L4104), [4105:26](../web_dashboard/app.py#L4105), [4161:96](../web_dashboard/app.py#L4161), [4161:101](../web_dashboard/app.py#L4161), [4162:29](../web_dashboard/app.py#L4162), [4162:34](../web_dashboard/app.py#L4162), [4234:25](../web_dashboard/app.py#L4234), [4235:26](../web_dashboard/app.py#L4235), [4236:27](../web_dashboard/app.py#L4236), [4269:18](../web_dashboard/app.py#L4269), [4269:23](../web_dashboard/app.py#L4269), [4274:10](../web_dashboard/app.py#L4274), [4274:15](../web_dashboard/app.py#L4274), [4295:19](../web_dashboard/app.py#L4295), [4295:24](../web_dashboard/app.py#L4295), [4316:21](../web_dashboard/app.py#L4316), [4316:26](../web_dashboard/app.py#L4316), [4329:23](../web_dashboard/app.py#L4329), [4348:19](../web_dashboard/app.py#L4348), [4349:18](../web_dashboard/app.py#L4349), [4349:23](../web_dashboard/app.py#L4349), [4354:10](../web_dashboard/app.py#L4354), [4363:19](../web_dashboard/app.py#L4363), [4382:19](../web_dashboard/app.py#L4382), [4383:18](../web_dashboard/app.py#L4383), [4383:23](../web_dashboard/app.py#L4383), [4386:37](../web_dashboard/app.py#L4386), [4386:42](../web_dashboard/app.py#L4386), [4386:53](../web_dashboard/app.py#L4386), [4472:16](../web_dashboard/app.py#L4472), [4480:37](../web_dashboard/app.py#L4480), [4480:42](../web_dashboard/app.py#L4480), [4480:53](../web_dashboard/app.py#L4480), [4482:10](../web_dashboard/app.py#L4482), [4482:15](../web_dashboard/app.py#L4482), [4521:20](../web_dashboard/app.py#L4521), [4521:25](../web_dashboard/app.py#L4521), [4522:21](../web_dashboard/app.py#L4522), [4522:26](../web_dashboard/app.py#L4522), [4545:14](../web_dashboard/app.py#L4545), [4545:19](../web_dashboard/app.py#L4545), [4566:37](../web_dashboard/app.py#L4566), [4566:42](../web_dashboard/app.py#L4566), [4566:53](../web_dashboard/app.py#L4566), [4567:10](../web_dashboard/app.py#L4567), [4567:15](../web_dashboard/app.py#L4567), [4579:22](../web_dashboard/app.py#L4579), [4579:27](../web_dashboard/app.py#L4579), [4635:27](../web_dashboard/app.py#L4635), [4635:32](../web_dashboard/app.py#L4635), [4654:37](../web_dashboard/app.py#L4654), [4759:10](../web_dashboard/app.py#L4759), [4759:28](../web_dashboard/app.py#L4759), [4843:31](../web_dashboard/app.py#L4843), [4843:50](../web_dashboard/app.py#L4843), [5057:24](../web_dashboard/app.py#L5057), [5057:29](../web_dashboard/app.py#L5057), [5161:45](../web_dashboard/app.py#L5161), [5161:82](../web_dashboard/app.py#L5161), [5186:86](../web_dashboard/app.py#L5186), [5248:48](../web_dashboard/app.py#L5248), [5365:34](../web_dashboard/app.py#L5365), [5365:80](../web_dashboard/app.py#L5365), [6182:15](../web_dashboard/app.py#L6182)

`UP015` redundant-open-modes (2) — [6058:25](../web_dashboard/app.py#L6058), [6351:30](../web_dashboard/app.py#L6351)

`UP035` deprecated-import (3) — [68:1](../web_dashboard/app.py#L68), [68:1](../web_dashboard/app.py#L68), [68:1](../web_dashboard/app.py#L68)

`UP045` non-pep604-annotation-optional (53) — [271:44](../web_dashboard/app.py#L271), [676:24](../web_dashboard/app.py#L676), [744:73](../web_dashboard/app.py#L744), [1144:23](../web_dashboard/app.py#L1144), [1660:9](../web_dashboard/app.py#L1660), [1667:19](../web_dashboard/app.py#L1667), [1689:20](../web_dashboard/app.py#L1689), [1690:26](../web_dashboard/app.py#L1690), [1711:27](../web_dashboard/app.py#L1711), [1712:27](../web_dashboard/app.py#L1712), [1760:49](../web_dashboard/app.py#L1760), [1760:66](../web_dashboard/app.py#L1760), [1773:37](../web_dashboard/app.py#L1773), [2213:43](../web_dashboard/app.py#L2213), [2213:61](../web_dashboard/app.py#L2213), [2677:87](../web_dashboard/app.py#L2677), [2797:21](../web_dashboard/app.py#L2797), [2988:59](../web_dashboard/app.py#L2988), [3043:20](../web_dashboard/app.py#L3043), [3167:54](../web_dashboard/app.py#L3167), [3179:22](../web_dashboard/app.py#L3179), [3183:34](../web_dashboard/app.py#L3183), [3188:91](../web_dashboard/app.py#L3188), [3200:37](../web_dashboard/app.py#L3200), [3256:56](../web_dashboard/app.py#L3256), [3574:67](../web_dashboard/app.py#L3574), [3579:69](../web_dashboard/app.py#L3579), [3971:17](../web_dashboard/app.py#L3971), [3973:23](../web_dashboard/app.py#L3973), [3974:28](../web_dashboard/app.py#L3974), [3975:26](../web_dashboard/app.py#L3975), [4053:46](../web_dashboard/app.py#L4053), [4072:36](../web_dashboard/app.py#L4072), [4385:24](../web_dashboard/app.py#L4385), [4386:28](../web_dashboard/app.py#L4386), [4387:19](../web_dashboard/app.py#L4387), [4388:10](../web_dashboard/app.py#L4388), [4477:16](../web_dashboard/app.py#L4477), [4478:16](../web_dashboard/app.py#L4478), [4479:24](../web_dashboard/app.py#L4479), [4480:28](../web_dashboard/app.py#L4480), [4563:16](../web_dashboard/app.py#L4563), [4564:16](../web_dashboard/app.py#L4564), [4565:24](../web_dashboard/app.py#L4565), [4566:28](../web_dashboard/app.py#L4566), [4756:20](../web_dashboard/app.py#L4756), [4757:24](../web_dashboard/app.py#L4757), [5153:56](../web_dashboard/app.py#L5153), [6153:18](../web_dashboard/app.py#L6153), [6154:17](../web_dashboard/app.py#L6154), [6155:21](../web_dashboard/app.py#L6155), [6156:20](../web_dashboard/app.py#L6156), [6157:16](../web_dashboard/app.py#L6157)

`W293` blank-line-with-whitespace (11) — [560:1](../web_dashboard/app.py#L560), [568:1](../web_dashboard/app.py#L568), [586:1](../web_dashboard/app.py#L586), [618:1](../web_dashboard/app.py#L618), [622:1](../web_dashboard/app.py#L622), [627:1](../web_dashboard/app.py#L627), [649:1](../web_dashboard/app.py#L649), [3216:1](../web_dashboard/app.py#L3216), [3219:1](../web_dashboard/app.py#L3219), [3224:1](../web_dashboard/app.py#L3224), [3383:1](../web_dashboard/app.py#L3383)

**`web_dashboard/cctv_stream.py`**

`B023` function-uses-loop-variable (1) — [376:60](../web_dashboard/cctv_stream.py#L376)

`E501` line-too-long (31) — [33:89](../web_dashboard/cctv_stream.py#L33), [56:89](../web_dashboard/cctv_stream.py#L56), [103:89](../web_dashboard/cctv_stream.py#L103), [110:89](../web_dashboard/cctv_stream.py#L110), [126:89](../web_dashboard/cctv_stream.py#L126), [161:89](../web_dashboard/cctv_stream.py#L161), [194:89](../web_dashboard/cctv_stream.py#L194), [195:89](../web_dashboard/cctv_stream.py#L195), [213:89](../web_dashboard/cctv_stream.py#L213), [257:89](../web_dashboard/cctv_stream.py#L257), [281:89](../web_dashboard/cctv_stream.py#L281), [283:89](../web_dashboard/cctv_stream.py#L283), [286:89](../web_dashboard/cctv_stream.py#L286), [289:89](../web_dashboard/cctv_stream.py#L289), [314:89](../web_dashboard/cctv_stream.py#L314), [324:89](../web_dashboard/cctv_stream.py#L324), [335:89](../web_dashboard/cctv_stream.py#L335), [342:89](../web_dashboard/cctv_stream.py#L342), [348:89](../web_dashboard/cctv_stream.py#L348), [352:89](../web_dashboard/cctv_stream.py#L352), [365:89](../web_dashboard/cctv_stream.py#L365), [368:89](../web_dashboard/cctv_stream.py#L368), [377:89](../web_dashboard/cctv_stream.py#L377), [384:89](../web_dashboard/cctv_stream.py#L384), [390:89](../web_dashboard/cctv_stream.py#L390), [392:89](../web_dashboard/cctv_stream.py#L392), [395:89](../web_dashboard/cctv_stream.py#L395), [402:89](../web_dashboard/cctv_stream.py#L402), [460:89](../web_dashboard/cctv_stream.py#L460), [468:89](../web_dashboard/cctv_stream.py#L468), [475:89](../web_dashboard/cctv_stream.py#L475)

`SIM105` suppressible-exception (3) — [300:13](../web_dashboard/cctv_stream.py#L300), [378:29](../web_dashboard/cctv_stream.py#L378), [489:13](../web_dashboard/cctv_stream.py#L489)

`UP006` non-pep585-annotation (7) — [68:29](../web_dashboard/cctv_stream.py#L68), [84:30](../web_dashboard/cctv_stream.py#L84), [90:66](../web_dashboard/cctv_stream.py#L90), [144:39](../web_dashboard/cctv_stream.py#L144), [445:23](../web_dashboard/cctv_stream.py#L445), [455:28](../web_dashboard/cctv_stream.py#L455), [465:32](../web_dashboard/cctv_stream.py#L465)

`UP035` deprecated-import (3) — [20:1](../web_dashboard/cctv_stream.py#L20), [20:1](../web_dashboard/cctv_stream.py#L20), [20:1](../web_dashboard/cctv_stream.py#L20)

`UP045` non-pep604-annotation-optional (9) — [68:20](../web_dashboard/cctv_stream.py#L68), [160:28](../web_dashboard/cctv_stream.py#L160), [188:19](../web_dashboard/cctv_stream.py#L188), [189:16](../web_dashboard/cctv_stream.py#L189), [190:17](../web_dashboard/cctv_stream.py#L190), [202:28](../web_dashboard/cctv_stream.py#L202), [205:20](../web_dashboard/cctv_stream.py#L205), [445:35](../web_dashboard/cctv_stream.py#L445), [455:34](../web_dashboard/cctv_stream.py#L455)

`W293` blank-line-with-whitespace (1) — [176:1](../web_dashboard/cctv_stream.py#L176)

**`web_dashboard/db.py`**

`E501` line-too-long (45) — [63:89](../web_dashboard/db.py#L63), [121:89](../web_dashboard/db.py#L121), [122:89](../web_dashboard/db.py#L122), [127:89](../web_dashboard/db.py#L127), [139:89](../web_dashboard/db.py#L139), [179:89](../web_dashboard/db.py#L179), [190:89](../web_dashboard/db.py#L190), [221:89](../web_dashboard/db.py#L221), [255:89](../web_dashboard/db.py#L255), [259:89](../web_dashboard/db.py#L259), [343:89](../web_dashboard/db.py#L343), [382:89](../web_dashboard/db.py#L382), [436:89](../web_dashboard/db.py#L436), [456:89](../web_dashboard/db.py#L456), [469:89](../web_dashboard/db.py#L469), [473:89](../web_dashboard/db.py#L473), [474:89](../web_dashboard/db.py#L474), [485:89](../web_dashboard/db.py#L485), [524:89](../web_dashboard/db.py#L524), [533:89](../web_dashboard/db.py#L533), [539:89](../web_dashboard/db.py#L539), [554:89](../web_dashboard/db.py#L554), [576:89](../web_dashboard/db.py#L576), [641:89](../web_dashboard/db.py#L641), [643:89](../web_dashboard/db.py#L643), [651:89](../web_dashboard/db.py#L651), [655:89](../web_dashboard/db.py#L655), [660:89](../web_dashboard/db.py#L660), [664:89](../web_dashboard/db.py#L664), [677:89](../web_dashboard/db.py#L677), [683:89](../web_dashboard/db.py#L683), [688:89](../web_dashboard/db.py#L688), [690:89](../web_dashboard/db.py#L690), [701:89](../web_dashboard/db.py#L701), [731:89](../web_dashboard/db.py#L731), [734:89](../web_dashboard/db.py#L734), [740:89](../web_dashboard/db.py#L740), [749:89](../web_dashboard/db.py#L749), [751:89](../web_dashboard/db.py#L751), [754:89](../web_dashboard/db.py#L754), [764:89](../web_dashboard/db.py#L764), [771:89](../web_dashboard/db.py#L771), [775:89](../web_dashboard/db.py#L775), [777:89](../web_dashboard/db.py#L777), [794:89](../web_dashboard/db.py#L794)

`SIM102` collapsible-if (1) — [676:21](../web_dashboard/db.py#L676)

`SIM105` suppressible-exception (2) — [49:13](../web_dashboard/db.py#L49), [53:13](../web_dashboard/db.py#L53)

`SIM117` multiple-with-statements (8) — [82:9](../web_dashboard/db.py#L82), [164:9](../web_dashboard/db.py#L164), [331:9](../web_dashboard/db.py#L331), [396:9](../web_dashboard/db.py#L396), [413:9](../web_dashboard/db.py#L413), [479:9](../web_dashboard/db.py#L479), [525:9](../web_dashboard/db.py#L525), [537:9](../web_dashboard/db.py#L537)

`UP006` non-pep585-annotation (35) — [161:33](../web_dashboard/db.py#L161), [162:27](../web_dashboard/db.py#L162), [163:10](../web_dashboard/db.py#L163), [207:33](../web_dashboard/db.py#L207), [208:27](../web_dashboard/db.py#L208), [209:10](../web_dashboard/db.py#L209), [249:31](../web_dashboard/db.py#L249), [250:25](../web_dashboard/db.py#L250), [288:57](../web_dashboard/db.py#L288), [330:68](../web_dashboard/db.py#L330), [330:73](../web_dashboard/db.py#L330), [374:50](../web_dashboard/db.py#L374), [395:68](../web_dashboard/db.py#L395), [395:73](../web_dashboard/db.py#L395), [412:48](../web_dashboard/db.py#L412), [412:67](../web_dashboard/db.py#L412), [427:33](../web_dashboard/db.py#L427), [468:44](../web_dashboard/db.py#L468), [468:58](../web_dashboard/db.py#L468), [468:68](../web_dashboard/db.py#L468), [473:52](../web_dashboard/db.py#L473), [473:66](../web_dashboard/db.py#L473), [473:76](../web_dashboard/db.py#L473), [473:81](../web_dashboard/db.py#L473), [478:17](../web_dashboard/db.py#L478), [478:27](../web_dashboard/db.py#L478), [478:32](../web_dashboard/db.py#L478), [524:76](../web_dashboard/db.py#L524), [524:81](../web_dashboard/db.py#L524), [545:41](../web_dashboard/db.py#L545), [696:35](../web_dashboard/db.py#L696), [696:40](../web_dashboard/db.py#L696), [771:86](../web_dashboard/db.py#L771), [782:40](../web_dashboard/db.py#L782), [782:45](../web_dashboard/db.py#L782)

`UP012` unnecessary-encode-utf8 (1) — [37:26](../web_dashboard/db.py#L37)

`UP035` deprecated-import (2) — [15:1](../web_dashboard/db.py#L15), [15:1](../web_dashboard/db.py#L15)

`UP037` quoted-annotation (1) — [28:42](../web_dashboard/db.py#L28)

`UP045` non-pep604-annotation-optional (4) — [24:18](../web_dashboard/db.py#L24), [524:51](../web_dashboard/db.py#L524), [536:46](../web_dashboard/db.py#L536), [536:71](../web_dashboard/db.py#L536)

**`web_dashboard/gst_worker.py`**

`E402` module-import-not-at-top-of-file (1) — [8:1](../web_dashboard/gst_worker.py#L8)

`E501` line-too-long (1) — [14:89](../web_dashboard/gst_worker.py#L14)

**`web_dashboard/gunicorn.conf.py`**

`E501` line-too-long (7) — [17:89](../web_dashboard/gunicorn.conf.py#L17), [24:89](../web_dashboard/gunicorn.conf.py#L24), [28:89](../web_dashboard/gunicorn.conf.py#L28), [33:89](../web_dashboard/gunicorn.conf.py#L33), [46:89](../web_dashboard/gunicorn.conf.py#L46), [78:89](../web_dashboard/gunicorn.conf.py#L78), [82:89](../web_dashboard/gunicorn.conf.py#L82)

`F401` unused-import (2) — [12:8](../web_dashboard/gunicorn.conf.py#L12), [14:8](../web_dashboard/gunicorn.conf.py#L14)

**`web_dashboard/performance.py`**

`B905` zip-without-explicit-strict (1) — [156:41](../web_dashboard/performance.py#L156)

`E501` line-too-long (28) — [15:89](../web_dashboard/performance.py#L15), [51:89](../web_dashboard/performance.py#L51), [62:89](../web_dashboard/performance.py#L62), [65:89](../web_dashboard/performance.py#L65), [91:89](../web_dashboard/performance.py#L91), [106:89](../web_dashboard/performance.py#L106), [107:89](../web_dashboard/performance.py#L107), [108:89](../web_dashboard/performance.py#L108), [109:89](../web_dashboard/performance.py#L109), [115:89](../web_dashboard/performance.py#L115), [116:89](../web_dashboard/performance.py#L116), [117:89](../web_dashboard/performance.py#L117), [120:89](../web_dashboard/performance.py#L120), [125:89](../web_dashboard/performance.py#L125), [143:89](../web_dashboard/performance.py#L143), [171:89](../web_dashboard/performance.py#L171), [172:89](../web_dashboard/performance.py#L172), [173:89](../web_dashboard/performance.py#L173), [175:89](../web_dashboard/performance.py#L175), [176:89](../web_dashboard/performance.py#L176), [177:89](../web_dashboard/performance.py#L177), [178:89](../web_dashboard/performance.py#L178), [179:89](../web_dashboard/performance.py#L179), [189:89](../web_dashboard/performance.py#L189), [199:89](../web_dashboard/performance.py#L199), [201:89](../web_dashboard/performance.py#L201), [202:89](../web_dashboard/performance.py#L202), [218:89](../web_dashboard/performance.py#L218)

`F401` unused-import (1) — [9:8](../web_dashboard/performance.py#L9)

`UP045` non-pep604-annotation-optional (2) — [20:15](../web_dashboard/performance.py#L20), [46:53](../web_dashboard/performance.py#L46)

**`web_dashboard/shift_logs.py`**

`E501` line-too-long (17) — [9:89](../web_dashboard/shift_logs.py#L9), [88:89](../web_dashboard/shift_logs.py#L88), [104:89](../web_dashboard/shift_logs.py#L104), [163:89](../web_dashboard/shift_logs.py#L163), [225:89](../web_dashboard/shift_logs.py#L225), [226:89](../web_dashboard/shift_logs.py#L226), [370:89](../web_dashboard/shift_logs.py#L370), [377:89](../web_dashboard/shift_logs.py#L377), [380:89](../web_dashboard/shift_logs.py#L380), [383:89](../web_dashboard/shift_logs.py#L383), [386:89](../web_dashboard/shift_logs.py#L386), [387:89](../web_dashboard/shift_logs.py#L387), [409:89](../web_dashboard/shift_logs.py#L409), [468:89](../web_dashboard/shift_logs.py#L468), [591:89](../web_dashboard/shift_logs.py#L591), [596:89](../web_dashboard/shift_logs.py#L596), [599:89](../web_dashboard/shift_logs.py#L599)

`SIM105` suppressible-exception (3) — [307:13](../web_dashboard/shift_logs.py#L307), [311:13](../web_dashboard/shift_logs.py#L311), [315:13](../web_dashboard/shift_logs.py#L315)

`UP006` non-pep585-annotation (40) — [25:26](../web_dashboard/shift_logs.py#L25), [46:23](../web_dashboard/shift_logs.py#L46), [53:18](../web_dashboard/shift_logs.py#L53), [53:28](../web_dashboard/shift_logs.py#L53), [56:15](../web_dashboard/shift_logs.py#L56), [56:25](../web_dashboard/shift_logs.py#L56), [90:26](../web_dashboard/shift_logs.py#L90), [146:19](../web_dashboard/shift_logs.py#L146), [183:35](../web_dashboard/shift_logs.py#L183), [232:14](../web_dashboard/shift_logs.py#L232), [232:25](../web_dashboard/shift_logs.py#L232), [232:46](../web_dashboard/shift_logs.py#L232), [286:39](../web_dashboard/shift_logs.py#L286), [345:48](../web_dashboard/shift_logs.py#L345), [345:53](../web_dashboard/shift_logs.py#L345), [358:28](../web_dashboard/shift_logs.py#L358), [358:33](../web_dashboard/shift_logs.py#L358), [358:53](../web_dashboard/shift_logs.py#L358), [370:77](../web_dashboard/shift_logs.py#L370), [374:13](../web_dashboard/shift_logs.py#L374), [374:18](../web_dashboard/shift_logs.py#L374), [379:20](../web_dashboard/shift_logs.py#L379), [379:25](../web_dashboard/shift_logs.py#L379), [382:23](../web_dashboard/shift_logs.py#L382), [382:28](../web_dashboard/shift_logs.py#L382), [385:29](../web_dashboard/shift_logs.py#L385), [385:34](../web_dashboard/shift_logs.py#L385), [491:17](../web_dashboard/shift_logs.py#L491), [491:22](../web_dashboard/shift_logs.py#L491), [498:15](../web_dashboard/shift_logs.py#L498), [499:38](../web_dashboard/shift_logs.py#L499), [548:15](../web_dashboard/shift_logs.py#L548), [548:20](../web_dashboard/shift_logs.py#L548), [554:11](../web_dashboard/shift_logs.py#L554), [554:16](../web_dashboard/shift_logs.py#L554), [565:17](../web_dashboard/shift_logs.py#L565), [565:27](../web_dashboard/shift_logs.py#L565), [565:32](../web_dashboard/shift_logs.py#L565), [583:14](../web_dashboard/shift_logs.py#L583), [583:19](../web_dashboard/shift_logs.py#L583)

`UP015` redundant-open-modes (3) — [259:41](../web_dashboard/shift_logs.py#L259), [295:25](../web_dashboard/shift_logs.py#L295), [555:25](../web_dashboard/shift_logs.py#L555)

`UP035` deprecated-import (2) — [22:1](../web_dashboard/shift_logs.py#L22), [22:1](../web_dashboard/shift_logs.py#L22)

`UP045` non-pep604-annotation-optional (10) — [103:24](../web_dashboard/shift_logs.py#L103), [137:44](../web_dashboard/shift_logs.py#L137), [171:38](../web_dashboard/shift_logs.py#L171), [225:66](../web_dashboard/shift_logs.py#L225), [370:47](../web_dashboard/shift_logs.py#L370), [446:6](../web_dashboard/shift_logs.py#L446), [493:13](../web_dashboard/shift_logs.py#L493), [498:6](../web_dashboard/shift_logs.py#L498), [499:11](../web_dashboard/shift_logs.py#L499), [548:6](../web_dashboard/shift_logs.py#L548)

</details>

<a id="host"></a>

### Live snapshot and recheck

**OBSERVED ON HOST** during the Dec 28 inspection, approximately 13:10–13:18 IST for the primary samples. Samples are asynchronous. Read-only filtered systemctl, procfs, stat, disk usage, socket listing, nvidia-smi and local HTTP GETs. No production SQLite connections, service controls or secret values used. Runtime locations are host evidence and intentionally have no links to private data.

| Area | Observation |
|---|---|
| systemctl status/show | aavin-vision.service enabled and active since 2026-12-25 15:53:02 IST. MainPID 415854, aavin:aavin, TasksCurrent 38, NRestarts 0. MemoryCurrent 1,333,698,560 B, MemoryPeak 3,695,280,128 B, CPUUsageNSec 78,655,103,143,000. ps RSS 1,415,068 KiB, 31.5% CPU, elapsed 2-21:18:31, 102 FDs. Later RSS 1,179,252 KiB and 38 threads. |
| Effective protections | UMask=0022, procfs Umask=0007. NoNewPrivileges=no, PrivateTmp=no, ProtectSystem=no, ProtectKernelTunables=no, ProtectControlGroups=no, RestrictSUIDSGID=no. LimitNOFILE=65536, TimeoutStopSec=10, no drop-ins. See OPS-02. |
| Configuration | /etc/systemd/system/aavin-vision.service root-owned 0644, 794 B. /etc/aavin-vision/aavin-vision.env absent. Launcher fallback available. Both project .env and dashboard API token mode 0600 by stat only. Example key families include camera, AAVIN_HOST, AAVIN_PORT, AAVIN_USE_SOCKET, AAVIN_SOCKET_PATH, AAVIN_CORS_ORIGINS and disk quotas. Template lacks several deployed backend, TTA and cookie knobs. |
| Listener | Rust, CCTV, loopback configuration port 5000, socket mode. /run/aavin-vision/ 0775 aavin:aavin, gunicorn.sock 0660, LISTEN queues 0/4096. Socket name alone does not identify backend. |
| Hardware | RTX 3050, nvidia-smi 660/8192 MiB, 31% utilization. RAM 15 GiB. Root filesystem 457G, used 212G, available 222G, 49%. /tmp tmpfs 7.6G with 5.9G free initially, /run 3.1G. |
| SQLite stat only | web_dashboard/aavin_production.db main / shm / wal **92,213,248 / 32,768 / 4,185,952 B**. pending_inspections.db **5,550,080 / 32,768 / 4,540,272 B**. All 0644. Data lock 0660. No content, checkpoint, lock or integrity check on live files. |
| Other storage | Project and web_dashboard 0777, launcher 0775. Dashboard snapshots 4.5G 0777, uploads 721M 0777, logs 27M 0775. Root recordings 29G 0775, backups 82M 0775. |
| Recent service history | journalctl -u aavin-vision.service -n 250 --no-pager, filtered locally. Dec 24 21:46:38 – Dec 25 15:53:03 IST. Priority 6 ×239 and 5 ×11. Zero matching warning/error/failure, skip, busy, reconnect, stall, timeout, panic, drop, snapshot or CSV terms. WAL substring 11 times, no demonstrated error. Dashboard logs inventory 91 CSVs only. No assertion of incident-free operation during the gap. |

**First GET /livez — HTTP 200** through the local Unix socket.

```json
{"live":true,"status":"alive"}
```

**First GET /healthz — HTTP 200** through the same socket. Exact captured JSON except the camera URI replaced in active_source. The 40 skipped frames are a counter, not a rate. Total p50 40.13 ms includes decoder waits. Do not add independent percentiles or interpret it as pure inference cost.

```json
{"active_source":"[redacted camera URI]","app_version":"2.1.0-rs","audit_errors":0,"belt_direction":"auto","capture_errors":0,"capture_fps":24.8,"consecutive_db_failures":0,"conveyor_axis":"auto","corrupt_pending":[],"counting_active":true,"db_write_ms":1.7,"decode_mode":"NVDEC","effective_error_correction":true,"encode_fps":25.1,"error_correction_enabled":true,"frame_age_ms":23.7,"gpu_name":"NVIDIA GeForce RTX 3050","gpu_pipeline":"cuda_nv12_zero_copy_b2_tta","gpu_total_mb":8192,"gpu_vram_mb":659,"inference_fps":25.1,"inference_p50_ms":7.38,"inference_p95_ms":12.79,"inference_provider":"TensorRtFp16","inference_ready":true,"journal_blocked":false,"journal_capacity":128,"journal_paused":false,"journal_warning":false,"last_persist_error":null,"live":true,"logging_eligible":true,"model_mode":"TensorRT FP16 (CUDA zero-copy)","pending_inspections":0,"persistence_ok":true,"pipeline_error":null,"pipeline_status":"LIVE","processed_fps":25.1,"quarantined_outbox_count":0,"ready":true,"roi_margin":0.2,"rtsp_reconnect_count":0,"settings_revision":0,"skipped_live_frames":40,"snapshot_failures":0,"snapshot_queue_depth":0,"source_fps":24.8,"source_frame_id":6235248,"source_generation":0,"source_kind":"cctv","source_state":"ready","stage_timings_ms":{"decode":{"count":240,"p50":31.18,"p95":34.02,"p99":37.98,"window_size":240},"inference":{"count":240,"p50":7.38,"p95":12.79,"p99":16.8,"window_size":240},"overlay":{"count":240,"p50":0.3,"p95":0.41,"p99":0.53,"window_size":240},"pass1":{"count":240,"p50":7.38,"p95":7.44,"p99":7.47,"window_size":240},"pass2":{"count":240,"p50":5.41,"p95":9.43,"p99":9.48,"window_size":240},"queue_wait":{"count":240,"p50":0.02,"p95":0.03,"p99":0.05,"window_size":240},"total":{"count":240,"p50":40.13,"p95":43.68,"p99":50.59,"window_size":240},"track":{"count":240,"p50":0.06,"p95":1.1,"p99":1.18,"window_size":240}},"staging_backpressure_events":0,"staging_capacity":32,"staging_queue_depth":0,"staging_retries":0,"status":"ok","stream_fps":25.1,"strict_counting":false,"subscribers":2,"unresolved_exits":0}
```

**OBSERVED ON HOST — recheck at 14:26 IST.** Between inspections the service changed externally. systemctl reported active since **2026-12-28 13:59:02 IST**, MainPID **1026683**, NRestarts=0, 38 tasks, MemoryCurrent=1358475264, MemoryPeak=1359212544 and CPUUsageNSec=546825973000. ps RSS 1,779,000 KiB, CPU 33.1%, elapsed 27:28, 101 FDs. Process umask still 0007 with unit 0022, protections still off. Image cmp exit 0, details OPS-01. Root 457G/213G used/221G available, 50%. NVIDIA 660 MiB used at 19%. Main DB/shm/wal 92651520/32768/4185952 B, pending DB/shm/wal 5550080/32768/4478472 B, same 0644 modes. Socket LISTEN 0/4096. Latest 250 journal records spanned Dec 24 23:30:06 – Dec 28 13:59:03 IST, same priority and keyword counts as above. Counters reset across processes, so do not subtract skipped frames or CPU counters between these samples.

**Latest GET /livez — HTTP 200** through the same socket. The boot ID is public process metadata.

```json
{"boot_id":"692dec0d70dd3e3d80112314f96a0c66","live":true,"status":"alive"}
```

**Latest GET /healthz — HTTP 200**, same single redaction.

```json
{"active_source":"[redacted camera URI]","app_version":"2.1.0-rs","audit_errors":0,"belt_direction":"auto","capture_errors":0,"capture_fps":25.1,"consecutive_db_failures":0,"conveyor_axis":"auto","corrupt_pending":[],"counting_active":true,"db_write_ms":0.77,"decode_mode":"NVDEC","effective_error_correction":true,"encode_fps":25.1,"error_correction_enabled":true,"frame_age_ms":66.6,"gpu_name":"NVIDIA GeForce RTX 3050","gpu_pipeline":"cuda_nv12_zero_copy_b2_tta","gpu_total_mb":8192,"gpu_vram_mb":659,"inference_fps":25.1,"inference_p50_ms":7.34,"inference_p95_ms":7.37,"inference_provider":"TensorRtFp16","inference_ready":true,"journal_blocked":false,"journal_capacity":128,"journal_paused":false,"journal_warning":false,"last_persist_error":null,"live":true,"logging_eligible":true,"model_mode":"TensorRT FP16 (CUDA zero-copy)","pending_inspections":0,"persistence_ok":true,"pipeline_error":null,"pipeline_status":"LIVE","processed_fps":25.1,"quarantined_outbox_count":0,"ready":true,"roi_margin":0.2,"rtsp_reconnect_count":0,"settings_revision":0,"skipped_live_frames":5,"snapshot_failures":0,"snapshot_queue_depth":0,"source_fps":25.1,"source_frame_id":41106,"source_generation":0,"source_kind":"cctv","source_state":"ready","stage_timings_ms":{"decode":{"count":240,"p50":30.82,"p95":33.06,"p99":36.9,"window_size":240},"inference":{"count":240,"p50":7.34,"p95":7.37,"p99":7.38,"window_size":240},"overlay":{"count":240,"p50":0.14,"p95":0.24,"p99":0.28,"window_size":240},"pass1":{"count":240,"p50":7.34,"p95":7.37,"p99":7.38,"window_size":240},"pass2":{"count":240,"p50":9.31,"p95":9.45,"p99":9.51,"window_size":240},"queue_wait":{"count":240,"p50":0.02,"p95":0.03,"p99":0.04,"window_size":240},"total":{"count":240,"p50":40.06,"p95":41.79,"p99":45.28,"window_size":240},"track":{"count":240,"p50":1.04,"p95":1.29,"p99":1.44,"window_size":240}},"staging_backpressure_events":0,"staging_capacity":32,"staging_queue_depth":0,"staging_retries":0,"status":"ok","stream_fps":25.1,"strict_counting":false,"subscribers":1,"unresolved_exits":0}
```

## 3. Protected Invariants & Coding-Agent Guardrails

**CONFIRMED IN SOURCE / required contract.** Treat these as release gates even where the findings identify drift.

1. Preserve adjacent and touching crates as distinct. Split merged crates in order using Kalman track prior, visual divider valley, packet-gap fallback. Assign each packet exclusively to the closest qualifying crate. Keep deterministic ties, no cross-crate borrowing. See [segment.rs:217–224](../rust_backend/crates/aavin-track/src/segment.rs#L217-L224) [segment.rs:383–400](../rust_backend/crates/aavin-track/src/segment.rs#L383-L400) [segment.rs:552–580](../rust_backend/crates/aavin-track/src/segment.rs#L552-L580) and [SYSTEM_MITIGATIONS.md:19–47](../SYSTEM_MITIGATIONS.md#L19-L47).
2. Preserve 4.5% entry-edge ROI clearance, physical span and physical center qualification (`entered_center_gate`), entry-edge flicker reset, consecutive ROI stabilization and bounded logged-occupancy anti-duplication. No counting on camera failure or clipped entry. Keep legitimate exit/re-entry possible. Cover ambiguity in BUG-12/15/24/25 before modifying locks. See [regulator.rs:1526–1569](../rust_backend/crates/aavin-track/src/regulator.rs#L1526-L1569) [regulator.rs:1890–1910](../rust_backend/crates/aavin-track/src/regulator.rs#L1890-L1910) [regulator.rs:2006–2016](../rust_backend/crates/aavin-track/src/regulator.rs#L2006-L2016) [regulator.rs:2135–2149](../rust_backend/crates/aavin-track/src/regulator.rs#L2135-L2149) and [SYSTEM_MITIGATIONS.md:49–71](../SYSTEM_MITIGATIONS.md#L49-L71).
3. A legitimately identified `blue_200` / `Purple_Packet_200` means **60 packets, 12.0 L**. Preserve raw optical counts independently. Empty stays empty. A stray detection must never displace a legitimate SKU. Keep strict counting and optional ±1 identical across Rust/Python and packaged variants. Strict wins. See [lib.rs:194–220](../rust_backend/crates/aavin-core/src/lib.rs#L194-L220) [SYSTEM_MITIGATIONS.md:72–84](../SYSTEM_MITIGATIONS.md#L72-L84).
4. No `file:` or `sim` writes into production totals, including manual triggers, retries, stale commands and rollback. Any explicit isolated replay mode must prove isolation. See [state.rs:456–468](../rust_backend/crates/aavin-server/src/state.rs#L456-L468) [web_dashboard/app.py:5153–5158](../web_dashboard/app.py#L5153-L5158). Keep `launch_dashboard.sh --python` compatible and test migrations both ways before enabling fallback.
5. **Never edit or regenerate `rust_backend/fixtures/*.json` to fit output.** Check capacity_and_dedup, cv_parity, shift_logs, tracking_and_consensus and video_replay_oracle. Add new tests beside existing fixtures. Preserve API field types, statuses, time zone, shift and idempotency keys. Never release durable rows before evidence and DB success.
6. One canonical data directory, one lifetime owner. Keep admission critical sections short. Never wait for pipeline or storage under admission/runtime, hold the quiesce mutex across callbacks, or keep DB readers through client backpressure. Preserve existing offload, bounded queues, replay eligibility and unresolved accounting. Distinguish queued, journaled, committed and acknowledged.
7. **Production fence.** Do not stop, reload, edit or shadow the factory service, read or change secrets, open production databases, touch media or lock files, or build into active target/dist. Use temporary synthetic data with independent sockets, ports and caches. No host actions outside an explicitly approved section 7 window. Preserve the three historical audit documents.

<a id="priorities"></a>

## 4. Master Priority Matrix (Summary Table)

P0 blocks safe recovery or accounting. P1 addresses high-impact reliability, parity or measured performance. P2 is bounded hardening or cleanup. P3 is conditional work. Yes means an operator window is required for the operational part. No means development and verification can be isolated. **Every live rollout still requires section 7.** A tag identifies the strongest demonstrated fact, not a claim that every potential consequence happened.

| ID | Category | Priority (P0–P3) | Evidence | Target Files | Summary | Maintenance Window Needed? |
|---|---|---|---|---|---|---|
| [BUG-01](#bug-01) | Persistence | P0 | REPRODUCED | state.rs, routes.rs, outbox.rs, staging_and_lock_tests.rs | Quarantine replay can block all journal progress | No |
| [BUG-02](#bug-02) | Persistence | P0 | REPRODUCED | state.rs, main.rs, pipeline.rs | Preserve accepted exits through compression, competing drains and stop | No |
| [BUG-03](#bug-03) | Shift | P0 | REPRODUCED | state.rs, pipeline.rs, routes.rs, app.py | Reset succeeds without a pipeline pause | No |
| [BUG-04](#bug-04) | Counting | P0 | CONFIRMED IN SOURCE | state.rs, pipeline.rs | A manual reservation can consume a legitimate automatic exit | No |
| [BUG-05](#bug-05) | Rollback | P0 | REPRODUCED | outbox.rs, db.py, app.py, launch_dashboard.sh | Python drops Rust JPEG evidence from the shared journal | Yes |
| [BUG-06](#bug-06) | Recovery | P0 | REPRODUCED | backup_and_cutover.sh, data_lock.rs | Restore overwrites a newer journal even without force | Yes |
| [BUG-07](#bug-07) | Recovery | P1 | REPRODUCED | pipeline.rs, main.rs, state.rs | Exhausted startup retries leave an alive but unavailable server | No |
| [BUG-08](#bug-08) | Lifecycle | P1 | CONFIRMED IN SOURCE | main.rs, aavin-vision.service, pipeline.rs, file.rs, rtsp.rs, jpeg.rs | Stop deadlines and worker creation failures lack end-to-end handling | No |
| [BUG-09](#bug-09) | Sources | P1 | CONFIRMED IN SOURCE | routes.rs, pipeline.rs | Rejected or timed-out switches can change the selected source | No |
| [BUG-10](#bug-10) | Video | P1 | CONFIRMED IN SOURCE | file.rs, rtsp.rs, webcam.rs | Bound file probes, empty passes and bus failure recovery | No |
| [BUG-11](#bug-11) | Video | P1 | CONFIRMED IN SOURCE | jpeg.rs, routes.rs, pipeline.rs | Stale images survive a source change | No |
| [BUG-12](#bug-12) | Tracking | P1 | HYPOTHESIS TO PROFILE | pipeline.rs, regulator.rs, state.rs, app.py | Reconnect geometry and occupied shift boundaries need sequence tests | No |
| [BUG-13](#bug-13) | Settings | P1 | CONFIRMED IN SOURCE | routes.rs, app.py | Durable and effective settings can diverge | No |
| [BUG-14](#bug-14) | Parity | P1 | REPRODUCED | app.py, aavin_inspector.py | Portable mixed SKU can be promoted to 60 and replay lacks the production gate | No |
| [BUG-15](#bug-15) | Parity | P1 | CONFIRMED IN SOURCE | app.py, refine.rs, regulator.rs | Pass-2 candidates and stabilization conditions need a shared contract | No |
| [BUG-16](#bug-16) | Tracking | P1 | REPRODUCED | hungarian.rs, detection.rs, regulator.rs, kalman.rs | Non-finite assignment cost can stop progress | No |
| [BUG-17](#bug-17) | Audit | P1 | CONFIRMED IN SOURCE | shift_logs.rs, state.rs, routes.rs | CSV repair can accept malformed history and return a successful partial tree | No |
| [BUG-18](#bug-18) | Evidence | P1 | CONFIRMED IN SOURCE | outbox.rs, snapshots.rs, state.rs | Incomplete journal rows and snapshot pairs can pass or block recovery | No |
| [BUG-19](#bug-19) | Kiosk | P1 | CONFIRMED IN SOURCE | useKioskAutoReload.ts, monitor.html, vite.config.ts, routes.rs, app.py | Reload can miss a deployment or reload into incomplete assets | No |
| [BUG-20](#bug-20) | Kiosk | P1 | CONFIRMED IN SOURCE | useSSE.ts, useCameraFeed.ts, KioskApp.tsx, LiveOperations.tsx | Silent streams have no complete recovery path | No |
| [BUG-21](#bug-21) | Frontend | P1 | CONFIRMED IN SOURCE | AuditLog.tsx | Historical read failure can display live records under the selected shift | No |
| [BUG-22](#bug-22) | Frontend | P2 | CONFIRMED IN SOURCE | App.tsx, api.ts, SettingsView.tsx, routes.rs | Passive diagnostics and stale status can reopen login | No |
| [BUG-23](#bug-23) | Python | P2 | REPRODUCED | app.py, gunicorn.conf.py | Early SSE disconnect retains subscriber queues | No |
| [BUG-24](#bug-24) | Counting | P0 | REPRODUCED | regulator.rs, app.py, pipeline.rs | Gapped non-pass history can produce a real exit before stabilization | No |
| [BUG-25](#bug-25) | Counting | P1 | REPRODUCED | regulator.rs, app.py, pipeline.rs | Unknown axis can set the center latch outside both center bands | No |
| [BUG-26](#bug-26) | Tracking | P2 | REPRODUCED | regulator.rs, consensus_accumulator_tests.rs | Same-length observation edits leave the new consensus cache stale | No |
| [SEC-01](#sec-01) | Privacy | P1 | CONFIRMED IN SOURCE | routes.rs, state.rs, outbox.rs, app.py, db.py | Keep raw quarantine details out of public health | No |
| [SEC-02](#sec-02) | Authentication | P1 | CONFIRMED IN SOURCE | routes.rs, auth.rs, app.py, .env.example | Make browser write policy explicit across both servers | No |
| [SEC-03](#sec-03) | Upload | P2 | CONFIRMED IN SOURCE | routes.rs, file.rs, app.py | Bound upload occupancy and validate content before activation | No |
| [PERF-01](#perf-01) | Storage | P1 | MEASURED BOTTLENECK | db.rs, shift_logs.rs, routes.rs | Bound full-history reconciliation and buffered exports | No |
| [PERF-02](#perf-02) | Storage | P1 | CONFIRMED IN SOURCE | pipeline.rs, state.rs, db.rs | Keep alert I/O off the vision thread | No |
| [PERF-03](#perf-03) | Python | P1 | REPRODUCED | db.py | Close SQLite connections deterministically | No |
| [PERF-04](#perf-04) | Inference | P2 | CONFIRMED IN SOURCE | engine.rs, refine.rs | Reuse BGR uploads and tiny motion buffers within a frame | No |
| [PERF-05](#perf-05) | CUDA | P1 | HYPOTHESIS TO PROFILE | engine.rs, pipeline.rs | Verify failure fencing and steady-state memory before overlap changes | No |
| [PERF-06](#perf-06) | Tracking | P2 | HYPOTHESIS TO PROFILE | segment.rs, hungarian.rs, cv.rs | Profile dense segmentation and assignment allocations | No |
| [PERF-07](#perf-07) | Journal | P2 | CONFIRMED IN SOURCE | state.rs, snapshots.rs, outbox.rs | Bound batch memory and avoid repeatedly rewriting successful evidence | No |
| [PERF-08](#perf-08) | Telemetry | P2 | CONFIRMED IN SOURCE | telemetry.rs, state.rs, main.rs, routes.rs | Avoid repeated histograms and measure SSE fan-out | No |
| [PERF-09](#perf-09) | Frontend | P2 | MEASURED BOTTLENECK | KioskApp.tsx, profiler.bench.test.tsx, bundle.test.mjs | Isolate monitor footer churn and budget initial JavaScript | No |
| [PERF-10](#perf-10) | Streaming | P3 | HYPOTHESIS TO PROFILE | overlay.rs, jpeg.rs, routes.rs | Protect measured HUD and latest-frame wins under real clients | No |
| [HEALTH-01](#health-01) | Rust | P2 | REPRODUCED | ci.yml, Cargo.toml, main.rs | Clear 25 distinct Clippy and manifest findings | No |
| [HEALTH-02](#health-02) | Python | P2 | REPRODUCED | ci.yml, db.py, cctv_stream.py | Triage the complete Python and shell inventory by risk | No |
| [HEALTH-03](#health-03) | Dependencies | P2 | REPRODUCED | install_dependencies.sh, system_doctor.sh, requirements.txt, security.yml, codeql.yml | Reconcile install paths and audit the actually deployed dependency set | No |
| [HEALTH-04](#health-04) | Packaging | P2 | CONFIRMED IN SOURCE | gst_worker.py, system_doctor.sh, aavin_inspector.py, train_rfdetr_nano.py, train_rfdetr_nano_v2.py | Consolidate identical copies without removing standalone support | No |
| [HEALTH-05](#health-05) | Maintainability | P2 | CONFIRMED IN SOURCE | app.py, pipeline.rs, state.rs, routes.rs | Extract lifecycle boundaries and handle request task failures | No |
| [HEALTH-06](#health-06) | Hardware | P1 | REPRODUCED | gpu-hardware-tests.yml, ci.yml, video_tests.rs, main.rs, config.rs, pipeline.rs | Make hardware gates reproducible and measure production-equivalent TTA | No |
| [HEALTH-07](#health-07) | Tests | P1 | REPRODUCED | statsStore.memoization.test.tsx, profiler.bench.test.tsx, kioskAutoReload.test.tsx, Navbar.tsx, QualityControl.tsx, AnalyticsView.tsx, ci.yml, package.json | Fresh locked frontend build differs from deployed assets | No |
| [HEALTH-08](#health-08) | Runbook | P1 | CONFIRMED IN SOURCE | README.md, PRODUCTION_REMEDIATION_REPORT.md, backup_and_cutover.sh, shadow_run_rust.sh, app.py | Align durability, rollback and shadow qualification with reality | No |
| [HEALTH-09](#health-09) | Inventory | P3 | CONFIRMED IN SOURCE | Cargo.toml, main.rs, performance.py, app.py, cctv_stream.py, render_launch_video.sh | Classify spike, profiling and launch assets before deletion | No |
| [OPS-01](#ops-01) | Release | P1 | OBSERVED ON HOST | launch_dashboard.sh, routes.rs, state.rs, api_tests.rs | Running image changed during audit and lacks verified provenance | Yes |
| [OPS-02](#ops-02) | Configuration | P1 | OBSERVED ON HOST | aavin-vision.service, launch_dashboard.sh, .env.example | Installed unit lacks repository protections | Yes |
| [OPS-03](#ops-03) | Permissions | P1 | OBSERVED ON HOST | aavin-vision.service, launch_dashboard.sh, data_lock.rs | Project, evidence and media directories are world writable | Yes |
| [OPS-04](#ops-04) | Operations | P2 | OBSERVED ON HOST | db.rs, state.rs, snapshots.rs, telemetry.rs | Establish storage, WAL and resource trends | Yes |
| [OPS-05](#ops-05) | Observability | P2 | OBSERVED ON HOST | main.rs, routes.rs, state.rs, app.py | Journal tail cannot demonstrate continuous health | Yes |

## 5. Detailed Findings & Actionable Notes for the Coding Agent

### Part A — Bugs, Races, Edge Cases & Security Issues (`BUG-*` / `SEC-*`)

<a id="bug-01"></a>

#### BUG-01 — Quarantine replay can block all journal progress

**P0 · Persistence · REPRODUCED**  
[state.rs:984–990](../rust_backend/crates/aavin-server/src/state.rs#L984-L990) `stage_frozen_exit` · [routes.rs:1242–1247](../rust_backend/crates/aavin-server/src/routes.rs#L1242-L1247) [outbox.rs:573–587](../rust_backend/crates/aavin-store/src/outbox.rs#L573-L587) [outbox.rs:614–639](../rust_backend/crates/aavin-store/src/outbox.rs#L614-L639) `replay_quarantined` · [state.rs:1319–1343](../rust_backend/crates/aavin-server/src/state.rs#L1319-L1343) [state.rs:1392–1411](../rust_backend/crates/aavin-server/src/state.rs#L1392-L1411) [state.rs:1517–1535](../rust_backend/crates/aavin-server/src/state.rs#L1517-L1535) `run_persistence_worker` · [staging_and_lock_tests.rs:70](../rust_backend/crates/aavin-server/tests/staging_and_lock_tests.rs#L70)

Current scratch Rust probe used real AppState and InspectionOutbox. Quarantine a malformed row while retaining its original valid JSON, fill to 127 pending, admit one 720p automatic exit, then successfully replay that row. Replay checks durable depth only. Three successive drain_batch(16) calls each returned “inspection journal full”, staged 1, durable 128. Both worker and drain insist on flushing staging first, so neither frees a slot. Shutdown can strand the accepted exit. This is a progress failure with healthy storage.

**Change.** Coordinate capacity reservations across replay and staging. Reserve briefly under admission and release it before SQLite. Also ensure the sole drain owner can process existing durable FIFO heads when staging cannot fit. Keep overflow staged and retry after acknowledgement. Never evict or acknowledge an uncommitted row. Do not reintroduce the pre-#66 retry mutex bug.

**Accept.** Recreate the exact 127 + 1 + replay schedule and a full-queue retry with a barrier. Either refuse replay cleanly until capacity is available or drain a durable prefix. Require progress, every ID committed once, stable order, zero residual depth, correct flags and a bounded shutdown. Retain [staging_and_lock_tests.rs:716](../rust_backend/crates/aavin-server/tests/staging_and_lock_tests.rs#L716) and [staging_and_lock_tests.rs:816](../rust_backend/crates/aavin-server/tests/staging_and_lock_tests.rs#L816) tests.

<a id="bug-02"></a>

#### BUG-02 — Preserve accepted exits through compression, competing drains and stop

**P0 · Persistence · REPRODUCED**  
[state.rs:1030–1046](../rust_backend/crates/aavin-server/src/state.rs#L1030-L1046) `stage_frozen_exit` · [state.rs:1227–1254](../rust_backend/crates/aavin-server/src/state.rs#L1227-L1254) `compress_staged_exit` · [state.rs:1277–1313](../rust_backend/crates/aavin-server/src/state.rs#L1277-L1313) [state.rs:1543–1584](../rust_backend/crates/aavin-server/src/state.rs#L1543-L1584) `run_persistence_worker` · [rust_backend/crates/aavin-server/src/main.rs:114–145](../rust_backend/crates/aavin-server/src/main.rs#L114-L145) · [pipeline.rs:353–383](../rust_backend/crates/aavin-server/src/pipeline.rs#L353-L383)

Fault injection on the current batch path replaced a collected exit’s snapshot with a valid 65,536×1 BGR buffer to force TurboJPEG’s 65,500-pixel dimension error. After successful admission the first flush errored, then two flushes returned Ok(0), staging 1, durable 0 throughout. This tests the encoder error branch, not expected factory dimensions. The failed raw item is consumed while only earlier encoded entries are restored. A backoff branch ignores the error. Worker receive before the flush mutex also lets reset/shutdown overtake an item. The consumer can subtract before the post-send increment. Final flush errors only print warnings, separate from unresolved frozen exits. RAM staging also has a crash window before SQLite.

**Change.** Use one FIFO drain owner, with raw or compressed head retained until durable push. Send wake/barrier requests from reset and stop, return their actual result. Reserve depth before publish, undo failed sends. If drain fails at stop, surface failure, account recoverable evidence and unresolved IDs with an explicit durable fallback where possible. Do not claim power-loss durability for RAM or block admission on JPEG/DB work.

**Accept.** Inject encoder creation, encode, disk-full and journal failures separately. Barrier-race reset, worker and SIGTERM with two IDs. Assert no wrap, overwrite or loss, exact FIFO, failed shutdown signalled if undurable, and replay once after restart. Repeat staging latency check.

<a id="bug-03"></a>

#### BUG-03 — Reset succeeds without a pipeline pause

**P0 · Shift · REPRODUCED**  
[state.rs:501–514](../rust_backend/crates/aavin-server/src/state.rs#L501-L514) `pipeline_quiesce_checkpoint` · [state.rs:542–612](../rust_backend/crates/aavin-server/src/state.rs#L542-L612) `reset_shift` · [pipeline.rs:336–350](../rust_backend/crates/aavin-server/src/pipeline.rs#L336-L350) `flush_frozen_queue` · [routes.rs:1000–1024](../rust_backend/crates/aavin-server/src/routes.rs#L1000-L1024) · [web_dashboard/app.py:6124–6137](../web_dashboard/app.py#L6124-L6137)

Scratch AppState with pipeline_started true, no checkpoint and empty queues returned Ok(()) at 2.001036883 s, epoch 1. Timeout breaks the wait and falls through. An old exit can now miss the drain and be removed as StaleEpoch. Rust checks quarantine but omits unresolved count here. Python checks pending depth and pending_retry only.

**Change.** Serialize resets, make pause acknowledgement generation-specific and require it while live. Ensure guard cleanup also covers timeout, exit and shutdown. Block admissions briefly via a transition flag, drain outside admission, recheck all queues and unresolved/quarantine under persistence serialization, rotate once and always wake. Use a typed retryable 503 in both APIs instead of generic 500 for busy. Avoid holding admission while waiting for the pipeline.

**Accept.** First reproduce the exact timeout, then overlap two resets, an in-flight frozen exit, manual persist and shutdown. No DB shift or epoch changes on failure. A successful boundary counts each pre-boundary ID once in the old shift. Test quarantine and unresolved separately in both backends.

<a id="bug-04"></a>

#### BUG-04 — A manual reservation can consume a legitimate automatic exit

**P0 · Counting · CONFIRMED IN SOURCE**  
[state.rs:736–744](../rust_backend/crates/aavin-server/src/state.rs#L736-L744) [state.rs:764–807](../rust_backend/crates/aavin-server/src/state.rs#L764-L807) `trigger_manual_inspection` · [state.rs:979–981](../rust_backend/crates/aavin-server/src/state.rs#L979-L981) `stage_frozen_exit` · [state.rs:1145–1151](../rust_backend/crates/aavin-server/src/state.rs#L1145-L1151) [state.rs:1182–1195](../rust_backend/crates/aavin-server/src/state.rs#L1182-L1195) `persist_direct_reserved` · [pipeline.rs:343–350](../rust_backend/crates/aavin-server/src/pipeline.rs#L343-L350)

Manual reserves via logged_tracks before evidence and commit. An auto exit sees DuplicateTrack, is removed and marks the regulator logged. Manual failure clears only the runtime reservation. On success a full command queue can also drop MarkTrackLogged silently.

**Change.** Represent in-flight separately from committed using session, epoch and track. Park a competing frozen exit until resolution, wake on either result, and reconcile successful marks reliably on the pipeline thread. Preserve bounded logged occupancy. Never wait for persistence while holding admission.

**Accept.** Hold persist_lock behind a barrier after reservation, deliver the same exit and force snapshot then SQL failure. Require exactly one automatic record. Repeat with success, full command channel, double-click and a reused track number after switch. No duplicate or unmarked parked crate.

<a id="bug-05"></a>

#### BUG-05 — Python drops Rust JPEG evidence from the shared journal

**P0 · Rollback · REPRODUCED**  
[outbox.rs:146–149](../rust_backend/crates/aavin-store/src/outbox.rs#L146-L149) [outbox.rs:262–297](../rust_backend/crates/aavin-store/src/outbox.rs#L262-L297) `push_entries_batch` · [db.py:654–692](../web_dashboard/db.py#L654-L692) `next_valid_or_quarantine` · [db.py:729–755](../web_dashboard/db.py#L729-L755) `replay_quarantined` · [web_dashboard/app.py:390–402](../web_dashboard/app.py#L390-L402) · [launch_dashboard.sh:67–75](../launch_dashboard.sh#L67-L75)

A current scratch Rust exit stored 70,478 and 2,624 bytes in snap_jpeg and thumb_jpeg with NULL bgr. Python returned no pixels although the record advertised evidence. Drain skips the save and can acknowledge. Corrupt record JSON sent through Python quarantine lost both JPEGs. Missing Rust binary also selects Python automatically.

**Change.** Until compatible, require empty verified queues or refuse fallback. Implement additive idempotent migrations in both directions, typed evidence handling, verbatim compressed pair preservation through quarantine/replay, atomic publish before ack, and legacy BGR/no-frame support. Preserve DataDirLock. Never acknowledge a promised image that failed to write.

**Accept.** Create the journal with each backend first. Round-trip BGR, JPEG, absent frame, corrupt metadata, repair and retry through the other. Compare image bytes, URLs, shift and crate IDs, exactly one DB commit, restart behavior and missing-binary fail-closed.

<a id="bug-06"></a>

#### BUG-06 — Restore overwrites a newer journal even without force

**P0 · Recovery · REPRODUCED**  
[backup_and_cutover.sh:31](../scripts/backup_and_cutover.sh#L31) [backup_and_cutover.sh:69–80](../scripts/backup_and_cutover.sh#L69-L80) `do_backup` · [backup_and_cutover.sh:132–172](../scripts/backup_and_cutover.sh#L132-L172) [backup_and_cutover.sh:175–210](../scripts/backup_and_cutover.sh#L175-L210) `restore_backup` · [backup_and_cutover.sh:296–318](../scripts/backup_and_cutover.sh#L296-L318) · [data_lock.rs:21–35](../rust_backend/crates/aavin-store/src/data_lock.rs#L21-L35) `DataDirLock`

On synthetic files, --backup with empty pending, add pending ID 1 leaving crates unchanged, then --restore-backup exited 0 with pending count 0. Crate watermarks miss journal-only, settings and quarantine changes. File copies lack a stopped-owner barrier, coordinated WAL handling and enforced content verification. Force archives only the main DB. Automatic Python fallback compounds BUG-05.

**Change.** Disable unattended restore. Require stopped ownership and the canonical lock, SQLite backups of both current DBs, verified manifest hashes, integrity, schema, pair identity and all mutation classes. Stage both with a crash-recoverable swap plan on the same filesystem. Refuse ambiguity, missing journal or incompatible backend. Never copy over open SQLite files, delete sidecars or auto-restore data for a binary rollback.

**Accept.** Run that exact case in a disposable root. Test WAL-only writes, quarantine-only changes, modified settings, bad digest, active lock and crash between swaps. Refusals leave both stores unchanged. Recovery yields one coherent pair and retains the newer archive.

<a id="bug-07"></a>

#### BUG-07 — Exhausted startup retries leave an alive but unavailable server

**P1 · Recovery · REPRODUCED**  
[pipeline.rs:573–630](../rust_backend/crates/aavin-server/src/pipeline.rs#L573-L630) `run_pipeline_loop` · [pipeline.rs:64–95](../rust_backend/crates/aavin-server/src/pipeline.rs#L64-L95) `InferenceRecoveryTracker` · [pipeline.rs:1044–1064](../rust_backend/crates/aavin-server/src/pipeline.rs#L1044-L1064) [pipeline.rs:1246](../rust_backend/crates/aavin-server/src/pipeline.rs#L1246) [pipeline.rs:1329–1370](../rust_backend/crates/aavin-server/src/pipeline.rs#L1329-L1370) · [rust_backend/crates/aavin-server/src/main.rs:156–183](../rust_backend/crates/aavin-server/src/main.rs#L156-L183) `serve` · [state.rs:471–483](../rust_backend/crates/aavin-server/src/state.rs#L471-L483)

In an isolated sim server with unavailable ORT, health stayed 503 ERROR with retry 3/3 at 19 and 23 s while live stayed true. SIGTERM exited 0. Startup remains in command receive after exhaustion. Separately, a failed runtime reinit leaves engine absent, treated as valid on the next frame, and successful construction resets recovery before a proven inference. Internal request_shutdown does not wake the server select.

**Change.** Use explicit disabled, starting, running, retrying and fatal states. Only a valid completed frame clears recovery debt. Bound retries across rebuilds, surface fatal status and notify HTTP shutdown through a latched channel so main returns failure. Preserve intentional no-infer mode and avoid a tight service restart loop.

**Accept.** Test missing library, transient startup failure, persistent run failure with successful constructor, failed reinit and manual SIGTERM. Assert bounded recovery or nonzero exit without external signal, no false LIVE or tracking on failed inference, subscriber termination and a single final flush.

<a id="bug-08"></a>

#### BUG-08 — Stop deadlines and worker creation failures lack end-to-end handling

**P1 · Lifecycle · CONFIRMED IN SOURCE**  
[rust_backend/crates/aavin-server/src/main.rs:110–140](../rust_backend/crates/aavin-server/src/main.rs#L110-L140) [rust_backend/crates/aavin-server/src/main.rs:176–183](../rust_backend/crates/aavin-server/src/main.rs#L176-L183) · [aavin-vision.service:13–17](../aavin-vision.service#L13-L17) · [pipeline.rs:394–411](../rust_backend/crates/aavin-server/src/pipeline.rs#L394-L411) `PipelineExitGuard` · [file.rs:248](../rust_backend/crates/aavin-video/src/file.rs#L248) [rtsp.rs:176](../rust_backend/crates/aavin-video/src/rtsp.rs#L176) [jpeg.rs:328](../rust_backend/crates/aavin-video/src/jpeg.rs#L328)

HTTP drain 5 s, GPU poller wait 500 ms and joins 3 s leave little margin under 10 s. A timeout around spawn_blocking does not stop a running join. Several worker starts convert spawn errors to None. A missing worker can look like a stalled camera.

**Change.** Propagate thread start errors through constructors and readiness. Signal all producers promptly, coordinate a single monotonic stop budget with BUG-02/07 and bounded source operations, then close subscribers and verify writer completion. Do not detach a writer or rely solely on increasing TimeoutStopSec.

**Accept.** Inject failed thread creation, half-open streams, blocked decoder and slow storage in a subprocess. Require bounded termination before configured kill deadline, socket cleanup, actionable failure and no lost accepted IDs or surviving children.

<a id="bug-09"></a>

#### BUG-09 — Rejected or timed-out switches can change the selected source

**P1 · Sources · CONFIRMED IN SOURCE**  
[routes.rs:911–936](../rust_backend/crates/aavin-server/src/routes.rs#L911-L936) `send_switch_source_now` · [pipeline.rs:725–801](../rust_backend/crates/aavin-server/src/pipeline.rs#L725-L801) `open_source` call and publication

Generation advances before try_send, so queue-full can supersede an accepted command. Expiry and generation are checked before open only. A late open can replace a healthy feed after the caller sees timeout. A non-standby worker may be marked ready before its first frame.

**Change.** Serialize accepted generation publication with enqueue, retain a distinct active generation, and revalidate deadline, cancellation and generation at commit. Require first valid frame or explicit opening state. Dispose superseded workers safely. Do not run decoder opens under runtime locks or lose old-source frozen exits.

**Accept.** With deterministic queue capacity one, test A queued, B rejected, C delayed past timeout, then D successful. Assert reply and active source agree, no opening-to-ready without frames, old feed survives failed switch and file/sim never log.

<a id="bug-10"></a>

#### BUG-10 — Bound file probes, empty passes and bus failure recovery

**P1 · Video · CONFIRMED IN SOURCE**  
[file.rs:63–77](../rust_backend/crates/aavin-video/src/file.rs#L63-L77) `probe_codec_and_fps` · [file.rs:231–248](../rust_backend/crates/aavin-video/src/file.rs#L231-L248) [file.rs:276–280](../rust_backend/crates/aavin-video/src/file.rs#L276-L280) [file.rs:292–348](../rust_backend/crates/aavin-video/src/file.rs#L292-L348) `run_one_file_pass` · [rtsp.rs:290–344](../rust_backend/crates/aavin-video/src/rtsp.rs#L290-L344) `run_rtsp_session` · [webcam.rs:117–154](../rust_backend/crates/aavin-video/src/webcam.rs#L117-L154)

Synchronous ffprobe output and worker join have no outer deadline. Empty passes can cycle at 50 ms. Bus error and clean completion can both terminate a partial pass, and a silent pull loop lacks a file progress deadline. Webcam uses empty-frame detection with less bus context than RTSP.

**Change.** Bound, cancel, kill and reap ffprobe. Distinguish EOS, error, no progress and stop using elapsed monotonic time and last valid sample. Bound empty retries, expose a sanitized cause, release pipeline on all exits and retain finite-loop semantics. Do not log camera URLs or retry invalid media forever.

**Accept.** Use fake hung probe, zero-frame and truncated clips, silent sink, EOS and device removal. Assert bounded CPU, correct loop count, prompt stop, no zombie/FD growth across 100 cycles. Keep the RTSP reconnect and NVDEC tests green.

<a id="bug-11"></a>

#### BUG-11 — Stale images survive a source change

**P1 · Video · CONFIRMED IN SOURCE**  
[jpeg.rs:76–88](../rust_backend/crates/aavin-video/src/jpeg.rs#L76-L88) `recv` · [jpeg.rs:119–126](../rust_backend/crates/aavin-video/src/jpeg.rs#L119-L126) `subscribe` · [jpeg.rs:178–190](../rust_backend/crates/aavin-video/src/jpeg.rs#L178-L190) [jpeg.rs:313–320](../rust_backend/crates/aavin-video/src/jpeg.rs#L313-L320) · [routes.rs:317–338](../rust_backend/crates/aavin-server/src/routes.rs#L317-L338) `video_feed` · [pipeline.rs:766–799](../rust_backend/crates/aavin-server/src/pipeline.rs#L766-L799)

Runtime frame state resets, but the shared watch value and an in-flight JPEG encode have no matching source-session fence. A fresh subscriber can immediately receive the last camera's evidence or an old completion while the new source opens.

**Change.** Stamp submitted and published frames with session and capture time, invalidate on switch/stall and reject late completions before publish. Send a neutral waiting state to the UI, maintain capacity-one latest delivery and zero-viewer suppression. Avoid an unbounded per-client queue.

**Accept.** Delay encoding a uniquely marked A frame, switch to B, attach a client before B is ready, then release A. Neither existing nor new viewer receives A as B. Slow clients converge to the latest B and dropping all clients stops unnecessary encoding.

<a id="bug-12"></a>

#### BUG-12 — Reconnect geometry and occupied shift boundaries need sequence tests

**P1 · Tracking · HYPOTHESIS TO PROFILE**  
[pipeline.rs:818–823](../rust_backend/crates/aavin-server/src/pipeline.rs#L818-L823) [pipeline.rs:1002–1028](../rust_backend/crates/aavin-server/src/pipeline.rs#L1002-L1028) [pipeline.rs:1371–1379](../rust_backend/crates/aavin-server/src/pipeline.rs#L1371-L1379) · [regulator.rs:785–816](../rust_backend/crates/aavin-track/src/regulator.rs#L785-L816) · [state.rs:631–635](../rust_backend/crates/aavin-server/src/state.rs#L631-L635) · [web_dashboard/app.py:3538](../web_dashboard/app.py#L3538) [web_dashboard/app.py:3590–3606](../web_dashboard/app.py#L3590-L3606) · `on_camera_reconnect_or_stall` and `_reset_motion_detector`

Explicit switch resets motion and tracks. Reconnect can retain coordinates and span priors while working dimensions change. A reset clearing occupancy under a parked crate may allow a second count. Neither field failure is proven.

**Change.** Test before changing behavior. Fence geometry-dependent pyramids, Kalman priors, snapshots and assignment by source/session and actual dimensions. Preserve compatible logged occupancy until physical departure or require a verified empty gate across a reset. Do not carry identities between unrelated cameras.

**Accept.** Run 5 MP → 720p → webcam → 5 MP, same-camera resolution renegotiation, stationary reset, short occlusion and actual exit/re-entry in both implementations. Compare per-frame qualification and one count per transit.

<a id="bug-13"></a>

#### BUG-13 — Durable and effective settings can diverge

**P1 · Settings · CONFIRMED IN SOURCE**  
[routes.rs:1071–1141](../rust_backend/crates/aavin-server/src/routes.rs#L1071-L1141) `update_settings` · [web_dashboard/app.py:6190–6221](../web_dashboard/app.py#L6190-L6221)

The Rust blocking DB job completes separately from runtime publication. A cancelled request can leave only disk updated. Overlapping requests can publish A after B committed. Margin is stored to four decimals but applied at full precision. Python serializes via a broad state lock across SQL.

**Change.** Normalize once. Use a dedicated, serialized settings operation owning commit, short runtime update, revision and tolerance unlock independently of HTTP cancellation. Preserve transient flags and partial camera-switch results. Avoid a runtime guard across DB I/O or await.

**Accept.** Barrier-test A/B completion inversion, request cancellation after commit, failed commit and restart with a five-decimal ROI. Check persisted fields and effective strict/tolerance state, monotonic revisions and exactly one required unlock in both backends.

<a id="bug-14"></a>

#### BUG-14 — Portable mixed SKU can be promoted to 60 and replay lacks the production gate

**P1 · Parity · REPRODUCED**  
[Aavin_Vision_Portable/web_dashboard/app.py:761](../Aavin_Vision_Portable/web_dashboard/app.py#L761) [Aavin_Vision_Portable/web_dashboard/app.py:814–838](../Aavin_Vision_Portable/web_dashboard/app.py#L814-L838) `CrateAccuracyRegulator.update_and_regulate` · [Aavin_Vision_Portable/web_dashboard/app.py:1809](../Aavin_Vision_Portable/web_dashboard/app.py#L1809) [Aavin_Vision_Portable/web_dashboard/app.py:1836–1845](../Aavin_Vision_Portable/web_dashboard/app.py#L1836-L1845) [Aavin_Vision_Portable/web_dashboard/app.py:2199–2207](../Aavin_Vision_Portable/web_dashboard/app.py#L2199-L2207) · [web_dashboard/app.py:5153](../web_dashboard/app.py#L5153) · [aavin_deployment_package/aavin_inspector.py:224–266](../aavin_deployment_package/aavin_inspector.py#L224-L266) `annotate_frame` · [scripts/aavin_inspector.py:75](../scripts/aavin_inspector.py#L75) [scripts/aavin_inspector.py:299](../scripts/aavin_inspector.py#L299)

An isolated AST-loaded portable regulator given 23 gold_500 and one blue_200 returned dominant gold_500, raw 24, verified 60 and blue_200 breakdown 60. Lifecycle and manual log paths lack the primary replay eligibility check. The deployment inspector counts detections with a 40 fallback and lacks equivalent stack handling. Its overlay is unsafe as a production verdict.

**Change.** Reuse the canonical decision logic via an explicitly packaged module, or mark the standalone overlay diagnostic only. Gate every persistence entry point by trusted source class. Avoid granting a stack override from presence alone or counting crate classes as packets.

**Accept.** Parameterize all deliverables over this mixed sample, pure legitimate blue/Purple, empty, stray, strict, ±1 and file/sim auto/manual. Require the same raw, verified, expected, liters and breakdown as reference, and zero replay writes.

<a id="bug-15"></a>

#### BUG-15 — Pass-2 candidates and stabilization conditions need a shared contract

**P1 · Parity · CONFIRMED IN SOURCE**  
[web_dashboard/app.py:4068–4100](../web_dashboard/app.py#L4068-L4100) [web_dashboard/app.py:1780–1803](../web_dashboard/app.py#L1780-L1803) · [refine.rs:147–182](../rust_backend/crates/aavin-infer/src/refine.rs#L147-L182) `is_candidate_in_roi` [refine.rs:249–266](../rust_backend/crates/aavin-infer/src/refine.rs#L249-L266) · [regulator.rs:880–891](../rust_backend/crates/aavin-track/src/regulator.rs#L880-L891) `get_locked_and_dom_hints` · [regulator.rs:2006–2016](../rust_backend/crates/aavin-track/src/regulator.rs#L2006-L2016) [regulator.rs:2135–2148](../rust_backend/crates/aavin-track/src/regulator.rs#L2135-L2148) [web_dashboard/app.py:2536–2544](../web_dashboard/app.py#L2536-L2544)

Python filters crops at 3% on both axes. Rust considers the axis, 4.5% clearance and a center band. At 1280×720, [50,150,350,430] clears Python's edge test but fails Rust horizontal clearance. Python exports only passed locks. Rust also exports logged and other locked results. Both ordinary lock predicates also allow six cumulative OR consecutive frames after center, even though a miss clears consecutive. A separate pure-pass path uses five confirmations. Crop differences alone do not prove changed totals.

**Change.** Add differential traces before aligning candidate selection. Resolve the cumulative-after-gap case against the consecutive requirement with domain review, preserving intentional pure-pass behavior and legitimate occlusion recovery. Never weaken center, span, edge or assignment to gain FPS.

**Accept.** Record candidate IDs, hints, lock frame and final exit for each axis near both edges, non-pass 3 frames + gap + 3, pure pass, two touching crates and flicker. Verify parity and no premature lock. Keep all existing fixture bytes.

<a id="bug-16"></a>

#### BUG-16 — Non-finite assignment cost can stop progress

**P1 · Tracking · REPRODUCED**  
[hungarian.rs:4–61](../rust_backend/crates/aavin-track/src/hungarian.rs#L4-L61) `linear_sum_assignment` · [detection.rs:212](../rust_backend/crates/aavin-track/src/detection.rs#L212) [regulator.rs:1678–1702](../rust_backend/crates/aavin-track/src/regulator.rs#L1678-L1702) · [kalman.rs:54–69](../rust_backend/crates/aavin-track/src/kalman.rs#L54-L69) `update`

A standalone build including the checkout function called with (1,1,&[f64::NAN]) timed out at 300 ms, exit 124. No comparison selects a next column, leaving the sentinel. Normal detection filtering reduces exposure. No evidence that a factory frame reached this state.

**Change.** Validate matrix shape, checked size and finiteness, reject invalid detections before prediction, and guard solver progress. Return explicit unmatched/error handling without inventing low-cost matches. Test Kalman singular-update fallback and finite geometry. Do not change valid-cost tie ordering.

**Accept.** Start with a bounded subprocess test for NaN, infinities, zero and ragged dimensions. Property-test rectangular finite inputs against the reference and invalid boxes through tracking. Require deterministic termination, no phantom exits and unchanged valid matches.

<a id="bug-17"></a>

#### BUG-17 — CSV repair can accept malformed history and return a successful partial tree

**P1 · Audit · CONFIRMED IN SOURCE**  
[shift_logs.rs:359–434](../rust_backend/crates/aavin-store/src/shift_logs.rs#L359-L434) `reconcile_db_to_shift_logs` · [state.rs:266](../rust_backend/crates/aavin-server/src/state.rs#L266) [state.rs:418–453](../rust_backend/crates/aavin-server/src/state.rs#L418-L453) [state.rs:1677–1685](../rust_backend/crates/aavin-server/src/state.rs#L1677-L1685) · [routes.rs:1304–1313](../rust_backend/crates/aavin-server/src/routes.rs#L1304-L1313) `logs_hierarchy`

Open/header errors and bad records can be skipped by ok/flatten. A nonempty file with unrecognized columns looks empty for deduplication. Append can duplicate history or concatenate onto a broken final line. External deletion after a clean generation need not set dirty. The handler logs reconciliation failure and still returns JSON success.

**Change.** Validate headers, row shape, final terminator and identity before append. Preserve suspect originals, rebuild only from verified coverage using temp + sync + rename under log serialization, invalidate summaries and leave dirty on error. Expose partial/degraded state. Keep generation checks so a concurrent failure cannot be cleared. Add bounded periodic metadata reconciliation outside GET.

**Accept.** Inject truncation, missing newline, unreadable CSV, deleted folder and concurrent append during repair. Two repairs give identical rows and totals including duplicate human IDs with distinct timestamps. Verify corrupt history remains recoverable and healthy hierarchy timing stays near baseline.

<a id="bug-18"></a>

#### BUG-18 — Incomplete journal rows and snapshot pairs can pass or block recovery

**P1 · Evidence · CONFIRMED IN SOURCE**  
[outbox.rs:300–348](../rust_backend/crates/aavin-store/src/outbox.rs#L300-L348) `decode_pending_entry_row` [outbox.rs:446–475](../rust_backend/crates/aavin-store/src/outbox.rs#L446-L475) · [snapshots.rs:196–252](../rust_backend/crates/aavin-store/src/snapshots.rs#L196-L252) `evict` [snapshots.rs:304–361](../rust_backend/crates/aavin-store/src/snapshots.rs#L304-L361) `publish` · [state.rs:1182–1193](../rust_backend/crates/aavin-server/src/state.rs#L1182-L1193)

JPEG validation only checks two initial bytes. A lone thumbnail can fall through as absent. After decode fails, typed reads in the error branch can fail again before quarantine. An invalid width storage class can therefore block the entire selected batch. Snapshot and thumbnail publish independently, with partial files on failed writes and a possible orphan full image when the second publish fails. Eviction accounts per file.

**Change.** Capture damaged rows losslessly before typed decoding, validate mutually exclusive payloads, dimensions, bounded JPEG integrity and URL consistency. Quarantine atomically. Stage both outputs before publication, use scoped cleanup and reconcile crash leftovers, evict by pair. Preserve retries and directory sync. Avoid deleting a previously committed image on retry.

**Accept.** Insert wrong SQLite types, orphan thumbnail, truncated JPEG, zero size and valid next row. Confirm bad evidence quarantines once and the good row drains. Fail each write, sync and rename then restart. Assert complete or recoverable pairs, bounded quota and no abandoned partials.

<a id="bug-19"></a>

#### BUG-19 — Reload can miss a deployment or reload into incomplete assets

**P1 · Kiosk · CONFIRMED IN SOURCE**  
[useKioskAutoReload.ts:33–52](../web_dashboard/frontend/src/hooks/useKioskAutoReload.ts#L33-L52) `verifyEntryScriptsReady` [useKioskAutoReload.ts:120–176](../web_dashboard/frontend/src/hooks/useKioskAutoReload.ts#L120-L176) · [monitor.html:8–11](../web_dashboard/frontend/dist/monitor.html#L8-L11) · [vite.config.ts:21–27](../web_dashboard/frontend/vite.config.ts#L21-L27) · [routes.rs:420–445](../rust_backend/crates/aavin-server/src/routes.rs#L420-L445) [web_dashboard/app.py:5581–5587](../web_dashboard/app.py#L5581-L5587) [web_dashboard/app.py:5633–5709](../web_dashboard/app.py#L5633-L5709)

Only script src is probed. Preloads and CSS may be absent, and success need not mean a JS MIME type. First fetched HTML can already be newer than the executing page, poisoning the baseline. The queued follow-up owns a detached abort controller that can finish after unmount. Python rollback and the Vite proxy lack matching /livez support. Python health also differs in readiness fields.

**Change.** Compare a build identifier embedded in the running document with a complete, atomically published release. Check same-origin required assets and types, retain old hashes, bind all requests to the mount generation, guard the reload call, cap retries per release. Add equivalent process boot identity, no-store liveness and explicit readiness to Python and proxy it in development. Do not reload for every tick or transient disconnect.

**Accept.** Extend [kioskAutoReload.test.tsx:138–152](../web_dashboard/frontend/src/__tests__/kioskAutoReload.test.tsx#L138-L152) tests for deployment before first probe, missing preload/CSS, HTML returned for JS, unmount during queued check, flapping old/new responses, Python and proxy. Exactly one reload for a ready changed build or boot, none for stale probes, stable boot or a bad rollout.

<a id="bug-20"></a>

#### BUG-20 — Silent streams have no complete recovery path

**P1 · Kiosk · CONFIRMED IN SOURCE**  
[useSSE.ts:414–450](../web_dashboard/frontend/src/hooks/useSSE.ts#L414-L450) `useSSE` · [useCameraFeed.ts:10–46](../web_dashboard/frontend/src/hooks/useCameraFeed.ts#L10-L46) `useCameraFeed` · [KioskApp.tsx:78–85](../web_dashboard/frontend/src/kiosk/KioskApp.tsx#L78-L85) · [LiveOperations.tsx:400](../web_dashboard/frontend/src/views/LiveOperations.tsx#L400)

SSE reopen handles CLOSED, but open without a first tick has no tick deadline. An expired tick only changes state. MJPEG watchdog runs only after an error has set unavailable. Initial hang or a frozen previously loaded image may persist without a socket error.

**Change.** Arm first and subsequent tick deadlines, recreate only the current stale EventSource with bounded jitter and one timer, rehydrate by boot/session/shift. Track first image and verified stream progress or server-side stream idle closure, refresh image on recovery. Show stale explicitly. Do not assume every multipart frame fires onLoad or replace healthy streams periodically.

**Accept.** Fake timers for silent open, one tick then silence, first image never completes, late old callbacks, visibility changes, reset during hydrate and repeated mount/unmount. Verify one active subscription, no leaked timers, recovery without page reload and no stale green verdict.

<a id="bug-21"></a>

#### BUG-21 — Historical read failure can display live records under the selected shift

**P1 · Frontend · CONFIRMED IN SOURCE**  
[AuditLog.tsx:198–226](../web_dashboard/frontend/src/views/AuditLog.tsx#L198-L226) [AuditLog.tsx:250](../web_dashboard/frontend/src/views/AuditLog.tsx#L250) [AuditLog.tsx:275–285](../web_dashboard/frontend/src/views/AuditLog.tsx#L275-L285) `exportShift` [AuditLog.tsx:534–537](../web_dashboard/frontend/src/views/AuditLog.tsx#L534-L537)

Failure sets folderCrates to null, selecting live crates while export still targets the historical shift. Clearing selection during abort can strand folderLoading. The 500-row request can also look like complete history.

**Change.** Key a loading/error/empty/success result by folder, clear on selection changes and ignore stale completions. Show retry, truncation/total and correct export scope. Never substitute live rows on a failed historical lookup.

**Accept.** Test A → B delayed response, 503, empty, 501 rows and deselect while pending. Confirm displayed identifiers, totals and export target agree and the spinner always clears.

<a id="bug-22"></a>

#### BUG-22 — Passive diagnostics and stale status can reopen login

**P2 · Frontend · CONFIRMED IN SOURCE**  
[App.tsx:115–129](../web_dashboard/frontend/src/App.tsx#L115-L129) · [api.ts:3–13](../web_dashboard/frontend/src/lib/api.ts#L3-L13) `getJson` · [SettingsView.tsx:91–115](../web_dashboard/frontend/src/views/SettingsView.tsx#L91-L115) `fetchDiagnostics` · [routes.rs:461–467](../rust_backend/crates/aavin-server/src/routes.rs#L461-L467)

An initial auth status may complete after a newer auth event. Every 401 opens a modal, including passive diagnostics fetched on mount and again on logout. Old diagnostic content can outlive authorization.

**Change.** Fence status and diagnostics by auth generation, clear protected data on logout, separate passive unauthorized display from explicit operator prompts and make abort cleanup idempotent. Preserve server-side authorization.

**Accept.** Resolve slow status after login/logout, return passive 401 and unmount during refresh. No spontaneous prompt loop, stale protected view or incorrect status. Explicit writes still prompt once.

<a id="bug-23"></a>

#### BUG-23 — Early SSE disconnect retains subscriber queues

**P2 · Python · REPRODUCED**  
[web_dashboard/app.py:771–826](../web_dashboard/app.py#L771-L826) `SSEBroker` [web_dashboard/app.py:5804–5833](../web_dashboard/app.py#L5804-L5833) `sse_stream` · [gunicorn.conf.py:36–49](../web_dashboard/gunicorn.conf.py#L36-L49)

Isolated broker/generator test closed ten generators immediately after the first tick. Ten queues remained until 33 publishes reduced them to zero. Subscription precedes generator entry and first yield precedes try/finally. Idle publishers prolong retention. Long streams also occupy finite gthread capacity.

**Change.** Subscribe inside the generator, protect initial build and first yield with finally, ensure response-close cleanup and retain bounded slow-client eviction. Budget concurrent streams with room for health/controls. Do not add independent camera-owning Gunicorn workers.

**Accept.** Test never-started response, first-yield close, build exception, shutdown and a slow consumer. Count returns to baseline without another publish. Concurrent monitor clients leave responsive API capacity.

<a id="bug-24"></a>

#### BUG-24 — Gapped non-pass history can produce a real exit before stabilization

**P0 · Counting · REPRODUCED**  
[regulator.rs:1366–1371](../rust_backend/crates/aavin-track/src/regulator.rs#L1366-L1371) `is_track_qualified_for_exit` [regulator.rs:1486–1506](../rust_backend/crates/aavin-track/src/regulator.rs#L1486-L1506) `collect_exited_crates` [regulator.rs:1890–1910](../rust_backend/crates/aavin-track/src/regulator.rs#L1890-L1910) [regulator.rs:2006–2016](../rust_backend/crates/aavin-track/src/regulator.rs#L2006-L2016) [regulator.rs:2135–2149](../rust_backend/crates/aavin-track/src/regulator.rs#L2135-L2149) · [web_dashboard/app.py:2448–2460](../web_dashboard/app.py#L2448-L2460) [web_dashboard/app.py:2536–2544](../web_dashboard/app.py#L2536-L2544) · [pipeline.rs:300–306](../rust_backend/crates/aavin-server/src/pipeline.rs#L300-L306)

Current Rust regulator (12, 0.25, 3), 1280×720 horizontal, margin 0.20, correction off, explicit box [x,150,x+340,490], one class-2 packet score 0.95 at [x+30,180,x+55,205]. Feed x = 680,680,680,miss,680,680,680,780,880,940,miss,miss,miss. Call update_and_regulate and collect_exited_crates(1280,720,"ltr",6) each frame. At frame 7 cumulative=6, consecutive=3, locked and qualified. Maximum consecutive=4. Frame 13 emitted one exit. This is a tracker result, no production DB write. The ordinary predicate accepts cumulative frames after center entry and exit checks the cumulative count again. Python has the same ordinary lock predicate.

**Change.** Define a stable-run latch set only by the required uninterrupted clean observations. Preserve that latch after genuine stabilization during physical departure. Keep the independently specified pure-pass path, center geometry, bounded occupancy and flicker reset intact. Do not demand six consecutive frames on the exit frame itself. Review expected behavior against all golden sequences before rollout.

**Accept.** Add the exact trace in both implementations first. No ordinary lock or exit on this trace under the consecutive-frame requirement. A positive control with six clean frames before loss yields one exit. Exercise pure-pass and occlusion cases separately. Escalate any golden conflict without changing fixture bytes.

<a id="bug-25"></a>

#### BUG-25 — Unknown axis can set the center latch outside both center bands

**P1 · Counting · REPRODUCED**  
[regulator.rs:1562–1569](../rust_backend/crates/aavin-track/src/regulator.rs#L1562-L1569) `is_crate_in_roi` [regulator.rs:1890–1899](../rust_backend/crates/aavin-track/src/regulator.rs#L1890-L1899) [regulator.rs:2116–2126](../rust_backend/crates/aavin-track/src/regulator.rs#L2116-L2126) · [web_dashboard/app.py:2448–2457](../web_dashboard/app.py#L2448-L2457) · [pipeline.rs:1375–1384](../rust_backend/crates/aavin-server/src/pipeline.rs#L1375-L1384)

With the BUG-24 settings, six stationary frames of explicit [70,55,370,235] and one class-2 packet gave auto roi=6, gate=true, locked=true, qualified=true. Horizontal control gave roi=0, gate=false, locked=false, qualified=false. The center (220,145) is outside both normalized 0.26–0.68 physical bands. The unknown-axis branch sets the center test true after broader ROI checks. A qualified flag alone does not prove a persisted exit. Rust auto RTSP currently forces horizontal, so prioritize webcam and axis-learning paths.

**Change.** Require physical evidence before latching while direction is unknown. Defer ambiguous cases until sufficient geometry or axis evidence exists. Align presentation and logging decisions. Keep deliberate full-frame inspection behavior and compare Python. Avoid globally forcing horizontal.

**Accept.** Exercise the same trace under both fixed axes and auto, then acquire an axis while crossing the true center. Assert no premature gate or manual eligibility, one valid eventual exit, and unchanged fixture replay.

<a id="bug-26"></a>

#### BUG-26 — Same-length observation edits leave the new consensus cache stale

**P2 · Tracking · REPRODUCED**  
[regulator.rs:113–123](../rust_backend/crates/aavin-track/src/regulator.rs#L113-L123) `obs_sync_sig` [regulator.rs:462–474](../rust_backend/crates/aavin-track/src/regulator.rs#L462-L474) `is_synced` [regulator.rs:634](../rust_backend/crates/aavin-track/src/regulator.rs#L634) [regulator.rs:955–997](../rust_backend/crates/aavin-track/src/regulator.rs#L955-L997) `compute_pass_consensus` · [consensus_accumulator_tests.rs:662–697](../rust_backend/crates/aavin-track/tests/consensus_accumulator_tests.rs#L662-L697)

In #83 build six identical central observations by update_and_regulate on [410,150,750,490] with one class-2 packet of weight 0.95. Clone the populated track, replace both public variant maps on every observation with gold_500 at the same count and weight, then compare with a fresh track populated from the same deque. Cached result blue_500, rebuilt gold_500, under horizontal and auto. Length, axis and both endpoint signatures stayed equal. The existing external mutation test changes axis and count and does not exercise a warm cache with equal signatures. No normal live mutation of this kind was demonstrated.

**Change.** Encapsulate history mutation, bump a generation or invalidate via a controlled replacement method, and keep the incremental push path fast. Migrate direct fixture callers without editing fixtures. Do not hash or rescan all 300 entries per frame solely for external test callers.

**Accept.** Add warm-cache, middle-only change and variant-map-only replacement tests. Compare exact consensus against the existing reference across axis change, clear and 300-frame eviction. Repeat the release consensus benchmark and keep its gain.

<a id="sec-01"></a>

#### SEC-01 — Keep raw quarantine details out of public health

**P1 · Privacy · CONFIRMED IN SOURCE**  
[routes.rs:447–467](../rust_backend/crates/aavin-server/src/routes.rs#L447-L467) `healthz` [routes.rs:1194–1207](../rust_backend/crates/aavin-server/src/routes.rs#L1194-L1207) · [state.rs:1937–1943](../rust_backend/crates/aavin-server/src/state.rs#L1937-L1943) [outbox.rs:538–563](../rust_backend/crates/aavin-store/src/outbox.rs#L538-L563) `list_quarantined` · [web_dashboard/app.py:5641–5643](../web_dashboard/app.py#L5641-L5643) [web_dashboard/app.py:5687](../web_dashboard/app.py#L5687) [db.py:696–719](../web_dashboard/db.py#L696-L719)

Health includes corrupt_pending from quarantine including raw_record and reasons while dedicated routes require authorization. An empty host list does not exercise this branch. Raw errors and source labels also need consistent masking before serialization.

**Change.** Return bounded counts, oldest age and stable sanitized reason codes publicly. Move detailed records behind authenticated paginated diagnostics. Keep compatibility with a safe empty/list summary field. Apply one redaction policy to camera labels, errors, logs and API responses. Avoid serializing all damaged records on each probe.

**Accept.** Use synthetic sentinel strings in bad rows and nested exceptions. Verify public JSON, SSE and captured logs omit private values, authorized repair remains usable and health latency stays bounded with a large quarantine.

<a id="sec-02"></a>

#### SEC-02 — Make browser write policy explicit across both servers

**P1 · Authentication · CONFIRMED IN SOURCE**  
[routes.rs:34–51](../rust_backend/crates/aavin-server/src/routes.rs#L34-L51) `build_router` [routes.rs:93–104](../rust_backend/crates/aavin-server/src/routes.rs#L93-L104) `require_operator_auth` · [auth.rs:135–159](../rust_backend/crates/aavin-server/src/auth.rs#L135-L159) `mint_session_cookie` · [web_dashboard/app.py:5757–5764](../web_dashboard/app.py#L5757-L5764) · [.env.example:16–23](../.env.example#L16-L23)

HttpOnly and SameSite Strict are useful. Secure is opt-in with different true-value parsing. CORS controls browser reads and does not itself validate cookie-authenticated write origins. Actual ingress TLS and proxy policy were not verified.

**Change.** Normalize booleans, configure Secure for TLS deployments, align clearing flags and explicitly enforce allowed Origin or a CSRF token for cookie-based state changes including upload. Keep intentional authenticated non-browser clients, reject wildcard credential policy and avoid trusting arbitrary forwarding headers.

**Accept.** Test same-origin operator workflows, invalid and absent origin policy, explicit non-browser token path, logout, Secure under TLS and trusted proxy configuration with synthetic identities. No real credentials in fixtures.

<a id="sec-03"></a>

#### SEC-03 — Bound upload occupancy and validate content before activation

**P2 · Upload · CONFIRMED IN SOURCE**  
[routes.rs:607–619](../rust_backend/crates/aavin-server/src/routes.rs#L607-L619) `sanitize_upload_filename` [routes.rs:683–720](../rust_backend/crates/aavin-server/src/routes.rs#L683-L720) `upload_video` [routes.rs:838–891](../rust_backend/crates/aavin-server/src/routes.rs#L838-L891) · [file.rs:63–77](../rust_backend/crates/aavin-video/src/file.rs#L63-L77) [web_dashboard/app.py:5956–6001](../web_dashboard/app.py#L5956-L6001) [Aavin_Vision_Portable/web_dashboard/app.py:2139–2164](../Aavin_Vision_Portable/web_dashboard/app.py#L2139-L2164)

Name and extension checks, quota and temporary cleanup do not establish decodability. A slow transfer can occupy admission, and sanitized name reuse can replace an existing replay. A valid extension alone can feed an unbounded media probe.

**Change.** Apply per-chunk idle and total deadlines, reserve quota atomically, validate container/codec and dimensions with a bounded local probe before publish, use unique IDs or explicit conflict. Retain same-filesystem temporary cleanup and Python parity. Avoid full-body buffering.

**Accept.** Test slow and cancelled uploads, duplicate names, truncated media, quota boundary and legitimate large files. No partial files, busy permit, overwritten active source or automatic production selection remains.

### Part B — Performance & Resource Optimizations (`PERF-*`)

<a id="perf-01"></a>

#### PERF-01 — Bound full-history reconciliation and buffered exports

**P1 · Storage · MEASURED BOTTLENECK**  
[db.rs:685–701](../rust_backend/crates/aavin-store/src/db.rs#L685-L701) [db.rs:725–753](../rust_backend/crates/aavin-store/src/db.rs#L725-L753) `iter_shift_crates_for_csv_export` · [shift_logs.rs:359–384](../rust_backend/crates/aavin-store/src/shift_logs.rs#L359-L384) · [routes.rs:1376–1399](../rust_backend/crates/aavin-server/src/routes.rs#L1376-L1399) `export_csv`

Narrow 100k scan took 69.76 ms. Reconcile + hierarchy p50 rose from 10.55 to 72.95 ms at 2k → 20k while healthy GET stayed near 0.9 ms. Repair groups the archive in memory and takes a global log lock. Export collects rows plus CSV bytes, and historical download reads the whole file.

**Change.** Track affected shift paths for normal repair, retain explicit full reconciliation on uncertain state. Use ordered keyset pages with fixed upper row ID, bounded output spool or immutable file streaming, bounded concurrent exports and prompt cancellation. Release SQLite readers before network waits. Do not sacrifice timestamp/ID disambiguation, CSV quoting or FULL durability.

**Accept.** Repeat 2k/20k, 100k and 270k tests, record peak RSS, writer p95/max and WAL growth with one stalled download. Output must match byte-for-byte on fixed input. Require bounded working memory, faster single-shift repair and no healthy GET regression beyond repeated-run noise.

<a id="perf-02"></a>

#### PERF-02 — Keep alert I/O off the vision thread

**P1 · Storage · CONFIRMED IN SOURCE**  
[pipeline.rs:800](../rust_backend/crates/aavin-server/src/pipeline.rs#L800) [pipeline.rs:1306–1311](../rust_backend/crates/aavin-server/src/pipeline.rs#L1306-L1311) · [state.rs:524–539](../rust_backend/crates/aavin-server/src/state.rs#L524-L539) `add_alert` · [db.rs:191–196](../rust_backend/crates/aavin-store/src/db.rs#L191-L196)

Runtime lock is released correctly, yet synchronous insert_alert can wait for SQLite writer contention with a 5 s busy timeout on switch and inference failure paths, delaying recovery and command replies.

**Change.** Dispatch operational alerts via a bounded writer with original time and shift ID, a visible overflow policy and shutdown drain. Preserve atomic crate-related alerts in their transaction. Avoid holding runtime or admission while waiting, and do not spawn an unbounded task per alert.

**Accept.** Hold a conflicting transaction on scratch storage during switch and repeated failures. Trace vision progress and reply deadline, assert ordered alert ownership across shift change and metrics on saturation. Keep end-to-end writer checks.

<a id="perf-03"></a>

#### PERF-03 — Close SQLite connections deterministically

**P1 · Python · REPRODUCED**  
[db.py:75–83](../web_dashboard/db.py#L75-L83) [db.py:165](../web_dashboard/db.py#L165) [db.py:332](../web_dashboard/db.py#L332) [db.py:397](../web_dashboard/db.py#L397) [db.py:414](../web_dashboard/db.py#L414) [db.py:480](../web_dashboard/db.py#L480) [db.py:526](../web_dashboard/db.py#L526) [db.py:536–541](../web_dashboard/db.py#L536-L541) `ProductionDB.get_setting`

With cyclic GC disabled, 100 get_setting calls on a temporary DB grew process FDs 4 → 205, then back to 4 after collection. SQLite connection context commits or rolls back without guaranteeing close. This demonstrates delayed release, not a permanent host leak.

**Change.** Introduce a small scoped connection helper using contextlib.closing around the transaction context. Apply consistently to read and write paths and inspect outbox lifetimes separately. Retain writer serialization and WAL policy. Do not share an unchecked cross-thread connection.

**Accept.** Loop 1,000 reads, failed transactions and cancellations with GC disabled. Require flat FD count after each scope, successful rollback, no reader blocking the scratch checkpoint and unchanged pytest results.

<a id="perf-04"></a>

#### PERF-04 — Reuse BGR uploads and tiny motion buffers within a frame

**P2 · Inference · CONFIRMED IN SOURCE**  
[engine.rs:666–680](../rust_backend/crates/aavin-infer/src/engine.rs#L666-L680) `upload_bgr_staged` [engine.rs:870–880](../rust_backend/crates/aavin-infer/src/engine.rs#L870-L880) [engine.rs:901–911](../rust_backend/crates/aavin-infer/src/engine.rs#L901-L911) [engine.rs:933–944](../rust_backend/crates/aavin-infer/src/engine.rs#L933-L944) [engine.rs:1000–1004](../rust_backend/crates/aavin-infer/src/engine.rs#L1000-L1004) [engine.rs:1295–1302](../rust_backend/crates/aavin-infer/src/engine.rs#L1295-L1302) · [refine.rs:348–364](../rust_backend/crates/aavin-infer/src/refine.rs#L348-L364)

Pass 1 and crop entry points upload the full source. One 1280×720 BGR transfer is 2,764,800 bytes even for a small crop. NV12 motion take allocates a 19,200-byte Vec each time. This copy count does not establish a live GPU bottleneck.

**Change.** Measure transfers per actual candidate. Introduce a scoped uploaded-frame handle with generation, extent and stream lifetime, pass views to crop kernels, borrow gray only through its consumer or fill reusable scratch. Avoid pointer-only identity since pooled buffers recur. Keep NV12 direct input independent.

**Accept.** Compare upload bytes, allocations, synchronization count and p50/p95/p99 for zero, one and several crops in sequential/batched modes. Require one BGR upload per unchanged source frame, no stale output at size switch and identical detections.

<a id="perf-05"></a>

#### PERF-05 — Verify failure fencing and steady-state memory before overlap changes

**P1 · CUDA · HYPOTHESIS TO PROFILE**  
[engine.rs:369–391](../rust_backend/crates/aavin-infer/src/engine.rs#L369-L391) `BoundIo::run` [engine.rs:622–666](../rust_backend/crates/aavin-infer/src/engine.rs#L622-L666) `finish_nv12_frame` · [pipeline.rs:1225](../rust_backend/crates/aavin-server/src/pipeline.rs#L1225) [pipeline.rs:1746–1787](../rust_backend/crates/aavin-server/src/pipeline.rs#L1746-L1787) `BgrBufferPool` [pipeline.rs:1997](../rust_backend/crates/aavin-server/src/pipeline.rs#L1997) [pipeline.rs:2118](../rust_backend/crates/aavin-server/src/pipeline.rs#L2118)

The binding path includes a stream drain even on error. Piggybacked pinned readback, conversion and Arc ownership make early returns and resize the important lifetime boundaries. A three-loop decoder test cannot rule out long-run VRAM or retained-capacity growth. No alias violation or CUDA leak was demonstrated.

**Change.** Instrument H2D, kernels, ORT, D2H, fence wait, outstanding pinned/device capacity and pool misses, first on isolated hardware. Fault-inject between TTA launches, bind/run, copy and completion. Fence prior work before reuse/reallocation on every exit. Keep exclusive unwrap for recycled Arc and clean evidence separate from HUD. Avoid adding blanket synchronizations.

**Accept.** Run a warm multi-hour size-cycle soak with 0/1/8 viewers, forced fallback, errors and camera reconnects. Require plateau after high-water warmup, unchanged pixel parity and IDs, no extra steady-state synchronization, no stale readback and no p95 regression.

<a id="perf-06"></a>

#### PERF-06 — Profile dense segmentation and assignment allocations

**P2 · Tracking · HYPOTHESIS TO PROFILE**  
[segment.rs:139–177](../rust_backend/crates/aavin-track/src/segment.rs#L139-L177) `cluster_packets` [segment.rs:190–208](../rust_backend/crates/aavin-track/src/segment.rs#L190-L208) [segment.rs:456–459](../rust_backend/crates/aavin-track/src/segment.rs#L456-L459) [segment.rs:493–530](../rust_backend/crates/aavin-track/src/segment.rs#L493-L530) · [hungarian.rs:14–28](../rust_backend/crates/aavin-track/src/hungarian.rs#L14-L28) · [cv.rs:1374](../rust_backend/crates/aavin-track/src/cv.rs#L1374) [cv.rs:1422–1447](../rust_backend/crates/aavin-track/src/cv.rs#L1422-L1447) [cv.rs:1479](../rust_backend/crates/aavin-track/src/cv.rs#L1479) `update_gray_160x120_core`

Packet connectivity scans candidate neighbors repeatedly, splitting clones packet values and assignment builds per-solve scratch. Cost depends on crowding. Initial live tracking p50 0.06 ms and p99 1.18 ms does not justify replacing the tracker. Existing optical flow cache already saves work.

**Change.** Add allocation and timing counters for dense fallback, split and rectangular assignment separately. Reuse vector capacities and packet indices if material. Keep deterministic tie order and pyramid invalidation on gaps, resize and errors. Do not approximate Hungarian or relax the three-tier splitter.

**Accept.** Measure 0/24/60/120 packets and 1/2/8 tracks with touching/occluded cases. Require lower measured allocations or p95 with identical closest assignments, no cache regressions and the existing optical-flow targets.

<a id="perf-07"></a>

#### PERF-07 — Bound batch memory and avoid repeatedly rewriting successful evidence

**P2 · Journal · CONFIRMED IN SOURCE**  
[state.rs:83](../rust_backend/crates/aavin-server/src/state.rs#L83) [state.rs:1408–1461](../rust_backend/crates/aavin-server/src/state.rs#L1408-L1461) `drain_batch_with_encoder` [state.rs:1478–1502](../rust_backend/crates/aavin-server/src/state.rs#L1478-L1502) · [snapshots.rs:315–361](../rust_backend/crates/aavin-store/src/snapshots.rs#L315-L361) `write_snapshot_batch` · [outbox.rs:407–432](../rust_backend/crates/aavin-store/src/outbox.rs#L407-L432) [outbox.rs:446–475](../rust_backend/crates/aavin-store/src/outbox.rs#L446-L475) [outbox.rs:718–735](../rust_backend/crates/aavin-store/src/outbox.rs#L718-L735)

#66 eliminated duplicate normal-path blob extraction and repeated COUNT queries. The new 16-item batch owns all selected media under persistence serialization. The synthetic burst showed 128 directory syncs in the live-paced path and eight in the prefilled path. Sixteen legacy 1280×720 BGR frames alone are 44,236,800 bytes. All evidence publishes before the first per-record commit. A failed later image or early DB error can make retries rewrite already-synced pairs. Quarantine collection can also hold many malformed payloads while searching for valid rows.

**Change.** Measure peak bytes and file syncs by payload type. Add a byte budget beside the row cap and bound malformed collection per pass. Consider idempotent reuse only with validated identity and complete matching evidence. Keep the single directory sync per successful batch, ordered prefix ack and commit-before-ack invariant. Avoid skipping durable writes on mere file existence.

**Accept.** Extend [staging_and_lock_tests.rs:716–721](../rust_backend/crates/aavin-server/tests/staging_and_lock_tests.rs#L716-L721) and [staging_and_lock_tests.rs:881–937](../rust_backend/crates/aavin-server/tests/staging_and_lock_tests.rs#L881-L937) with legacy payloads, an error at item 15, a stalled disk and a large corrupt prefix. Compare RSS, oldest pending age, sync calls and per-ID replay. Ensure no duplicates, exactly eight directory syncs for the existing 128-item clean burst and bounded memory under faults.

<a id="perf-08"></a>

#### PERF-08 — Avoid repeated histograms and measure SSE fan-out

**P2 · Telemetry · CONFIRMED IN SOURCE**  
[telemetry.rs:272–307](../rust_backend/crates/aavin-server/src/telemetry.rs#L272-L307) `StageTimings::snapshot` · [state.rs:1816–1817](../rust_backend/crates/aavin-server/src/state.rs#L1816-L1817) · [rust_backend/crates/aavin-server/src/main.rs:63–77](../rust_backend/crates/aavin-server/src/main.rs#L63-L77) · [routes.rs:361–402](../rust_backend/crates/aavin-server/src/routes.rs#L361-L402) `sse_stream`

Health computes inference quantiles then recomputes them in the full snapshot. Each path instantiates a new histogram while holding the timings mutex despite swapping scratch. The 4 Hz ticker already skips zero receivers and serializes once, but each stream builds initial JSON and broadcast String delivery can copy.

**Change.** Return one coherent summary, reuse scratch via disjoint mutable fields, build JSON outside the timing lock. Profile before trying shared serialized bytes or short-lived generation-keyed tick caching. Preserve reset/crate ordering, fresh initial state and bounded lag disconnect. Do not cache across shift, settings or boot changes.

**Accept.** Benchmark 0/1/8/32 receivers including a stalled reader and concurrent health requests. Compare lock hold, allocations, p99 loop gap and payload bytes. Quantiles and empty/reset semantics must match, lagged clients must rehydrate.

<a id="perf-09"></a>

#### PERF-09 — Isolate monitor footer churn and budget initial JavaScript

**P2 · Frontend · MEASURED BOTTLENECK**  
[KioskApp.tsx:78–85](../web_dashboard/frontend/src/kiosk/KioskApp.tsx#L78-L85) `selectKioskFooter` [KioskApp.tsx:281–287](../web_dashboard/frontend/src/kiosk/KioskApp.tsx#L281-L287) · [profiler.bench.test.tsx:81–88](../web_dashboard/frontend/src/__tests__/profiler.bench.test.tsx#L81-L88) [profiler.bench.test.tsx:219–247](../web_dashboard/frontend/src/__tests__/profiler.bench.test.tsx#L219-L247) · [bundle.test.mjs:1–15](../web_dashboard/frontend/src/__tests__/bundle.test.mjs#L1-L15)

The monitor committed 20 times in 20 synthetic ticks, 5.30 ms combined. FPS and latency change each time. Dashboard and quality each committed zero. Shared styles-named JavaScript contributes 260,494 of 277,611 initial monitor JS bytes. This test bursts events without actual 250 ms spacing and excludes layout, paint and image decoding.

**Change.** Use a real kiosk trace before throttling the informational footer to 1 Hz or refining imports. Measure CSS, fonts, reduced motion, paint, decode and dropped frames. Keep verdict, offline and safety transitions immediate and route splitting intact. Avoid exporting all dashboard components through a common eager import.

**Accept.** Add gzip and preload graph budgets, one wall-clock 4 Hz scenario and a slow-device trace. Preserve zero idle dashboard/quality commits, reduce footer-only work if worthwhile and show timely critical updates without blank frames.

<a id="perf-10"></a>

#### PERF-10 — Protect measured HUD and latest-frame wins under real clients

**P3 · Streaming · HYPOTHESIS TO PROFILE**  
[overlay.rs:89](../rust_backend/crates/aavin-video/src/overlay.rs#L89) `get_or_rasterize` [overlay.rs:175](../rust_backend/crates/aavin-video/src/overlay.rs#L175) `blend_channel_u8` [overlay.rs:900](../rust_backend/crates/aavin-video/src/overlay.rs#L900) · [jpeg.rs:135–137](../rust_backend/crates/aavin-video/src/jpeg.rs#L135-L137) `should_encode` [jpeg.rs:342–365](../rust_backend/crates/aavin-video/src/jpeg.rs#L342-L365) · [routes.rs:317–338](../rust_backend/crates/aavin-server/src/routes.rs#L317-L338)

The latest 32-subscriber microbenchmark held producer allocations near two per frame. It excludes TCP write buffers, proxies and browser decoding. At 25.1 FPS a 64 KiB illustrative frame implies about 1.57 MiB/s per viewer. Actual JPEG sizes and link saturation are unknown. Zero-viewer encoding already has a guard.

**Change.** Instrument actual JPEG sizes, encoded/discarded counts, age and subscriber teardown. If network-limited, cap only display cadence or quality, independent of inference and evidence. Retain integer blend, bounded glyph cache and demand-driven encoding.

**Accept.** Check idle, forced snapshot, slow/fast mixed viewers and disconnect storms. Require idle encoding stops after drain, cache stays bounded, latest-frame latency recovers, and no display policy affects counts or snapshot resolution.

### Part C — Code Health, Deduplication, Warnings & CI/Test Debt (`HEALTH-*`)

<a id="health-01"></a>

#### HEALTH-01 — Clear 25 distinct Clippy and manifest findings

**P2 · Rust · REPRODUCED**  
[ci.yml:125–131](../.github/workflows/ci.yml#L125-L131) · [rust_backend/crates/aavin-core/Cargo.toml:9](../rust_backend/crates/aavin-core/Cargo.toml#L9) [rust_backend/crates/aavin-infer/Cargo.toml:11](../rust_backend/crates/aavin-infer/Cargo.toml#L11) · [rust_backend/crates/phase0-spikes/src/main.rs:173–200](../rust_backend/crates/phase0-spikes/src/main.rs#L173-L200) · `thiserror` and `fast_image_resize`

The linked diagnostic inventory in section 2 includes all 23 Rust sites plus two manifests. CI accepts warnings. Numerics, side effects and deserialized oracle fields make an indiscriminate autofix risky.

**Change.** Remove unused thiserror from core and fast_image_resize from infer after checking feature graphs, update lock deliberately offline. Use slice arrays where supported, iterator/enumerate for loops, named types and small parameter records, derived defaults and doc fixes. Compare float bit patterns before rounding. Consume or narrowly document schema-only fields. Do not globally suppress warnings.

**Accept.** Run offline locked workspace Clippy all targets, check manifest warnings explicitly, then enforce -D warnings for rustc/Clippy with full tests including fixture parity. Require zero diagnostics and no golden updates.

<a id="health-02"></a>

#### HEALTH-02 — Triage the complete Python and shell inventory by risk

**P2 · Python · REPRODUCED**  
[ci.yml:47–54](../.github/workflows/ci.yml#L47-L54) [ci.yml:190–200](../.github/workflows/ci.yml#L190-L200) · [db.py:343](../web_dashboard/db.py#L343) [db.py:480–485](../web_dashboard/db.py#L480-L485) · [cctv_stream.py:351–384](../web_dashboard/cctv_stream.py#L351-L384) [cctv_stream.py:421–434](../web_dashboard/cctv_stream.py#L421-L434) `_cleanup_process`

CI Ruff and ShellCheck error gates are green despite 2,163 strict Ruff, 106 Bandit and six shell reports. B608 sites construct placeholder lists with bound values, so tool severity alone does not prove injection. B023 includes the watchdog capturing a loop timestamp. Cleanup can discard the process handle even if final wait fails.

**Change.** Fix loop captures, resource lifetimes, unsafe broad exception swallowing and dead imports first. Bind per-process watchdog start explicitly, close pipes and verify reap after escalation. Keep camera configuration on stdin and scrubbed environment. Review B603/B607 executable selection, test bound SQL and justify narrow suppressions only. Then modernize annotations for supported Python, format and remove shell dead assignments. Avoid blanket nosec/noqa or moving imports across required native-library setup.

**Accept.** Rerun the exact inventory and account for every removed or locally justified finding. Use fake child terminate timeout, repeated reconnect, 401 cleanup, empty/401-ID DB batches and import tests. Require no zombie or leaked credentials and ratchet CI to zero new warnings.

<a id="health-03"></a>

#### HEALTH-03 — Reconcile install paths and audit the actually deployed dependency set

**P2 · Dependencies · REPRODUCED**  
[install_dependencies.sh:139–143](../install_dependencies.sh#L139-L143) [system_doctor.sh:209–214](../system_doctor.sh#L209-L214) · [requirements.txt:3–11](../requirements.txt#L3-L11) · [security.yml:51–57](../.github/workflows/security.yml#L51-L57) [codeql.yml:21–25](../.github/workflows/codeql.yml#L21-L25) · `PIP_CMD` and `PYTHON_BIN`

Installer and repair lines use older Flask/Pillow bounds, GUI OpenCV and different ORT packages. The doctor can claim success after installing a different set. Local partial pip-audit flagged the same Pillow advisory all three times, explicitly ignored by CI. CodeQL matrix covers Python and JS/TS only.

**Change.** Build separate tested CPU/GPU and portable constraints from a common base, choose one ORT and OpenCV provider per environment and verify imports/native ABI after repair. Revalidate advisory, affected usage, available fix, owner and review date against current authoritative data before changing the exception. Keep scoped dependency scans and review Rust coverage independently.

**Accept.** Clean isolated installs, pip check, full resolved audits for each supported set, npm audit, Rust dependency checks and hardware smoke. Require truthful nonzero repair exit on failures, explicit time-bounded exceptions and no accidental provider replacement.

<a id="health-04"></a>

#### HEALTH-04 — Consolidate identical copies without removing standalone support

**P2 · Packaging · CONFIRMED IN SOURCE**  
[web_dashboard/gst_worker.py:11](../web_dashboard/gst_worker.py#L11) [scripts/gst_worker.py:11](../scripts/gst_worker.py#L11) [Aavin_Vision_Portable/scripts/gst_worker.py:11](../Aavin_Vision_Portable/scripts/gst_worker.py#L11) [aavin_deployment_package/gst_worker.py:11](../aavin_deployment_package/gst_worker.py#L11) `run` · [system_doctor.sh:209](../system_doctor.sh#L209) [Aavin_Vision_Portable/system_doctor.sh:209](../Aavin_Vision_Portable/system_doctor.sh#L209) · [scripts/aavin_inspector.py:75](../scripts/aavin_inspector.py#L75) [Aavin_Vision_Portable/scripts/aavin_inspector.py:75](../Aavin_Vision_Portable/scripts/aavin_inspector.py#L75) [train_rfdetr_nano.py:55](../scripts/train_rfdetr_nano.py#L55) [train_rfdetr_nano_v2.py:67](../scripts/train_rfdetr_nano_v2.py#L67)

Byte comparisons found identical four-way GStreamer workers, paired doctor scripts, root scripts and portable inspector and both corresponding trainers. CCTV wrappers differ. Copies multiply lint noise and allow behavioral fixes to miss packaged versions.

**Change.** Use one maintained source per identical group and deterministic packaging or a byte-comparison CI test. Inventory wrapper differences before sharing the transport core. Preserve relative worker lookup and isolated Python -I. Avoid symlinks or imports escaping standalone archives.

**Accept.** Stage each package by itself in a clean directory. Compare generated hashes and CLI behavior, simulate reconnect and prove the counting corpus and masking tests run without a parent checkout.

<a id="health-05"></a>

#### HEALTH-05 — Extract lifecycle boundaries and handle request task failures

**P2 · Maintainability · CONFIRMED IN SOURCE**  
[web_dashboard/app.py:3177](../web_dashboard/app.py#L3177) [web_dashboard/app.py:3965](../web_dashboard/app.py#L3965) `VideoCameraStream._refine_small_crates` · [pipeline.rs:536](../rust_backend/crates/aavin-server/src/pipeline.rs#L536) `run_pipeline_loop` · [state.rs:253](../rust_backend/crates/aavin-server/src/state.rs#L253) [state.rs:1586](../rust_backend/crates/aavin-server/src/state.rs#L1586) `commit_record` · [routes.rs:467](../rust_backend/crates/aavin-server/src/routes.rs#L467) [routes.rs:603](../rust_backend/crates/aavin-server/src/routes.rs#L603) [routes.rs:1312](../rust_backend/crates/aavin-server/src/routes.rs#L1312) [routes.rs:1340](../rust_backend/crates/aavin-server/src/routes.rs#L1340)

app.py has 6,421 lines, pipeline.rs 2,196, state.rs 2,202 and routes.rs 1,448. Lifecycle, I/O and domain logic share large functions. Four blocking-task joins use expect, converting task failure to request panic.

**Change.** Extract one boundary per patch after behavior tests. Start with admission/drain state machine, source transition and frame processing, then HTTP error mapping and Python pure decision helpers. Convert JoinError to sanitized 5xx and structured diagnostics. Document guard order in code. Avoid panicking on task failures and wholesale mechanical rewrites.

**Accept.** Inject failed blocking jobs into all four handlers, assert consistent error bodies and later healthy requests. Compare trace order, cancellation, schema, parity, latency and warning inventory after each extraction.

<a id="health-06"></a>

#### HEALTH-06 — Make hardware gates reproducible and measure production-equivalent TTA

**P1 · Hardware · REPRODUCED**  
[gpu-hardware-tests.yml:15–31](../.github/workflows/gpu-hardware-tests.yml#L15-L31) [ci.yml:137–144](../.github/workflows/ci.yml#L137-L144) · [video_tests.rs:45](../rust_backend/crates/aavin-video/tests/video_tests.rs#L45) [video_tests.rs:93](../rust_backend/crates/aavin-video/tests/video_tests.rs#L93) [video_tests.rs:131](../rust_backend/crates/aavin-video/tests/video_tests.rs#L131) · [rust_backend/crates/aavin-bench/src/main.rs:369–370](../rust_backend/crates/aavin-bench/src/main.rs#L369-L370) [rust_backend/crates/aavin-bench/src/main.rs:415–422](../rust_backend/crates/aavin-bench/src/main.rs#L415-L422) [rust_backend/crates/aavin-bench/src/main.rs:530–531](../rust_backend/crates/aavin-bench/src/main.rs#L530-L531) [rust_backend/crates/aavin-bench/src/main.rs:590–622](../rust_backend/crates/aavin-bench/src/main.rs#L590-L622) · [config.rs:119–127](../rust_backend/crates/aavin-server/src/config.rs#L119-L127) [pipeline.rs:1045–1054](../rust_backend/crates/aavin-server/src/pipeline.rs#L1045-L1054) · `run_oracle_clip` and `run_nvdec_5mp_bench`

First workspace run failed three hardware checks. Workflow dispatch assumes a provisioned registry, decoder and untracked recording. The strict tool uses a fixed ORT 1.31.0 path, opt-in batching and tracker axis, while service auto-selects dynamic TTA and horizontal auto-RTSP. Printed FPS is inverse median latency. p99 is missing.

**Change.** Provision a job-local registry and codec preflight, immutable authorized clips by checksum and explicit fixture path on a dedicated runner. Separate generated decoder smoke from required real oracle parity. Share engine configuration and axis logic, expose library/model/cache paths and report warmup, actual decoded/processed FPS, drops and p99. Never bless a synthetic clip as the oracle.

**Accept.** Clean runner passes listed hardware targets twice with and without a cold registry. Missing prerequisites produce a precise failure. Run both strict modes on identical original clips, compare per-frame and exit records against unchanged oracle, archive all percentiles and throughput.

<a id="health-07"></a>

#### HEALTH-07 — Fresh locked frontend build differs from deployed assets

**P1 · Tests · REPRODUCED**  
[statsStore.memoization.test.tsx:209–227](../web_dashboard/frontend/src/__tests__/statsStore.memoization.test.tsx#L209-L227) [profiler.bench.test.tsx:219–247](../web_dashboard/frontend/src/__tests__/profiler.bench.test.tsx#L219-L247) [kioskAutoReload.test.tsx:138–154](../web_dashboard/frontend/src/__tests__/kioskAutoReload.test.tsx#L138-L154) · [Navbar.tsx:42](../web_dashboard/frontend/src/components/Navbar.tsx#L42) [QualityControl.tsx:23–44](../web_dashboard/frontend/src/views/QualityControl.tsx#L23-L44) [AnalyticsView.tsx:8–15](../web_dashboard/frontend/src/views/AnalyticsView.tsx#L8-L15) · [ci.yml:165–175](../.github/workflows/ci.yml#L165-L175) · [package.json:7–10](../web_dashboard/frontend/package.json#L7-L10) [package.json:42](../web_dashboard/frontend/package.json#L42) `loadMotionFeatures` and `Navbar`

Fresh npm ci and build under the current lockfile yielded 48 diff -qr lines against tracked dist on two repeatable builds, including changed HTML and JS hashes. Both older builds matched. The merged follow-up preloads notification and motion modules, then waits 80 ms. Profiler waits 150 ms. This reduces one race but still depends on scheduling. Building before testing can conceal a stale tracked dist.

**Change.** Retain preload, await observable readiness under act, use controlled timers for retry and separate cold imports from steady-state metrics. Compare the complete built dist with tracked files including additions/deletions. Preserve per-slice memoization around navigation, verdict aggregation and elapsed plant time.

**Accept.** Repeat slow-import and shuffled-order runs at least 20 times, verify deterministic commit counts, reset and source changes. Make a scratch stale hashed asset fail CI and require both HTML entry graphs to resolve.

<a id="health-08"></a>

#### HEALTH-08 — Align durability, rollback and shadow qualification with reality

**P1 · Runbook · CONFIRMED IN SOURCE**  
[README.md:388–400](../README.md#L388-L400) [README.md:433](../README.md#L433) · [PRODUCTION_REMEDIATION_REPORT.md:171–174](../docs/PRODUCTION_REMEDIATION_REPORT.md#L171-L174) · [backup_and_cutover.sh:31](../scripts/backup_and_cutover.sh#L31) [backup_and_cutover.sh:276–287](../scripts/backup_and_cutover.sh#L276-L287) · [shadow_run_rust.sh:54–77](../scripts/shadow_run_rust.sh#L54-L77) [shadow_run_rust.sh:105–112](../scripts/shadow_run_rust.sh#L105-L112) [shadow_run_rust.sh:218–225](../scripts/shadow_run_rust.sh#L218-L225) [shadow_run_rust.sh:307–313](../scripts/shadow_run_rust.sh#L307-L313) · [web_dashboard/app.py:5652–5663](../web_dashboard/app.py#L5652-L5663) [web_dashboard/app.py:5699–5709](../web_dashboard/app.py#L5699-L5709) · `MODE` and `healthy_ok`

README describes journal-before-release and TTA default 0. Staging releases into RAM and dynamic model presence changes the default. Historical bare backup invocation defaults to dry-run. Shadow qualification accepts missing readiness/inference fields and short runs can evade advancement checks. Python reports hardcoded GPU name/size and differs in health schema.

**Change.** Publish a current superseding runbook, clearly distinguish queued versus durable and flag BUG-05/06. Require a versioned health contract and minimum settled samples. Bind qualification to child identity and isolated paths, suppress sensitive source strings. Query GPU capability or use unknown. Preserve historical audit evidence and directory refusal.

**Accept.** Exercise synthetic missing fields, wrong process, one sample, stalled frame ID, unhealthy storage and valid replay. Require failure for incomplete qualification, no false backup success, parity for supported health keys and truthful TTA state.

<a id="health-09"></a>

#### HEALTH-09 — Classify spike, profiling and launch assets before deletion

**P3 · Inventory · CONFIRMED IN SOURCE**  
[rust_backend/Cargo.toml:1–12](../rust_backend/Cargo.toml#L1-L12) [rust_backend/crates/phase0-spikes/src/main.rs:832–835](../rust_backend/crates/phase0-spikes/src/main.rs#L832-L835) · [performance.py:23](../web_dashboard/performance.py#L23) [web_dashboard/app.py:292](../web_dashboard/app.py#L292) [cctv_stream.py:26](../web_dashboard/cctv_stream.py#L26) · [render_launch_video.sh:8](../render_launch_video.sh#L8) [render_launch_video.sh:30](../render_launch_video.sh#L30) · `main` and `read_bgr_frame`

phase0-spikes remains a workspace CLI with six warnings. performance.py has live Python imports. The launch video project has a render entry point. Two ignored root onnxruntime_profile__*.json files measured 1,438 bytes each and do not represent tracked source.

**Change.** Document spike owner and repeatable purpose or isolate its CI target after checking consumers. Route future disposable profiles to a scratch directory with retention. Keep the Python helpers and launch project until a separate retirement decision. Do not clean runtime files during a code change.

**Accept.** Verify workspace metadata and CLI smoke, Python imports, standalone packaging and renderer paths. Fresh test runs should leave no new root profiles.

### Part D — Live Service & Deployment Findings (`OPS-*`)

<a id="ops-01"></a>

#### OPS-01 — Running image changed during audit and lacks verified provenance

**P1 · Release · OBSERVED ON HOST**  
[launch_dashboard.sh:67–75](../launch_dashboard.sh#L67-L75) [launch_dashboard.sh:93–100](../launch_dashboard.sh#L93-L100) · [routes.rs:420–445](../rust_backend/crates/aavin-server/src/routes.rs#L420-L445) `livez` [state.rs:49–60](../rust_backend/crates/aavin-server/src/state.rs#L49-L60) `server_boot_id` · [api_tests.rs:192–198](../rust_backend/crates/aavin-server/tests/api_tests.rs#L192-L198)

PID 415854 mapped a deleted 15,102,416-byte executable dated Dec 25 15:53:00. Release path held 15,109,632 bytes dated Dec 28 13:08:04, cmp exit 1. Live liveness lacked boot_id. A later externally started PID 1026683 now matches the on-disk 15,309,528-byte image and has boot_id. This resolves the observed image mismatch. Its Dec 28 13:58:56 mtime precedes the 14:17:45 and 14:19:45 merges of #83/#84. This is not proof of the included commits. Current locked frontend output differs from tracked dist. Verify build provenance before rollout.

**Change.** Use section 7 only. Capture the running executable before stopping, obtain its trusted matching frontend and launcher, release a verified bundle as a unit and embed build SHA plus asset manifest identity in future diagnostics. Do not assume restarting the current path is rollback.

**Accept.** Match process image against authorized artifact, check HTML no-store and every preload, stable boot ID across probes, changed ID on intentional restart, advancing frames and both kiosk paths.

<a id="ops-02"></a>

#### OPS-02 — Installed unit lacks repository protections

**P1 · Configuration · OBSERVED ON HOST**  
[aavin-vision.service:9–35](../aavin-vision.service#L9-L35) · [launch_dashboard.sh:26–35](../launch_dashboard.sh#L26-L35) [launch_dashboard.sh:78](../launch_dashboard.sh#L78) · [.env.example:9–23](../.env.example#L9-L23) [.env.example:32–34](../.env.example#L32-L34) · `AAVIN_ENV_FILE` and `EnvironmentFile`

Installed 794-byte root-owned 0644 unit differs. No optional EnvironmentFile or explicit host directive there. No drop-ins, operator env file absent. Unit umask 0022, process 0007. Running process benefits from launcher umask, but systemd sandbox settings are disabled. Launcher can source project configuration as shell.

**Change.** Reconcile reviewed unit and environment ownership via section 7. Validate shell/systemd parsing compatibility and precedence offline. Keep socket proxy and GPU/library/cache access. Do not copy example values, expose live configuration, enable TCP inadvertently or assume ProtectSystem=full protects project files under home.

**Accept.** After authorized rollout compare effective properties, process umask, backend/source class, startup timing, GPU provider, proxy connectivity and write paths. Verify no accidental Python fallback.

<a id="ops-03"></a>

#### OPS-03 — Project, evidence and media directories are world writable

**P1 · Permissions · OBSERVED ON HOST**  
[aavin-vision.service:7–12](../aavin-vision.service#L7-L12) [aavin-vision.service:25–31](../aavin-vision.service#L25-L31) · [launch_dashboard.sh:26–35](../launch_dashboard.sh#L26-L35) [launch_dashboard.sh:78](../launch_dashboard.sh#L78) · [data_lock.rs:21–35](../rust_backend/crates/aavin-store/src/data_lock.rs#L21-L35) · `DataDirLock::acquire` and `UMask`

Project root, dashboard, snapshots and uploads had 0777 modes. SQLite files and sidecars were 0644. Sensitive configuration files were 0600, but writable containing directories weaken path integrity. Actual reachability depends on ancestors and ACLs. Group and proxy needs must be checked.

**Change.** Inventory owners, ACLs, trusted ancestors and proxy traversal first. Use targeted changes in section 7, move toward immutable release and separate service-owned data. Preserve existing lock inode and socket group access. Avoid broad recursive chmod/chown or changing credentials.

**Accept.** Check explicit modes, service read/write and approved proxy access, no untrusted write to executable parents or data, new files have intended modes and cross-backend exclusivity remains.

<a id="ops-04"></a>

#### OPS-04 — Establish storage, WAL and resource trends

**P2 · Operations · OBSERVED ON HOST**  
[db.rs:191–196](../rust_backend/crates/aavin-store/src/db.rs#L191-L196) · [state.rs:297–298](../rust_backend/crates/aavin-server/src/state.rs#L297-L298) · [snapshots.rs:196–252](../rust_backend/crates/aavin-store/src/snapshots.rs#L196-L252) · [telemetry.rs:234–247](../rust_backend/crates/aavin-server/src/telemetry.rs#L234-L247) · `AsyncSnapshotWriter::start` and `evict`

Recordings occupied 29G, snapshots 4.5G against the configured 7-day/5 GiB policy. Main and journal WAL files were each roughly 4 MiB. One snapshot cannot establish checkpoint starvation, capacity exhaustion, skipped-frame rate or a VRAM leak.

**Change.** Collect day/shift deltas for disk, oldest retained pair, queue age, write latency, RSS/FD/VRAM, skips per source generation, frame age and error rates. Agree a recording retention owner and headroom threshold. Checkpoint only under section 7 conditions. Do not infer backlog from allocated WAL size or delete evidence to clear alarms.

**Accept.** Test dashboards with a slow scratch reader and disk pressure. Confirm alerts before admission pauses, checkpoint recovery after reader release and no unexplained monotone growth over an authorized full shift.

<a id="ops-05"></a>

#### OPS-05 — Journal tail cannot demonstrate continuous health

**P2 · Observability · OBSERVED ON HOST**  
[rust_backend/crates/aavin-server/src/main.rs:63–78](../rust_backend/crates/aavin-server/src/main.rs#L63-L78) [routes.rs:447–461](../rust_backend/crates/aavin-server/src/routes.rs#L447-L461) [state.rs:1802–1825](../rust_backend/crates/aavin-server/src/state.rs#L1802-L1825) [web_dashboard/app.py:5633–5655](../web_dashboard/app.py#L5633-L5655) · `healthz` and `build_health_payload`

The initial 250-entry journal tail ended on Dec 25. The refreshed tail ended at the Dec 28 service start plus one second, about 27 minutes before the second sample. Dashboard logs were CSV records. Neither source supplies continuous frame and persistence history. A successful health GET is point-in-time evidence only.

**Change.** Add a low-frequency, bounded external readiness and frame-progress check through the authorized socket, with sanitized summaries on state transitions. Distinguish idle/standby, failed inference, blocked persistence and source stall. Keep detailed audit data and secrets out of metrics.

**Accept.** Exercise stale frame ID, degraded status, unavailable socket and journal blockage in staging. Verify alert and recovery, bounded output volume, no raw camera or quarantine payload and no automatic production reset.

<a id="phases"></a>

## 6. Recommended Execution Plan for the Coding Agent

### Phase 1: P0 Correctness/Safety

1. Freeze the candidate SHA and reproduce the reproduced P0 failures in subprocesses. Keep fixtures read-only. Add an ID-level transition trace for frozen → staged → durable → committed → acknowledged. Work on BUG-01/02/04 together in state, pipeline and staging tests. Then BUG-03 using the same drain barrier. Handle BUG-24 and BUG-25 with the first tracking change. Maintain a single owner for consumer state and keep admission free of I/O.
2. Pair BUG-05/06/18 with a two-backend schema and evidence matrix. Disable unsafe automatic fallback and restore before making migration changes. Prove rollback on scratch pairs including faulted rows. Update qualification expectations in HEALTH-08. **Gate** — no lost accepted IDs, successful drain or explicit durable unresolved record, one count per transit and no silent data restore.
3. Resolve remaining P1 correctness before performance work. Group BUG-07–12 and BUG-16 with decoder and lifecycle tests. Handle BUG-13–15 with Python/Rust parity, then BUG-17 and BUG-19–21 with archive, source and UI contracts. Address SEC-01/02 and make upload validation SEC-03 part of the source work. Keep tests for untrusted/corrupt inputs synthetic. Escalate unresolved business semantics before changing count rules.

### Phase 2: P1 Measured Performance

1. Establish HEALTH-06 on isolated GPU hardware. Run release `aavin-bench all --strict` and `aavin-bench all --strict --batched-tta` there, using authorized original fixtures and separate caches. Compare candidate and control with identical warmup, resolution, model, provider, subscriber counts and input sequence. Report distribution across at least five repeats, including p99, wall-clock FPS, drops, resource peaks and parity. Fail any count or evidence divergence.
2. Address PERF-01/02/03 with storage and FD probes, then profile PERF-04/05/06 together on the same recordings. Only retain optimizations beyond run-to-run noise. Measure PERF-07/08 under mixed traffic and PERF-09/10 on actual kiosk hardware. **Gate** — preserve healthy history/cache, HUD, flow, staging and fan-out gains. No growing queue, memory or FD trend after warmup.

### Phase 3: P2 Code Health & Zero Warnings

1. Fix BUG-22/23/26 and HEALTH-07 with explicit lifecycle tests. Consolidate verified identical packages under HEALTH-04 before applying HEALTH-02 formatting churn. Track all warning sites in section 2. For HEALTH-01 keep numerics and workspace changes separate. Treat reviewed static-analysis exceptions as documented decisions with scope and rationale.
2. Resolve HEALTH-03 using clean environments and align current operator guidance per HEALTH-08. Extract small boundaries in HEALTH-05 only after characterization tests. Classify HEALTH-09 without opportunistic deletion. **Gate** — no unexplained diagnostics, all deployment sets reproducible, no new generated artifacts or drift.

### Phase 4: Final Full Verification

Repeat section 2 in a fresh temporary archive. Compare both dist entry graphs, test with and without the dynamic model, run all workflow hardware tests, true original-clip parity, multi-hour soak, concurrent reset/manual/auto/CSV fault suite, both fallback directions and process SIGTERM. Verify the tracked fixtures against the starting commit and review the entire diff. Record skipped requirements as NOT VERIFIED and hold release until required gates close. Deliver signed release and rollback bundles, hashes, isolated backup-restore rehearsal and operator checklist for OPS-01–05. No autonomous service action.

<a id="window"></a>

## 7. Maintenance-Window Action Plan (Operator-Executed / Live Host Only)

**STOP — operator only, explicit approved outage required. These are proposed commands, never executed against the host during this audit.** Rehearse on a disposable deployment first. Stop the belt with a cleared gate, inhibit new traffic and manual triggers, disable external automation that could start a writer, and arrange independent physical count reconciliation. Do not run with an occupied conveyor. If any check fails, keep the belt stopped and preserve both databases. Do not remove a lock, force a stop, print raw environment or health payloads, or use the current restore/automatic Python rollback helpers.

### A. Prepare and preserve the actual recovery image

Run as the authorized `aavin` operator in one dedicated Bash session with sudo for systemd and root-owned files only. Commands assume reviewed root-controlled offline releases at the two **proposed** staging paths below, each containing `aavin-server`, `launch_dashboard.sh`, `dist/` and a trusted verified `SHA256SUMS`, plus the candidate `aavin-vision.service`. Require a signed or independently authenticated complete manifest, matching model, runtime libraries, schema compatibility and a tested previous UI. The previous binary must match the mapped process. If provenance is unknown or rollback is unavailable, **defer the outage**. Check disk capacity for both backups and duplicate artifacts. No environment change is implicit.

```bash
set -euo pipefail
umask 077
test "$(id -un)" = aavin
ROOT=/home/aavin/Projects/Aavin-RFDETR
DATA="$ROOT/web_dashboard"
UNIT=aavin-vision.service
SYS="/etc/systemd/system/$UNIT"
SOCK=/run/aavin-vision/gunicorn.sock
BIN="$ROOT/rust_backend/target/release/aavin-server"
UI="$DATA/frontend/dist"
NEW=/srv/aavin/releases/approved
OLD=/srv/aavin/releases/previous
cd "$ROOT"
for rel in "$NEW" "$OLD"; do
  test -x "$rel/aavin-server" && test -f "$rel/dist/index.html" || exit 1
  test -f "$rel/dist/monitor.html"
  test -f "$rel/launch_dashboard.sh"
  test -z "$(find "$rel" -type l -print -quit)"
  (cd "$rel" && sha256sum --quiet --strict -c SHA256SUMS)
done
systemd-analyze verify "$NEW/$UNIT"
systemctl is-active --quiet "$UNIT"
pid=$(systemctl show "$UNIT" -p MainPID --value)
test "$pid" -gt 1
cmp -s "/proc/$pid/exe" "$OLD/aavin-server"
df -h "$ROOT" "$HOME"
namei -l "$BIN" "$UI" "$DATA" "$SOCK"
getfacl -p "$ROOT" "$DATA" "$DATA/snapshots" "$DATA/uploads" "$ROOT/backups"
B=$(mktemp -d "$HOME/aavin-window.XXXXXXXX")
printf 'Record protected recovery path %s\n' "$B"
install -m 0700 "/proc/$pid/exe" "$B/running-server"
cmp -s "$B/running-server" "$OLD/aavin-server"
cp -a "$UI" "$B/dist-as-found"
cp -p "$ROOT/launch_dashboard.sh" "$B/launcher-as-found"
cp -p "$SYS" "$B/$UNIT"
cp -p "$BIN" "$B/disk-server"
systemctl show "$UNIT" -p MainPID -p NRestarts -p DropInPaths -p UMask -p ProtectSystem
test -z "$(systemctl show "$UNIT" -p DropInPaths --value)"
```

Review ACLs and owner trust for every path component including the shell-sourced configuration and release parents. Abort on unexpected links, drop-ins, ACLs, mount boundaries or owners. The protected recovery directory must be outside the project. Preserve the previous operator configuration separately through the existing secret-management process. If migrating to the optional environment file, prevalidate the same nonsecret keys and intended precedence offline. Use a separately approved protected deployment and never paste secret assignments in commands.

### B. Drain, stop and back up both stores

The preflight below requires the audited Rust health contract. Adapt only after reviewing any intentional schema changes. A degraded or unresponsive service needs a separate incident procedure. Never bypass an unknown queue depth. Ensure no unprocessed physical exits remain and retain an approved evidence/CSV filesystem backup in addition to the database pair.

```bash
get_local() { curl --silent --show-error --fail --max-time 5 --unix-socket "$SOCK" "http://localhost$1"; }
check_drained() {
  get_local /healthz | python3 -I -c '
import json,sys
d=json.load(sys.stdin)
keys=("pending_inspections","staging_queue_depth","snapshot_queue_depth","quarantined_outbox_count","unresolved_exits")
if not (d["ready"] is True and d["persistence_ok"] is True and
        d["journal_blocked"] is False and d["journal_paused"] is False and
        all(d[k]==0 for k in keys)):
    sys.exit("Hold. Readiness or drain check failed")
'
}
check_drained
sleep 3
check_drained
test "$(systemctl show "$UNIT" -p MainPID --value)" = "$pid"
sudo systemctl stop "$UNIT"
test "$(systemctl show "$UNIT" -p ActiveState --value)" = inactive
test "$(systemctl show "$UNIT" -p Result --value)" = success
test "$(systemctl show "$UNIT" -p MainPID --value)" = 0
test ! -S "$SOCK"
```

Review the stop result and sanitized shutdown warnings before continuing, especially BUG-02. Keep all writers fenced. **REPRODUCED in scratch only.** The helper completed backup and optional checkpoint on an isolated synthetic pair and refused a subsequent nonempty journal. Systemd and release moves remain **NOT VERIFIED**. The following helper acquires the existing data lock without creating or truncating it. SQLite online backup incorporates committed WAL contents. Checkpoints are optional and only allowed with verified backups, stopped writers and separate approval. The default performs no explicit checkpoint. SQLite can itself checkpoint on final close.

```bash
backup_pair() {
  python3 -I - "$DATA" "$1" "$2" <<'PY'
import contextlib,fcntl,hashlib,os,pathlib,sqlite3,sys
data,dst=map(pathlib.Path,sys.argv[1:3])
dst.mkdir(mode=0o700,exist_ok=False)
fd=os.open(data/".aavin_data_dir.lock",os.O_RDWR|os.O_NOFOLLOW)
fcntl.flock(fd,fcntl.LOCK_EX|fcntl.LOCK_NB)
names=("aavin_production.db","pending_inspections.db")
def verify(c):
    if c.execute("PRAGMA integrity_check").fetchall()!=[("ok",)]:
        sys.exit("Hold. Integrity check failed")
def connect(p):
    if p.is_symlink() or not p.is_file():
        sys.exit("Hold. Missing or linked database")
    return sqlite3.connect(p.as_uri()+"?mode=rw",uri=True,timeout=2)
with contextlib.ExitStack() as stack:
    sources=[]
    for name in names:
        src=stack.enter_context(contextlib.closing(connect(data/name)))
        sources.append(src)
        verify(src)
        with contextlib.closing(sqlite3.connect(dst/name)) as target:
            src.backup(target)
            verify(target)
    checks=("SELECT count(*) FROM pending",
            "SELECT count(*) FROM quarantined_pending WHERE resolved_at IS NULL",
            "SELECT count(*) FROM unresolved_exits WHERE resolved_at IS NULL")
    if any(sources[1].execute(q).fetchone()[0] for q in checks):
        sys.exit("Hold. Retain backup and resolve outstanding work")
    with (dst/"SHA256SUMS").open("x") as m:
        for name in names:
            with (dst/name).open("rb") as f:
                print(hashlib.file_digest(f,"sha256").hexdigest(),name,file=m)
    if sys.argv[3]=="checkpoint":
        for src in sources:
            busy,log,done=src.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone()
            if busy or log!=0 or done!=0:
                sys.exit("Hold. Checkpoint incomplete")
os.close(fd)
PY
  (cd "$1" && sha256sum --quiet --strict -c SHA256SUMS)
}
backup_pair "$B/before" backup
# Optional, ONLY after separate approval while still stopped
# backup_pair "$B/checkpoint-copy" checkpoint
```

Move a verified protected copy to approved independent storage before rollout. Compare expected active shift, per-shift totals, latest IDs, evidence and backup readability in an isolated recovery environment. A busy lock, nonempty journal, failed integrity check or changed source data stops this procedure. Never unlink WAL/SHM manually.

### C. Target permissions, install coherent artifacts and start

The modes below assume aavin owns the data, only its trusted group needs data access, and the approved reverse proxy uses the Unix socket. Confirm before applying. If separate static-file readers exist, provision narrowly scoped traversal/read ACLs first. Inventory existing children independently. This example restricts parents and database files without bulk-changing archived media. Do not loosen the two 0600 files.

```bash
test "$(systemctl show "$UNIT" -p ActiveState --value)" = inactive
dirs=("$ROOT" "$DATA" "$DATA/uploads" "$DATA/snapshots" "$DATA/logs" "$ROOT/recordings" "$ROOT/backups")
files=()
for db in "$DATA/aavin_production.db" "$DATA/pending_inspections.db"; do
  for f in "$db" "$db-wal" "$db-shm"; do
    test ! -L "$f"
    if test -e "$f"; then files+=("$f"); fi
  done
done
for f in "${dirs[@]}" "${files[@]}"; do
  test ! -L "$f"
  test "$(stat -c '%U:%G' "$f")" = aavin:aavin
done
getfacl -p "${dirs[@]}" "${files[@]}" > "$B/permissions.acl"
chmod 0750 "${dirs[@]}"
chmod 0640 "${files[@]}"
test -x "$ROOT/launch_dashboard.sh"
deploy_release() {
  local rel=$1 image=$2 tag=$3 tmpui tmpbin tmplaunch
  test "$(systemctl show "$UNIT" -p ActiveState --value)" = inactive || return 1
  test ! -L "$UI" && test ! -L "$BIN" || return 1
  cmp -s "$image" "$rel/aavin-server" || return 1
  tmpui=$(mktemp -d "$DATA/frontend/.rollout.XXXXXXXX")
  cp -a "$rel/dist/." "$tmpui/"
  chmod 0750 "$tmpui"
  diff -qr "$rel/dist" "$tmpui"
  tmpbin=$(mktemp "$(dirname "$BIN")/.server.XXXXXXXX")
  tmplaunch=$(mktemp "$ROOT/.launcher.XXXXXXXX")
  install -m 0750 "$image" "$tmpbin"
  install -m 0750 "$rel/launch_dashboard.sh" "$tmplaunch"
  test ! -e "$DATA/frontend/.saved-$tag"
  mv -T "$UI" "$DATA/frontend/.saved-$tag"
  mv -T "$tmpui" "$UI"
  mv -T "$tmpbin" "$BIN"
  mv -T "$tmplaunch" "$ROOT/launch_dashboard.sh"
  cmp -s "$BIN" "$image"
}
tag=$(basename "$B")
deploy_release "$NEW" "$NEW/aavin-server" "$tag"
sudo install -o root -g root -m 0644 "$NEW/$UNIT" "$SYS"
sudo systemd-analyze verify "$SYS"
sudo systemctl daemon-reload
sudo systemctl start "$UNIT"
```

The filesystem moves occur under a stopped service and fenced traffic. On a partial install, keep it stopped, inspect staged files and recover a complete tested set before any start. Coordinate old hashed asset retention for already-open dashboard sessions. Do not start a missing-dist launcher that would build on the factory host.

### D. Smoke, observe and decide

After warmup and before resuming the belt, require active Rust, the expected provider and source, advancing capture IDs, health, stable process identity, no growing queues and reachable operator and monitor interfaces. No write endpoints are needed. Inspect proxy access independently using the authorized local UI.

```bash
smoke_release() {
  local expected=$1 mode=$2 p
  systemctl is-active --quiet "$UNIT"
  p=$(systemctl show "$UNIT" -p MainPID --value)
  cmp -s "/proc/$p/exe" "$expected"
  systemctl show "$UNIT" -p MainPID -p NRestarts -p UMask -p ProtectSystem \
    -p PrivateTmp -p NoNewPrivileges -p ProtectKernelTunables -p ProtectControlGroups \
    -p RestrictSUIDSGID -p LimitNOFILE
  grep '^Umask:' "/proc/$p/status"
  python3 -I - "$SOCK" "$mode" <<'PY'
import json,re,subprocess,sys,time
def get(path,headers=False):
    return subprocess.check_output(["curl","-fsS","--max-time","5","--unix-socket",sys.argv[1],
        *(["-D","-","-o","/dev/null"] if headers else []),"http://localhost"+path])
previous=None
for i in range(2):
    l=json.loads(get("/livez"))
    d=json.loads(get("/healthz"))
    if not (l["live"] and d["ready"] and d["persistence_ok"] and d["inference_ready"]
            and d["pipeline_status"]=="LIVE" and d["source_kind"]=="cctv"
            and d["decode_mode"]=="NVDEC" and d["inference_provider"]=="TensorRtFp16"
            and d["frame_age_ms"]<5000):
        sys.exit("Hold. Unexpected service state")
    current=(l.get("boot_id"),d["source_frame_id"])
    if sys.argv[2]=="candidate" and not current[0]:
        sys.exit("Hold. Missing boot identity")
    if previous and (previous[0]!=current[0] or current[1]<=previous[1]):
        sys.exit("Hold. Restart or stale source")
    previous=current
    if not i:
        time.sleep(3)
for path in ("/","/monitor"):
    body=get(path)
    if sys.argv[2]=="candidate" and b"no-store" not in get(path,True).lower():
        sys.exit("Hold. Cache policy")
    assets=set(re.findall(rb'(?:src|href)="(/assets/[^"]+)"',body))
    if not assets:
        sys.exit("Hold. Missing entry graph")
    for asset in assets:
        h=get(asset.decode(),True).lower()
        if b"text/html" in h:
            sys.exit("Hold. Unexpected asset type")
print("Read-only smoke passed")
PY
  check_drained
}
smoke_release "$NEW/aavin-server" candidate
```

Compare effective properties with [aavin-vision.service:13–35](../aavin-vision.service#L13-L35), verify socket ownership, current-frame freshness, SSE and MJPEG in both views, kiosk recovery and resource plateau. Check sanitized warnings and confirm no new errors, skipped-frame burst or stale evidence. Under operator supervision resume a controlled physical batch, reconcile real counts to independent observations and monitor one shift. Hold on any discrepancy. Avoid creating artificial live inspections.

### E. Roll back software, preserve newer data

Stop the belt and fence traffic again. If the candidate is healthy enough to drain, use the following in the same prepared session. If it failed to start, do not force the check through a restart loop. Obtain an operator-confirmed stopped state, review failure and queue evidence, and take a new pair backup before any manual recovery. An incompatible migration requires a separately reviewed data migration. **Never restore a pre-window DB over production as software rollback.**

```bash
check_drained
sudo systemctl stop "$UNIT"
test "$(systemctl show "$UNIT" -p ActiveState --value)" = inactive
test "$(systemctl show "$UNIT" -p Result --value)" = success
backup_pair "$B/after-candidate" backup
cmp -s "$B/running-server" "$OLD/aavin-server"
deploy_release "$OLD" "$B/running-server" "$tag-candidate"
sudo install -o root -g root -m 0644 "$B/$UNIT" "$SYS"
sudo systemctl daemon-reload
sudo systemctl start "$UNIT"
smoke_release "$B/running-server" previous
```

Validate restored unit properties against the pre-window record. Keep safe file modes. For a demonstrated permission regression, compare `getfacl` with the protected record and restore only the approved required access under a stopped service. Do not automatically reinstate world-write. Reconcile both post-window stores, ID continuity and physical counts before resuming. Keep archived artifacts outside served paths per retention policy. Python fallback requires BUG-05 compatibility and an independently tested approved switch. A separate data recovery requires BUG-06, a verified coherent pair, retained newer copies and explicit operator sign-off.

## 8. Explicitly Deferred / Do-Not-Overengineer Items

- **HYPOTHESIS TO PROFILE** — CUDA graphs, additional ORT streams, extra decoder workers and global synchronization rewrites. No trace establishes a gain. First isolate transfer/fence costs and demonstrate failure-safe lifetimes in PERF-04/05.
- **MEASURED BOTTLENECK** — Replacing Hungarian, optical flow, integer HUD or watch fan-out wholesale is disproportionate to the measured stage costs. Fix invalid inputs and test dense cases. Preserve the proven bounded paths.
- **CONFIRMED IN SOURCE** — Avoid a queue broker, replacement database, blind indexes, per-request checkpoints or weaker synchronous policy. The immediate problems are ownership and recovery. Use scratch reader pressure and query plans before storage redesign.
- **OBSERVED ON HOST** — No evidence from this sample justifies clearing WAL, pruning factory media, rotating credentials, changing GPU drivers or assuming a leak. Require trends, retention authority and the operator window.
- **REPRODUCED** — Kiosk profiler totals alone do not justify removing animation, replacing React or polling all dashboard data. Verify real device paint and decoding. Keep lazy chunks, selectors and explicit stream recovery.
- **CONFIRMED IN SOURCE** — Preserve historical audit records, packaging entry points and golden oracles. Defer deleting spikes, launch assets and ignored profiles until ownership and callers are known. A green synthetic decoder run never authorizes a production parity waiver.

