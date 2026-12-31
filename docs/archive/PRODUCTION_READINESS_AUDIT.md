# Aavin-RFDETR production readiness audit and repair handoff

> [!NOTE]
> Historical record. For current operational instructions, use the [documentation index](../README.md).

**Decision — NO-GO for unattended operation.** The recheck reproduced premature qualification, a second admission opportunity after track loss and writes into a closed shift. Resolve the counting and persistence blockers before signing off.

**Rechecked December 22, 2026 at** `b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e`. Reviewed all 34 original entries. This edition keeps 30 findings (5 critical, 11 high, 11 medium, 3 low). Thirteen entries have isolated probes, two have direct observations and fifteen are confirmed from source. Gaps in numbering preserve the original IDs. Severity reflects potential impact under the stated conditions. It does not measure likelihood or establish a security exploit.

## Instructions for the fixing agent

1. Read [SYSTEM_MITIGATIONS.md](SYSTEM_MITIGATIONS.md) first. Check the working tree and current revision. Reproduce each issue with a failing test before changing behavior. Keep fixes small and independently reviewable.
2. Preserve role-separated NMS, exclusive closest-crate assignment, merged-crate splitting with track, divider and packet-gap evidence, edge clearance, physical span checks, entry flicker reset and the real center gate. Preserve a qualified pass through subsequent hand occlusion. Prevent duplicate manual and automatic counts without merging consecutive identical crates.
3. Preserve positive **accepted** `blue_200` / `Purple_Packet_200` resolution to **60 packets**, including strict mode. An empty crate stays empty. Retain optical evidence independently. Stray detections must not hijack another SKU. Keep the existing optional ±1 mode distinct from strict optical operation. Do not silently change the factory's selected policy.
4. Treat all five [golden fixture files](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/tree/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/fixtures) as immutable regression oracles. Keep Python and Rust aligned. Add separate edge-case tests. If a proposed threshold conflicts with an existing fixture, report the exact conflict and resolve the behavior before release. Never regenerate expectations just to turn a failed test green.
5. Use disposable data directories, private sockets and copies of footage. Run **one backend at a time per data directory**. Never inject faults, replay footage, rotate shifts, change permissions or test rollback against a live line. A source checkout may contain real data and credentials. Do not include these in reports or commits. Deployment and production data repair require separate authorization.
6. For each ID report the change, regression test, before/after result and remaining uncertainty. Preserve the numbering below. Proposed fixes are design sketches, not verified patches.

## How to read the evidence

- **Probe** means a fresh isolated exercise produced the reported result. Component tests establish behavior under the stated inputs. Synthetic observations cannot establish how often it happens on the belt.
- **Observed** means a read-only measurement of this installation. Access and deployment conditions can change.
- **Source** means the cited implementation directly establishes the behavior. No runtime incident, physical loss or exploit is claimed. Test the production impact before changing the implementation.
- Remediation and acceptance tests are proposals. No fixes have been applied. No full GPU replay, line interruption, service restart or long-duration soak was performed in this recheck. Previous benchmark and test-suite numbers are omitted because they were not rerun.

### Recheck methods and results

1. Copied Rust workspace manifests and crates to scratch. Built with `CARGO_PROFILE_DEV_DEBUG=0 cargo build --offline --locked -p aavin-track -p aavin-infer -j3`. Ran a temporary example with `CARGO_PROFILE_DEV_DEBUG=0 cargo run --locked --offline --example probe`. Both succeeded. Used the [explicit crate helper](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-track/tests/regression_fixes.rs#L9-L33), segmentation, the default regulator and exit collection with minimum six and direction auto. Dashboard probes used the repository virtual environment with bytecode disabled, a temporary data directory, capture startup disabled, source sim and an empty environment file. Probe inputs and results appear below. Temporary harnesses are not part of the checkout.
2. Checked service properties with `systemctl show aavin-vision.service -p UMask -p PrivateTmp -p ProtectSystem -p NoNewPrivileges -p RestrictSUIDSGID -p ProtectControlGroups -p ProtectKernelTunables` and directory/file modes using stat. Queried historical duplicate groups through SQLite mode=ro.
3. Ran the shadow launcher in a scratch tree with fake curl and a sleeping child. The production service was never the target of this test.

## Critical — counting and historical integrity

### C1 — File replay shares the production logging path · Source

[pipeline.rs:301–320](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L301-L320) open_source, [pipeline.rs:563–571](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L563-L571) run_pipeline_loop, [pipeline.rs:988–1012](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L988-L1012) automatic logging, [routes.rs:839–852](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/routes.rs#L839-L852) upload_video, [state.rs:203–207](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L203-L207) AppState::init.

The file reader has no loop limit and reports LIVE. Upload requests a switch to that file. The same enabled-by-default automatic exit path runs for file and camera input. A loop reset starts a fresh session at [pipeline.rs:658–672](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L658-L672). A qualifying replay exit therefore reaches the configured production outbox. No duplicate count rate was measured in this recheck.

**Fix and verify.** Gate manual and automatic persistence on explicit production-source eligibility in both backends. Show REPLAY/SIM distinctly. Only allow replay writes in explicit isolated test mode. Ten completed loops must write zero production records and ten expected isolated events. Verify switching back restores normal logging.

### C2 — Pass lock invents physical gate entry · Probe

[regulator.rs:1138–1163](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-track/src/regulator.rs#L1138-L1163) update_and_regulate, [regulator.rs:557–561](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-track/src/regulator.rs#L557-L561) is_track_qualified_for_exit, [regulator.rs:1242–1255](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-track/src/regulator.rs#L1242-L1255) geometric gate, [app.py:2362–2387](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L2362-L2387) Python pass lock.

Use 1280×720, horizontal axis, ROI margin 0.20, 320×360 box at y=150, 12 red_1000 packets per observation. Five frames at x1=120 put the center at 280, outside the gate beginning at 332.8. Both regulators set entered_center_gate and is_passed_locked to true after five frames. In Rust continue with x1 values 80, 40, 10, 0 then three missing frames. An exit with 12 packets was produced without crossing the center.

**Fix and verify.** Only geometry may set entered_center_gate. Require actual gate entry before first pass qualification and preserve the existing clean-frame requirements for exit. Preserve the existing qualified pass lock on later occlusion. Check both directions, withdrawal, flicker, full passes and hand occlusion. No reverse-entry exit is allowed.

### C3 — Lost track can count again · Probe

[regulator.rs:1264–1290](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-track/src/regulator.rs#L1264-L1290) pruning, [regulator.rs:206–216](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-track/src/regulator.rs#L206-L216) reset, [pipeline.rs:658–672](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L658-L672) stall/reconnect, [state.rs:398–405](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L398-L405) trigger_manual_inspection.

Use the C2 geometry and regulator parameters (12, 0.25, 3). Observe x1=490 for eight frames, mark track 1 logged as a manual inspection, omit detections for 13 frames, restore the same box for eight frames, then advance x1 by 40 pixels for 15 frames and omit four frames. The regulator emitted automatic track 2 with 12 packets. Thirteen processed frames at 25 FPS represent about 520 ms. This probe simulated the manual mark, not a hardware trigger.

**Fix and verify.** Retain bounded logged occupancy through short losses. Reassociate only with compatible location, motion, elapsed time and appearance. Require clearance or fresh entry evidence where identity is ambiguous. Never deduplicate on SKU or a fixed cooldown alone. Test losses of 3, 12, 13 and 30 frames, stationary reconnect, moving reconnect and two touching identical crates. Require one count per physical crate.

### C4 — Failed Python hydration writes into closed shift 1 · Probe

[app.py:640–664](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L640-L664) ProductionState.__init__, [db.py:214–237](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/db.py#L214-L237) _update_shift_totals, [db.py:393–403](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/db.py#L393-L403) persist_inspection, [db.rs:310–333](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-store/src/db.rs#L310-L333) Rust update_shift_totals_tx.

In a disposable Python DB start shift 2. Patch db.get_setting to raise a test exception during ProductionState construction. Restore the method and record a 12-packet inspection. The fallback selected shift 1. The shift rows (id, crates, packets) became (1,1,12) and (2,0,0). Snapshot saving was stubbed. The closed shift accepted the inspection.

**Fix and verify.** Fail startup or prohibit writes until complete hydration succeeds. Remove the invented shift ID. Match Rust with `WHERE id = ? AND is_active = 1` and require one changed row in the transaction. Inject failures in settings, shift, history, alerts and booth loading. Assert no writes to closed shifts and no partial in-memory state.

### C5 — Strict mode and restart configuration diverge · Probe

[state.rs:175–178](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L175-L178) saved correction, [state.rs:203–207](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L203-L207) defaults, [pipeline.rs:872–884](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L872-L884) live policy, [app.py:632–638](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L632-L638) Python configuration, [app.py:2096–2106](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L2096-L2106) update_and_regulate, [app.py:2324–2330](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L2324-L2330) consensus call, [lib.rs:194–239](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-core/src/lib.rs#L194-L239) resolve_crate_capacity.

Rust initializes strict mode to false and correction from the saved setting, defaulting to true. Python reads both environment flags and lets a saved correction setting override the environment. In seven centered observations of 11 red_1000 packets, the Rust regulator with effective correction disabled returned 11. Python with strict and correction both enabled returned 12 and locked a pass. Python forwards the unmasked correction flag into consensus.

**Fix and verify.** Use `effective_correction = error_correction_enabled && !strict_counting` consistently for consensus and locking. Define identical environment, saved setting and operator override precedence. Report the effective policy. Also check Python-only ROI, axis and direction overrides before rollback. Test the four mode combinations across 11/12/13, 23/24/25, empty and blue_200 cases, including restart and mid-track transitions.

## High — reliability and rollback

### H1 — Live tick omits persistence health and reuses cached frame age · Source

[state.rs:801–843](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L801-L843) build_stats_payload, [state.rs:845–875](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L845-L875) build_health_payload, [main.rs:58–73](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/main.rs#L58-L73) telemetry publisher, [useSSE.ts:124–132](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/frontend/src/hooks/useSSE.ts#L124-L132) tick handler, [useSSE.ts:164–165](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/frontend/src/hooks/useSSE.ts#L164-L165) live flag, [KioskApp.tsx:42–56](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/frontend/src/kiosk/KioskApp.tsx#L42-L56) and [LiveOperations.tsx:38–46](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/frontend/src/views/LiveOperations.tsx#L38-L46) verdict selection.

The Rust tick publisher sends stats independently every 250 ms. Stats clone the last frame without recomputing age or carrying the health endpoint’s persistence status. The UI derives its live flag from tick delivery. A current tick therefore establishes connectivity only. No database lock was applied to the running service.

**Fix and verify.** Compute monotonic age at publication. Share readiness, source generation, frame ID, pending depth, journal blocked and persistence status with both frontends. Distinguish connection from counting readiness. Handle ERROR and stale frames explicitly, suppress stale verdicts and manual actions, and show a persistent counting-paused warning. Hold and release a write lock on a scratch journal and verify degradation and automatic recovery without reload.

### H2 — Journal rejects item 129 and shutdown breaks the Rust retry loop · Probe

[outbox.rs:47–69](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-store/src/outbox.rs#L47-L69) InspectionOutbox::push, [pipeline.rs:988–1005](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L988-L1005) retry loop, [app.py:4857–4862](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L4857-L4862) pending_retry, [README.md:388–401](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/README.md#L388-L401) recovery contract.

[The Python outbox](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/db.py#L500-L515) accepted 128 tiny records and rejected the 129th with “inspection journal full”. Reopening showed depth 128. Rust has the same limit. On staging error the Rust loop retries, then breaks if shutdown is set without journaling the failed item. The capacity result was measured. The shutdown branch was inspected.

**Fix and verify.** Freeze identity, observation time, shift and evidence once per qualified exit. Alarm before capacity, expose paused status, establish a conveyor stop procedure and bound shutdown admission retries. Report unresolved exits explicitly. A completely unavailable disk cannot guarantee durability. Test a full FIFO, retry across a shift-time boundary, disk reserve failure and SIGTERM. Reconcile every staged, committed and unresolved event.

### H3 — Stale-epoch rejection is marked logged · Source

[state.rs:305–343](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L305-L343) reset_shift, [state.rs:543–558](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L543-L558) stage_exit, [state.rs:582–590](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L582-L590) persist_crate_locked, [pipeline.rs:178–191](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L178-L191) flush_auto_log_exits, [app.py:5583–5599](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L5583-L5599) Python reset_shift.

A frame can qualify before rotation but reach admission after the epoch changes. The guard correctly rejects old-epoch writes into the new shift. Its Ok(None) result is discarded and the track marked logged. The empty-journal check alone cannot see work still being computed. The frame epoch is sampled before processing at [pipeline.rs:504–515](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L504-L515). No concurrent reset was triggered.

**Fix and verify.** Coordinate rotation at a frame boundary. Pause new observations, stage qualified old-shift exits, drain, rotate, clear tracker and frame state, then acknowledge. Represent stale, duplicate and admitted outcomes separately. Keep the epoch guard. Force a barrier before stage_exit and verify exactly one record across both shifts, including reset failure and a full command queue.

### H4 — Command submission can block async workers · Source

[main.rs:16](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/main.rs#L16) bounded channel, [routes.rs:870–883](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/routes.rs#L870-L883) send_switch_source, [pipeline.rs:436–497](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L436-L497) run_pipeline_loop.

Blocking send happens before the five-second reply deadline. The channel holds 32 commands. When full, submission waits for space on the calling thread. A reply timeout does not remove the queued command.

**Fix and verify.** Use try_send with an explicit busy response, expiry or cancellation IDs and a source-generation acknowledgement. Report opening separately from ready. Saturate a test channel during a storage stall. Health and SSE must remain responsive and expired requests must not change the camera.

### H5 — Persistent inference failure has no automatic recovery · Source

[pipeline.rs:363–392](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L363-L392) initialization error, [pipeline.rs:647–665](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L647-L665) last_ok_frame and was_stalled, [pipeline.rs:859–868](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L859-L868) invalid observations, [routes.rs:439–453](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/routes.rs#L439-L453) livez, [aavin-vision.service:13–16](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/aavin-vision.service#L13-L16) restart policy.

Initialization failure leaves the process alive in a control loop. Repeated invalid frames can keep the capture clock fresh without successful inference. A single failure correctly skips tracking. The invalid-frame branch increments capture_errors and continues without rebuilding the engine. Restart=always requires a process exit to act.

**Fix and verify.** Track last valid inference and consecutive failures separately. On prolonged loss invalidate stale frames and tracker evidence with the C3 occupancy safeguards. Use bounded backoff and reinitialization or a supervised nonzero exit after protecting journal state. Test one dropped inference, continuous errors, missing ORT and successful recovery. Do not restart-loop on a storage outage.

### H6 — Cutover backup can miss a record across two databases · Probe

[backup_and_cutover.sh:58–86](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/scripts/backup_and_cutover.sh#L58-L86) do_backup, [backup_and_cutover.sh:105–141](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/scripts/backup_and_cutover.sh#L105-L141) verify_backend_health, [backup_and_cutover.sh:177–193](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/scripts/backup_and_cutover.sh#L177-L193) apply and rollback, [README.md:388–392](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/README.md#L388-L392) backup contract, [launch_dashboard.sh:25–45](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/launch_dashboard.sh#L25-L45) backend selection, [aavin-vision.service:26–34](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/aavin-vision.service#L26-L34) environment.

A scratch SQLite model reproduced the script’s copy order. Back up an empty crates table, commit CR-0 to the original, acknowledge it in the real scratch InspectionOutbox, then back up the journal. Both copies returned quick_check=ok and neither contained CR-0. The script relies on the documented idle-line prerequisite without enforcing it. This tested copy ordering only. No cutover was run.

**Fix and verify.** Resolve the effective data directory and backend, require idle line and drained journal, quiesce writers, then snapshot and verify the pair. Save the previous unit, overrides, release identity, frontend manifest and evidence retention plan. Restore the previous service selection on failed verification. Never automatically replace databases containing newer accepted production rows. Rehearse in isolation with a commit between copies, a conflicting environment and forced startup failure. Confirm source progress and backend identity.

### H7 — Portable segmentation assigns one packet twice · Probe

[app.py:1245–1268](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/Aavin_Vision_Portable/web_dashboard/app.py#L1245-L1268) _segment_crates_and_packets, portable segmentation.

The portable method extracted via Python AST using the dashboard variant map received crate boxes [200,150,500,500] and [500,150,800,500] and one packet [490,180,510,240], scores 1 and classes 0,1,2. Packet counts were [1,1]. The loop records assigned indices but does not exclude them from later explicit boxes.

**Fix and verify.** Reuse the production exclusive closest-crate assignment in the portable path. Assert exactly one owner for the border packet. Retest touching crates, merged splits and 200ml stacks.

### H8 — Effective host hardening differs from the repository · Observed

[aavin-vision.service:7–32](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/aavin-vision.service#L7-L32) service settings, [launch_dashboard.sh:25–36](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/launch_dashboard.sh#L25-L36) environment loading. Installed unit sampled at /etc/systemd/system/aavin-vision.service. Verify effective settings again before deployment.

| Setting | Repository | Sampled service |
|---|---|---|
| UMask | 0007 | 0022 |
| NoNewPrivileges, PrivateTmp, ProtectKernelTunables, ProtectControlGroups, RestrictSUIDSGID | yes | no |
| ProtectSystem | full | no |

The uploads and snapshots directories were mode 0777 and both databases were 0644. These are local mode bits. Effective access also depends on parent directories and account permissions. No unauthorized access was demonstrated.

**Fix and verify.** During an approved maintenance window deploy the reviewed unit, limit data directories to required owners and groups, prefer 0770 or tighter and DB files 0660 or tighter, and keep the token 0600. Avoid recursive changes across the source tree. Validate effective settings with systemctl show and stat, then check GPU, proxy socket, camera, upload, evidence and restart behavior.

### H9 — Two backend owners can silently overwrite totals · Probe

The single-owner rule in [README.md:388–392](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/README.md#L388-L392) depends on launch discipline. A listening socket in [main.rs:18–49](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/main.rs#L18-L49) cannot exclude a writer on another endpoint. The shadow launcher accepts a data directory at [shadow_run_rust.sh:35–36](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/scripts/shadow_run_rust.sh#L35-L36), [shadow_run_rust.sh:54–57](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/scripts/shadow_run_rust.sh#L54-L57) and [shadow_run_rust.sh:84–87](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/scripts/shadow_run_rust.sh#L84-L87). Both persistence paths write absolute totals derived from local state. See Python ProductionDB.get_or_create_active_shift and persist_inspection at [db.py:18–23](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/db.py#L18-L23), [db.py:214–237](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/db.py#L214-L237) and [db.py:393–403](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/db.py#L393-L403) and Rust [state.rs:710–745](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L710-L745) and [db.rs:310–333](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-store/src/db.rs#L310-L333).

**Probe.** Two Python ProductionDB connections and two ProductionState instances hydrated the same new shift before either wrote. Each logged a distinct 12-packet pass with snapshot saving stubbed. The two committed records summed to 24 packets while the shift reported one crate and 12 packets. This requires overlapping ownership, contrary to the deployment instructions. The probe used a single process to model two stale owners.

**Fix and verify.** Acquire the same exclusive OS file lock in Rust and Python on the canonical data directory before hydration. Hold it through worker shutdown. Ensure only one production worker owns state even with a prefork launcher. Reject a production path in shadow mode. In scratch directories try different ports and a path alias. Require the second owner to fail clearly before writes, independent directories to work and ownership to transfer cleanly after termination.

### H10 — Empty-crate warnings disappear from CSV defect totals · Probe

The live verdict is a warning and the live counters treat non-passes as defects. See [lib.rs:450–462](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-core/src/lib.rs#L450-L462), [state.rs:694–702](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L694-L702), [state.rs:730–734](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L730-L734), [app.py:4414–4428](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L4414-L4428), [app.py:4905–4909](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L4905-L4909) and [app.py:4926–4932](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L4926-L4932). The CSV readers reconstruct severity from text and miss the empty-crate wording. See verdict_level_from_text and summarize_csv at [shift_logs.rs:160–173](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-store/src/shift_logs.rs#L160-L173) and [shift_logs.rs:253–260](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-store/src/shift_logs.rs#L253-L260) and Python equivalents at [shift_logs.py:206–214](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/shift_logs.py#L206-L214) and [shift_logs.py:257–274](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/shift_logs.py#L257-L274).

**Probe.** In a temporary log directory call append_crate_to_shift_log with `EMPTY CRATE DETECTED (0 Packets)` and level `warn`. Python _summarize_csv returned crate_count 1, passed_count 0, defect_count 0. Rust evidence is from inspection. Historical quality reports can understate defects even when the row exists.

**Fix and verify.** Map the existing EMPTY CRATE prefix to warn in both legacy readers. Prefer the saved level when available. Round-trip empty, mixed, pass, under and over cases across both readers and compare against live counters. Flag unrecognized text separately. Preserve zero packets for an empty crate.

### H11 — Malformed JSON blocks the outbox drain · Probe

InspectionOutbox.front selects the oldest entry. A decode error precedes acknowledgement, so the next attempt sees the same entry. See [outbox.rs:72–111](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-store/src/outbox.rs#L72-L111), drain_one at [state.rs:655–687](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L655-L687), [db.py:516–526](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/db.py#L516-L526) and [app.py:365–394](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L365-L394). This can persist after storage availability recovers and eventually trigger H2.

**Probe.** Insert two rows into a scratch Python outbox with malformed JSON in the first payload, then reopen. Three calls to InspectionWriter.drain_one raised JSONDecodeError. Each time depth remained two and CR-1 remained first. The second row was never attempted.

**Fix and verify.** Separate transient busy errors from invalid records. Fail readiness and expose the offending ID, age and reason. Require operator reconciliation with preserved original bytes before releasing or replacing a damaged entry. Never silently delete or skip it. Test malformed head plus valid tail across restart, repair, replay and interrupted acknowledgement. Verify exactly one committed inspection per recoverable event and an explicit audit trail for any unresolved event.

## Medium — edge cases and hardening

### M1 — Missing observations count as consecutive · Probe

[regulator.rs:1264–1275](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-track/src/regulator.rs#L1264-L1275) and [app.py:2477–2485](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L2477-L2485) unmatched-track aging in update_and_regulate.

Seen, missing, seen, missing, seen at the center gave consecutive_roi_frames=3 and entered_center_gate=true. **Fix and verify.** Interrupt prequalification streaks on misses and reset unqualified entry evidence consistently. Preserve qualified locks through short occlusion. Alternating frames must not qualify. Check clean re-entry.

### M3 — Non-finite detections survive filtering · Probe

[engine.rs:94–120](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-infer/src/engine.rs#L94-L120) decode_raw_slice, [detection.rs:208–224](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-track/src/detection.rs#L208-L224) postprocess_detections.

Use 300×8 logits initialized to −30, first logit NaN, 300 normalized boxes centered at 0.5 and first width 0.25. With query threshold 0.4 and crate threshold 0.25 the output retained score NaN, class 0. **Fix and verify.** Check shapes and finite logits, coordinates and scores before NMS. Surface invalid model output as a failed observation. Test NaN, infinity, malformed dimensions and unchanged valid fixtures.

### M5 — An unreadable cached PTX file stops kernel initialization · Source

[CudaKernels::load_or_compile, kernels.rs:552–572](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-infer/src/kernels.rs#L552-L572) reads an existing cache entry or compiles a missing one. A failed read or module load returns an error with no rebuild attempt. [engine.rs:318](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-infer/src/engine.rs#L318) propagates it. This establishes the error path only.

**Fix and verify.** Publish compiled PTX through an atomic rename. Retry compilation once for an invalid cache entry and surface any remaining failure. Test with a truncated cache in a disposable directory and verify a valid cache is reused.

### M7 — CSV history can diverge from SQLite · Source

[state.rs:783–787](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L783-L787) commit_record, [shift_logs.rs:498–523](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-store/src/shift_logs.rs#L498-L523) read_shift_folder_records, [app.py:4955–4975](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L4955-L4975) _commit_crate, [shift_logs.py:217–225](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/shift_logs.py#L217-L225) sync_db_crates_to_folders, [app.py:5675–5709](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L5675-L5709) export_csv, [routes.rs:1168–1182](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/routes.rs#L1168-L1182) export_csv.

After the DB commit a CSV append error increments audit_errors but still returns success. [drain_one, state.rs:655–667](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L655-L667) acknowledges the record. A retry with an already committed ID skips the commit path entirely. There is no CSV repair in this flow.

**Fix and verify.** Make DB rows authoritative and reconcile missing CSV records idempotently by row identity and observation time. Force an append failure in staging, restart and verify one CSV entry per row.

### M8 — Portable writes lack an application auth check and legacy readers expose URL arguments · Source

The portable [trigger, reset and settings routes](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/Aavin_Vision_Portable/web_dashboard/app.py#L1943-L1967) have no operator guard and the [development server](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/Aavin_Vision_Portable/web_dashboard/app.py#L2036) binds all interfaces. Network reachability was not tested. The legacy GstRTSPReader workers in [scripts](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/scripts/cctv_stream.py#L205-L218) and [portable scripts](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/Aavin_Vision_Portable/scripts/cctv_stream.py#L128-L139) pass the RTSP URL in child arguments. This includes credentials when present. The production Python [CCTV reader](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/cctv_stream.py#L348-L361) uses a control pipe.

**Fix and verify.** Default portable deployment to loopback, require operator authorization for writes and reuse the control pipe in legacy readers. Test local authorization with disposable data and confirm dummy credentials stay out of child arguments. No production authorization bypass was established.

### M9 — Settings success can mask a failed save · Source

[routes.rs:984–1031](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/routes.rs#L984-L1031) update_settings, [app.py:5606–5634](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L5606-L5634) update_settings, [regulator.rs:282–292](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-track/src/regulator.rs#L282-L292) unlock_tolerance_tracks.

Runtime changes precede persistence and source switching. DB failures may only be logged. Rust ignores the result of try_send for tolerance unlock and only requests it on a correction toggle. A strict-only change does not request it. **Fix and verify.** Validate typed finite values, commit durable changes before reporting success, publish effective settings by revision and reliably invalidate unlogged tolerance locks when effective correction turns off. Separate source changes or report partial success explicitly. Test blocked DB, invalid types, rapid concurrent updates, full queue, restart and mid-track changes.

### M10 — Shadow soak exits successfully despite degraded samples · Probe

In [shadow_run_rust.sh:90–103](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/scripts/shadow_run_rust.sh#L90-L103), [shadow_run_rust.sh:105–116](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/scripts/shadow_run_rust.sh#L105-L116), sample_once at [shadow_run_rust.sh:123–150](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/scripts/shadow_run_rust.sh#L123-L150) and [shadow_run_rust.sh:153–172](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/scripts/shadow_run_rust.sh#L153-L172), startup curl calls lack a total deadline. Sampling uses a five-second timeout. The final success criterion checks child survival. Default cleanup can erase metrics. A green exit alone cannot qualify the service.

**Probe.** Run an isolated script copy with a sleeping child and stub curl using `--seconds 3 --sample-interval 1 --source sim --data-dir <scratch>`. Stub curl to exit successfully with status degraded, persistence_ok=false and source_frame_id frozen at 4. Two degraded CSV samples were recorded and the script exited 0. This tested the harness only.

**Fix and verify.** Bound connect and total request time. Check the responding instance, readiness, persistence, parse errors and progress against explicit limits for the selected source after warmup. Preserve failure metrics. Require nonzero exit for the probe, timeouts and malformed responses, and zero for a healthy advancing stream.

### M11 — Optional test-time augmentation uses different frame parity · Source

Rust starts at processed index zero and selects even indices at [pipeline.rs:427–428](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L427-L428), [pipeline.rs:736](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L736), [pipeline.rs:835](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L835) and [pipeline.rs:1172](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L1172). Compare benchmark [main.rs:353–368](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-bench/src/main.rs#L353-L368) and [main.rs:487–504](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-bench/src/main.rs#L487-L504) and exporter [export_golden_fixtures.py:542–543](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/tests/export_golden_fixtures.py#L542-L543). Python publishes from one at [performance.py:39–52](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/performance.py#L39-L52) and gates allow_tta on capture sequence at [app.py:3412–3416](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L3412-L3416) and [app.py:3536–3550](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L3536-L3550). With IDs 1–4 Python schedules off/on/off/on versus on/off/on/off. Consuming only odd IDs could suppress every optional augmentation attempt in [_refine_small_crates:3872–3883](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L3872-L3883). Ordinary crop inference can still run. Verdict impact remains unmeasured.

**Fix and verify.** Use the same zero-based processed-frame counter for allow_tta in both live paths. Specify when it advances after errors and resets on source changes. Compare decisions on sequential IDs, odd-only IDs, failed frames and loops. Replay unchanged golden fixtures and compare optical results.

### M13 — Failed webcam reads and truncated buffers bypass recovery checks · Source

Python CameraThreadReader._worker retries a failed handle at [app.py:2574–2595](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L2574-L2595). Staleness at [app.py:3383–3396](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L3383-L3396) does not by itself put an already opened camera into standby probing at [app.py:3420–3447](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/app.py#L3420-L3447). In Rust webcam start at [webcam.rs:91–123](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-video/src/webcam.rs#L91-L123), repeated short buffers can continue past the watchdog check without publishing a valid frame. Physical disconnect behavior depends on the device.

**Fix and verify.** Check elapsed time since the last valid frame on every failure path. Close and reopen with capped interruptible backoff and advance the capture epoch on recovery. Mock a disconnect after successful reads and an endless sequence of truncated buffers. Require stale indication, bounded retries, clean stop, fresh frames and no duplicate passage after recovery.

### M14 — Missing preferred RTSP decoder bypasses codec fallback · Source

RtspConfig defaults to H.265 at [rtsp.rs:35–41](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-video/src/rtsp.rs#L35-L41). In start, a missing selected plugin takes an early continue at [rtsp.rs:89–102](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-video/src/rtsp.rs#L89-L102) before fallback at [rtsp.rs:135–140](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-video/src/rtsp.rs#L135-L140). See cached capabilities at [diagnostics.rs:40–52](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-video/src/diagnostics.rs#L40-L52). An H.264-only installation may never try its compatible stream.

**Fix and verify.** Select an installed alternate when the preferred decoder is absent. Surface a clear unsupported state when neither exists. Test both, either and neither plugin with each stream codec. Require successful compatible startup and bounded retry with actionable diagnostics for incompatible streams.

### M15 — Source rate and rolling performance statistics can mislead operators · Source

The pipeline samples loop timing around dequeue at [pipeline.rs:646–656](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L646-L656) and tracks skipped IDs at [pipeline.rs:1118–1127](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L1118-L1127). State copies capture_fps to source_fps at [state.rs:887–891](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L887-L891). The displayed source rate therefore uses consumer timing even when IDs are skipped. See [pipeline.rs:1162](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/pipeline.rs#L1162). Rust telemetry at [telemetry.rs:125–128](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/telemetry.rs#L125-L128) and [telemetry.rs:143–176](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/telemetry.rs#L143-L176) accumulates until reset at [state.rs:339](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L339) despite rolling terminology. Python uses a bounded window at [performance.py:75–92](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/performance.py#L75-L92). Long healthy periods can obscure recent degradation.

**Fix and verify.** Measure source publication rate from capture timestamps and sequence deltas within one epoch, and processed rate from monotonic completion times. Label the window and distinguish queue wait from decode time. Feed a known cadence with skips, a latency step and a reconnect. Verify distinct rates, bounded response time and no cross-epoch spike.

## Low — maintainability and historical evidence

### L1 — Historical ID collisions make evidence ambiguous · Observed

[db.rs:134–141](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-store/src/db.rs#L134-L141) uniqueness trigger, [db.rs:464–475](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-store/src/db.rs#L464-L475) get_crates_by_ids, [state.rs:46–53](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-server/src/state.rs#L46-L53) generate_unique_crate_id.

533 repeated-ID groups contained 1,074 rows. Each group shared one nonempty snapshot URL. The read-only query grouped crates by crate_id with COUNT(*) > 1 and counted distinct snapshot URLs per group. This does not prove duplicate physical counts. **Fix and verify.** Preserve historical records, use DB row identity to disambiguate and flag ambiguous evidence. Verify legacy lookups and rejection of new duplicate IDs. Never delete historical rows based on crate ID alone.

### L2 — Standalone history and Rust CSV reads lack size bounds · Source

The standalone [CrateTrack packet observations](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/scripts/conveyor_crate_tracker.py#L44) and [logged event list](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/scripts/conveyor_crate_tracker.py#L188) accumulate observations per track and [events per run](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/scripts/conveyor_crate_tracker.py#L352). Rust [read_shift_folder_records](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/rust_backend/crates/aavin-store/src/shift_logs.rs#L510-L514) collects the whole CSV before applying the requested limit. No out-of-memory event was measured.

**Fix and verify.** Stream completed events to a durable sink. Preserve consensus semantics when compacting observation history. Use a bounded tail for positive CSV limits. Compare counts and peak memory on long tracks and large test logs.

### L3 — Frontend reports successful logout after request failure · Source

[handleLogout, App.tsx:77–81](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/frontend/src/App.tsx#L77-L81) catches and ignores a rejected [logoutOperator request](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/b96aaf48a4ab081f9b6114d9d0273ad1d2df7d4e/web_dashboard/frontend/src/lib/api.ts#L46-L49), clears local authentication state and unconditionally shows a success toast. The browser has no confirmation that the server cleared the session.

**Fix and verify.** Keep the UI locally locked on error, report that server logout is unconfirmed and allow retry. Simulate a network rejection and verify no success message appears. Confirm successful logout invalidates the session.

## Prioritized implementation and release checklist

### Before unattended sign-off

- [ ] C1 isolate replay and simulation writes immediately.
- [ ] C2, M1 restore physical gate and uninterrupted entry qualification in both regulators.
- [ ] C3 verify physical continuity without suppressing adjacent legitimate crates.
- [ ] C4 fail closed on hydration and protect inactive shifts.
- [ ] C5, M9 unify strict mode, correction policy, persistence and lock invalidation.
- [ ] H1, H2 surface stalled counting and establish a storage outage response.
- [ ] H3 serialize frame-boundary shift rotation.
- [ ] H6 rehearse paired backup, restore and failed cutover in staging.
- [ ] H9, H11 enforce one writer and rehearse outbox repair before backend handoff.
- [ ] H10 reconcile CSV quality reports with committed inspection verdicts.
- [ ] M10, M15 validate the soak harness and metrics before accepting soak results.
- [ ] M11, M13, M14 compare refinement schedules and test camera recovery on each deployed source.
- [ ] H8 review effective deployment permissions and validate the proxy, GPU and service under the intended account.

### Before sustained operation and follow-up

- [ ] H4, H5, M5 bound command submission and recover from inference and cache errors.
- [ ] H7, M8 complete evidence, fallback, portable and access-control checks before enabling those modes.
- [ ] M3, M7, L1–L3 cover malformed output, reconciliation, legacy evidence, retention and session handling.
- [ ] In an isolated checkout run cargo clippy --workspace --all-targets --locked --offline, cargo test --workspace --locked --offline and aavin-bench all --strict from rust_backend, pytest from the root, npm run build in web_dashboard/frontend, bash -n per shell script and systemd-analyze verify ./aavin-vision.service. Require unchanged existing fixtures and passing new cases. Review warnings individually.
- [ ] Test both backend handoff directions with pending rows and missing acknowledgements. Require zero unexplained losses, duplicate admissions or historical shift changes.
- [ ] Run a 24-hour isolated soak followed by a 72-hour staging soak across shift changes, slow SSE/MJPEG clients, reconnects and restart. Sample CPU, RSS, VRAM, open descriptors, threads, frame progress, inference percentiles, skipped frames, queue depth, storage and audit errors. Investigate unbounded growth and unexplained count differences.
- [ ] Reconcile against independent physical ground truth for touching, empty, partial, mixed and stacked crates, reversal, stops and hand occlusion. Record expected and observed events by passage. Validate operator warnings and recovery procedures before release.
