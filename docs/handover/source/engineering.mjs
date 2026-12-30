import {
  part as text,
  steps,
  table,
  pic,
  note,
  flow,
  lines,
  checks,
  stack,
  pair,
  see,
  terminal as shell,
  code as c,
} from './book.mjs'
import { architecture } from './diagram.mjs'
export const pages = []
let group
const add = (num, short, title, lead, ref, ...items) =>
  pages.push({ num, short, title, lead, group, ref, body: items.join('') })
const grid = (data, first = 32, head = ['Location', 'Responsibility']) =>
  table(head, data, [first, 100 - first])
const config = (rows) =>
  grid(
    rows.map(([k, v]) => [c(k), v]),
    37,
    ['AAVIN_ prefix omitted', 'Behaviour in this revision'],
  )

group = 'Take ownership'
add(
  3,
  'First week checklist',
  'Take over the installation',
  'This guide covers the Madurai conveyor project at revision 3eb9dca, application 2.1.0-rs. The handover spans October 2026 to January 2027.',
  'RELEASE.md · SECURITY.md · CONTRIBUTING.md · rust_backend/crates/aavin-core/src/lib.rs',
  steps(
    [
      'Observe a shift with an operator',
      'Identify the line, actual camera, counting policy and hold procedure. Watch an automatic inspection and locate the same ID in Audit Log. Compare the active counters with the calendar folder.',
    ],
    [
      'Inventory the live system without changing it',
      'Record the deployed revision, binary, both web entry pages, model hashes, driver versions, clock, data path and service overrides. Confirm that your copy matches before relying on a default here.',
    ],
    [
      'Transfer access to named people',
      'Confirm repository and release permissions, the GPU runner, model and dataset storage, host access, camera administration, certificate renewal, backups and incident contacts. Use the company’s approved secret store.',
    ],
    [
      'Prove you can run and recover it',
      'Build in a separate checkout. Complete the simulation on page 8. Back up and restore its disposable database pair. Repeat with a controlled copy containing known records and compare IDs and totals.',
    ],
  ),
  note(
    'Before the outgoing maintainer leaves',
    'Have a second engineer demonstrate a rollback drill and trace one crate from the camera to a report. Record owners and unresolved dependencies on ' +
      see(44, 'the transfer sheet') +
      '.',
  ),
  text(
    'Installation records',
    'Compare Aavin_Aalumai_CCTV_Network_Spec.pdf with the installed camera, stream profile and cabling. Read SYSTEM_MITIGATIONS.md and the production remediation report under docs/ for past issues. Verify current behaviour in code and tests.',
  ),
  text(
    'Where to start during an incident',
    'Use ' +
      see(31, 'incident triage') +
      ' for lost counts and ' +
      see(33, 'camera and GPU faults') +
      ' for a frozen view. Preserve the time range and the last reliable crate ID before restarting.',
  ),
)

add(
  4,
  'Repository map',
  'Find the code that owns a change',
  'The Linux production server is Rust. The React dashboard and kiosk share it. Python supplies training, inspection utilities and data maintenance.',
  'rust_backend/Cargo.toml · launch_dashboard.sh · docs/REPO_HYGIENE_AND_LEGACY_RETIREMENT.md',
  grid(
    [
      [
        c('aavin-server'),
        'Axum routes, operator sessions, runtime state, inspection writer, telemetry and coordinated shutdown. Start at ' +
          c('src/main.rs') +
          '.',
      ],
      [
        c('aavin-video'),
        'RTSP, webcam, file and simulation readers, frame ownership, overlay and preview JPEG delivery.',
      ],
      [c('aavin-infer'), 'ONNX Runtime sessions, CUDA kernels, decoding and second-pass refinement.'],
      [c('aavin-track'), 'Segmentation, optical flow, matching, movement, consensus, gate entry and exit.'],
      [c('aavin-core'), 'SKU identifiers, capacity, verdicts, image type and serialised data contracts.'],
      [c('aavin-store'), 'SQLite, journal, snapshot publishing and pruning, calendar folders and CSV repair.'],
      [
        c('aavin-bench') + ' / ' + c('phase0-spikes'),
        'Parity and performance harness / early experiments. Neither launches the dashboard.',
      ],
    ],
    32,
    ['rust_backend/crates/', 'Start here for'],
  ),
  grid(
    [
      [
        c('web_dashboard/'),
        'Frontend in ' +
          c('frontend/') +
          '. Python ' +
          c('db.py') +
          ' and ' +
          c('shift_logs.py') +
          ' support storage tooling and tests. The directory also holds live data by default.',
      ],
      [
        c('scripts/') + ' and ' + c('tests/'),
        'ML, camera, backup, cutover, shadow and release utilities plus Python regression tests.',
      ],
      [
        c('deploy/') + ' and root',
        'Reverse proxies, service template, launchers, doctor, policy documents and installer.',
      ],
      [
        c('aavin_launch_video/'),
        'Separate Remotion project. Install with npm ci in this folder. The root render_launch_video.sh writes to out/ here.',
      ],
    ],
    32,
    ['Project root', 'Other working areas'],
  ),
  note(
    'Reading paths in this guide',
    'A crate name followed by a filename refers to its src directory. Frontend paths start at web_dashboard/frontend/src unless shown in full. Run shell examples from the repository root in Bash.',
  ),
)

add(
  5,
  'Runtime architecture',
  'Follow the two data paths',
  'One process owns the camera session and data directory. Display updates can continue while storage is behind.',
  'aavin-server/main.rs · pipeline.rs · state.rs · aavin-video/source.rs · aavin-store/outbox.rs',
  architecture(),
  pair(
    text(
      'What the operator sees',
      'The vision loop updates the current frame. MJPEG carries pictures. Server-sent events (SSE) carry status and results. A moving preview alone tells you little about persistence.',
    ),
    text(
      'What survives a restart',
      'The writer moves automatic exits from memory to disk. A journal row can be replayed. A completed production transaction owns the count. The CSV follows the commit.',
    ),
  ),
  note(
    'Diagnostic shortcut',
    'If the frame ID advances but the saved count does not, check the source, logging eligibility, Auto-log and the inspection gate. Then inspect staging depth and the journal. ' +
      see(32, 'Follow a blocked inspection'),
  ),
)

add(
  6,
  'Trace a crate',
  'Trace one crate end to end',
  'Use an observed ID, time and product. The track number can repeat when the camera session changes. The full crate ID follows the saved record.',
  'aavin-server/pipeline.rs · state.rs · aavin-core/dto.rs · aavin-store/db.rs',
  text(
    'Worked example from the operator manual',
    'The saved example on page 13 shows Delite 500 ml, 24 verified pouches, 12.0 L and ₹528. The direct optical note distinguishes it from a 23-to-24 adjustment. Both can produce the same totals.',
  ),
  flow(
    ['Frame', 'Source ID'],
    ['Track', 'Session + track'],
    ['Exit', 'Crate ID'],
    ['Record', 'Shift + row ID'],
  ),
  steps(
    [
      'Capture and detect',
      'In ' +
        c('run_pipeline_loop') +
        ', follow the newest frame to pass one and the selected crop. Compare the packet boxes to the visible crate. Keep the frame dimensions and source generation.',
    ],
    [
      'Group and stabilise',
      'Follow ' +
        c('segment_crates_and_packets_with_workspace') +
        ' into ' +
        c('update_and_regulate') +
        '. Compare raw, stabilised and verified counts, product and the entry gate. Check whether the track locked or was already logged.',
    ],
    [
      'Save once',
      'Trace ' +
        c('freeze_exit') +
        ', ' +
        c('stage_frozen_exit') +
        ' and the writer to ' +
        c('commit_record') +
        '. Confirm one production row and one change to totals. Inspect the evidence pair by ID and time.',
    ],
    [
      'Reconcile the displayed result',
      'Compare the server’s crate event, the Audit Log row, the correct time folder and the active shift export. If totals differ, establish the reset time before suspecting data loss.',
    ],
  ),
  note(
    'Keep the complete key',
    'IDs start CR- and embed local time, a process tag and sequence, with an optional track suffix. For ambiguous historical IDs retain the production row ID and creation time too.',
  ),
)

group = 'Set up a workstation'
add(
  7,
  'Build from a clean checkout',
  'Build the server and both screens',
  'Use a separate Linux checkout. The reference machine had Rust 1.100.1, Node 22.23.4, GStreamer 1.28.7 and libjpeg-turbo 3.1.3.',
  '.github/workflows/ci.yml · rust_backend/.cargo/config.toml · web_dashboard/frontend/package.json',
  text(
    'Build environment',
    'Use stable Rust with edition 2024 support, Node 22 with npm, Python 3.11, uv, a C toolchain and pkg-config. Follow the Rust job in CI for the Ubuntu package list and the verified libjpeg-turbo 3.x fallback.',
  ),
  shell(`git rev-parse HEAD
git status --short
node --version
cargo --version
pkg-config --modversion gstreamer-1.0 gstreamer-app-1.0
pkg-config --atleast-version=3.0 libturbojpeg`),
  text(
    'Native dependencies',
    'Install GStreamer development and base headers, base/good/bad plugins, libav, FFmpeg with ffprobe, curl and DejaVu fonts. Resolve a failing pkg-config check before Cargo. The Rust SQLite dependency is bundled.',
  ),
  shell(`npm --prefix web_dashboard/frontend ci
npm --prefix web_dashboard/frontend run build
cargo build --manifest-path rust_backend/Cargo.toml --locked \\
  --release --bin aavin-server
test -x rust_backend/target/release/aavin-server
for f in index monitor; do
  test -s "web_dashboard/frontend/dist/$f.html" || exit 1
done`),
  note(
    'Build the matching pair',
    'The launcher may rebuild stale web files. It never compiles the server. Prebuild both on a controlled machine. A build run inside rust_backend can pick up target-cpu=native from its local Cargo config. Match the deployment CPU or specify and test a portable build.',
    'warn',
  ),
)

add(
  8,
  'Isolated simulation',
  'Run a disposable simulation',
  'Exercise the real server, session, browser and SQLite files without connecting a camera or loading GPU inference.',
  'launch_dashboard.sh · aavin-server/config.rs · pipeline.rs · state.rs',
  text(
    'Use a clean development shell',
    'Start in the repository root with no inherited plant credentials or service overrides. Choose an unused loopback port. Save the printed temporary path for the backup exercise on page 34.',
  ),
  shell(`LAB=$(mktemp -d)
printf 'Lab directory %s\\n' "$LAB"
env -i PATH="$PATH" HOME="$HOME" AAVIN_ENV_FILE=/dev/null \\
  AAVIN_DATA_DIR="$LAB" AAVIN_NO_BROWSER=1 AAVIN_USE_SOCKET=0 \\
  AAVIN_KIOSK_PUBLIC_READS=0 AAVIN_PORT=58146 \\
  ./launch_dashboard.sh --source -1 --no-infer --max-fps 6`),
  text('Check from a second terminal'),
  shell(`curl -sS http://127.0.0.1:58146/livez
curl -sS http://127.0.0.1:58146/healthz | python3 -m json.tool`),
  pic('simulation', [279, 526, 669, 61], 'The simulated camera displays a read-only label.'),
  text(
    'Expected result',
    'After startup, expect ' +
      c('source_kind=sim') +
      ', ' +
      c('pipeline_status=SIM') +
      ', advancing frames, ' +
      c('inference_ready=false') +
      ' and ' +
      c('logging_eligible=false') +
      '. Open the loopback address. Use the token in the lab’s .aavin_api_token file to unlock. Check Audit Log, /monitor and Lock. Stop with Ctrl+C and wait for exit.',
  ),
  note(
    'What this proves',
    'This checks the server, browser and data paths. It cannot validate detection, real camera recovery or production counting. A test run should never share a live data directory.',
    'warn',
  ),
)

add(
  9,
  'Models, clips and datasets',
  'Reassemble the missing assets',
  'A Git clone omits model weights, datasets, recordings, engine caches and runtime state. Establish custody and checksums before a workstation is retired.',
  '.gitignore · README.md · aavin-infer/engine.rs · rust_backend/fixtures/video_replay_oracle.json',
  grid(
    [
      [
        'Primary model',
        'Default ' +
          c('model/rfdetr-nano-544.onnx') +
          '. The packaged model under ' +
          c('AAVIN_TRAINED_MODEL_CORE/model/') +
          ' is a different path. Point the server to the verified file.',
      ],
      [
        'Dynamic model',
        'For batch-two refinement use ' +
          c('model/dyn_test/rfdetr-nano-544-dyn.onnx') +
          ' or an explicit override. Archive its provenance separately.',
      ],
      [
        'Training inputs',
        'Keep the YOLO dataset, labels, split manifest, checkpoints, training log and export environment. Record a revision for every external asset.',
      ],
      [
        'Reference media',
        'Keep both original clips in controlled storage. The oracle JSON stores detections and expectations. It cannot replace the video frames.',
      ],
    ],
    28,
    ['Asset', 'What to retain'],
  ),
  text(
    'Retrieve approved revisions into a staging area',
    'The following repository identifiers come from this checkout. Set the revision variables to the approved immutable revisions and install the HF CLI in your tools environment first.',
  ),
  shell(`hf download sanjithkarthik/aavin-detr-nano-544 \\
  --revision "\${MODEL_REV:?set MODEL_REV}" --local-dir ./incoming/model
hf download sanjithkarthik/aavin-detr-nano-544-dataset \\
  --repo-type dataset --revision "\${DATA_REV:?set DATA_REV}" \\
  --local-dir ./incoming/data
sha256sum incoming/model/model/rfdetr-nano-544.onnx`),
  note(
    'Before using a download',
    'Compare the hash and class order with the release record. Inspect the folder layout before promoting files. Confirm that a company-controlled account can retrieve every dependency independently of the departing maintainer.',
  ),
)

add(
  10,
  'GPU runtime',
  'Bring up the inference runtime',
  'Production inference needs a supported NVIDIA driver, CUDA libraries and a compatible ONNX Runtime GPU build. The CPU utilities serve a separate purpose.',
  'install_dependencies.sh · launch_dashboard.sh · rust_backend/Cargo.toml · aavin-infer/engine.rs',
  steps(
    [
      'Prepare the host',
      'Inspect ' +
        c('install_dependencies.sh') +
        ' before running it on a new workstation. It prepares ' +
        c('.venv_linux') +
        ' and selects CUDA PyTorch and onnxruntime-gpu when GPU support is detected. The script can change system packages. Build Rust and the UI separately.',
    ],
    [
      'Check the native stack',
      'This workspace uses cudarc with CUDA 13 bindings and dynamically loaded ORT. Check the NVIDIA driver, NVRTC, cuDNN, TensorRT, GStreamer NVDEC and the ORT provider libraries under the service account. Preserve the known-good version list.',
    ],
  ),
  shell(`nvidia-smi
gst-inspect-1.0 rtspsrc >/dev/null
gst-inspect-1.0 nvh265dec >/dev/null
find .venv_linux -name 'libonnxruntime.so*'
.venv_linux/bin/python -c \\
 'import onnxruntime as o; print(o.__version__,o.get_available_providers())'`),
  text(
    'Resolve the loaded library',
    'The launcher adds Python 3.11 site-package library directories to ' +
      c('LD_LIBRARY_PATH') +
      '. Set ' +
      c('AAVIN_ORT_LIB') +
      ' to the verified shared object when discovery differs. Check dependencies on that library and its providers. Python’s provider list alone cannot prove the Rust session opened.',
  ),
  text(
    'Versions found in the handover environment',
    'Python 3.11, ONNX Runtime GPU 1.31.0, TensorRT 10.16.1.11, CUDA runtime 13.0.96, cuDNN 9.24.0.43, PyTorch 2.14.1+cu130 and RF-DETR 1.11.2. Verify the target independently.',
  ),
  note(
    'Acceptance on the target GPU',
    'Run both GPU checks on page 29 and the shadow test on page 30. Confirm TensorRtFp16 or Cuda and inference_ready in the running server. Record which provider actually ran and compare warm latency to the previous release.',
  ),
)

add(
  11,
  'Configuration precedence',
  'Resolve the active configuration',
  'The launcher, the server and the database each supply values. Capture the effective settings after startup and after a source change.',
  'launch_dashboard.sh · .env.example · aavin-server/config.rs · state.rs · routes.rs',
  text(
    'Which value wins',
    'systemd supplies its unit and environment file. The launcher then sources a readable ' +
      c('AAVIN_ENV_FILE') +
      ' or the default ' +
      c('/etc/aavin-vision/aavin-vision.env') +
      ', falling back to the project .env. A value of /dev/null skips both. CLI arguments override corresponding server options. Use trusted, shell-compatible files.',
  ),
  config([
    [
      'PROJECT_ROOT / DATA_DIR',
      'The launcher sets the root to its directory. Data defaults to web_dashboard. Use an absolute, private, writable data path.',
    ],
    [
      'RUST_BIN / FRONTEND_DIST',
      'Launcher executable override / server bundle override. The launcher checks the normal frontend dist even when serving a custom bundle.',
    ],
    ['HOST / PORT', 'Loopback 127.0.0.1 and 5000. The service template uses the Unix socket.'],
    [
      'CAMERA_SOURCE',
      'Launcher defaults to cctv. The binary alone defaults to -1. A runtime switch does not rewrite the startup source.',
    ],
    [
      'STRICT_COUNTING / ERROR_CORRECTION',
      'Defaults off / on. Persisted settings win. Effective correction requires correction on and strict mode off.',
    ],
    [
      'ROI_MARGIN',
      'Default 0.20, clamped to 0.08–0.35. The saved area-of-interest margin overrides the environment.',
    ],
    [
      'MAX_FPS / JPEG_QUALITY',
      'Optional frame cap / preview quality 82. Snapshot encoding has separate settings.',
    ],
  ]),
  note(
    'Restart behaviour',
    'Confidence starts at 0.40 and automatic logging at true. The three durable settings are strict counting, error correction and ROI margin. Compare effective_error_correction to the requested value.',
  ),
)

group = 'Vision and counting'
add(
  12,
  'Capture and reconnect',
  'Follow a frame into the server',
  'Each source supplies a frame, a monotonic capture time and a frame ID. A reconnect or replay loop also changes its epoch.',
  'aavin-video/source.rs · rtsp.rs · diagnostics.rs · file.rs · webcam.rs · aavin-server/pipeline.rs',
  grid(
    [
      [
        c('cctv'),
        'The RTSP aliases also include rtsp, network and hipc. Use AAVIN_CCTV_RTSP or the USER, PASS, HOST, PORT and PATH components with the AAVIN_CCTV_ prefix. Keep credentials out of CLI arguments.',
      ],
      [
        c('0, 1, …'),
        'Hardware camera index maps to /dev/videoN. Check service-account device permissions. USB and RTSP can both write production records.',
      ],
      [
        c('file:clip.mkv'),
        'A validated filename inside uploads. Paced playback prefers NVDEC. A positive AAVIN_VIDEO_MAX_LOOPS limits repeat playback. Observe REPLAY.',
      ],
      [
        c('-1') + ' or ' + c('sim'),
        'Synthetic conveyor at 1280 × 720. Used for API and display checks. Observe SIM.',
      ],
    ],
    25,
    ['Source ID', 'How open_source handles it'],
  ),
  text(
    'Why the source can skip frames',
    'The reader publishes into ' +
      c('LatestFrameSlot') +
      '. A new frame replaces an unread one. The consumer takes a newer frame or times out. This bounds live latency. Compare capture and processed rates with skipped_live_frames before calling a gap a camera fault.',
  ),
  text(
    'Reconnect path',
    'The RTSP reader uses GStreamer over TCP. H.265 is preferred, with H.264 support when appropriate. The default watchdog is 4 s and reconnect delay is 1.5 s. A reconnect clears the slot and advances its generation. Inspect the bounded 100-line diagnostic ring promptly.',
  ),
  note(
    'Keep test sources isolated',
    'Replay and simulation default to read-only. AAVIN_ALLOW_REPLAY_PERSISTENCE can allow writes outside the default web_dashboard tree. A custom production data path can also meet that test. Leave this flag off on every live installation.',
    'warn',
  ),
)

add(
  13,
  'Two-pass inference',
  'Understand the detector',
  'RF-DETR Nano finds crate and pouch boxes. The service then re-examines a selected crate crop to recover detail lost when resizing a large frame.',
  'aavin-infer/engine.rs · kernels.rs · refine.rs · aavin-server/pipeline.rs',
  flow(
    ['Input', 'NV12 or BGR'],
    ['Pass 1', 'Full scene'],
    ['Pass 2', 'Selected crop'],
    ['Output', 'Frame boxes'],
  ),
  text(
    'Memory ownership',
    'For NVDEC, mapped CUDA NV12 data must remain valid until work on the CUDA stream finishes. The CPU image path can upload BGR once and reuse a scoped handle for crops. Preserve the completion fence when changing dimensions, returning buffers or handling failure.',
  ),
  grid(
    [
      [
        'Input and decode',
        'The model input is 544 × 544. ' +
          c('try_decode_raw_slice') +
          ' checks 300 × 4 box values and 300 × 8 logits, finite numbers and valid frame dimensions. Seven classes are foreground.',
      ],
      [
        'First pass',
        'Map predictions back to working-frame coordinates. Compare pre-filter queries to postprocessed detections before changing a confidence threshold.',
      ],
      [
        'Second pass',
        'The server selects at most one crop, avoids locked crates and gates candidates by motion axis and margin. It allows test-time augmentation (TTA) on even processed frame indices.',
      ],
      [
        'TTA merge',
        'A normal and flipped crop can be evaluated sequentially or as a batch. Map both into the original frame before combining results. A failed refinement must not turn into a valid empty observation.',
      ],
    ],
    26,
    ['Stage', 'Contract to preserve'],
  ),
  note(
    'Debug from the first mismatch',
    'If pass one agrees with the reference, compare crop choice, axis, flip coordinates and merged boxes next. If those agree and the saved count still differs, move to tracking. ' +
      see(14, 'Track identity'),
  ),
)

add(
  14,
  'Track identity',
  'Keep one identity per crate',
  'A single physical crate may appear in hundreds of frames. The tracker must keep its identity through occlusion, a stationary belt and a camera reconnect.',
  'aavin-track/segment.rs · cv.rs · kalman.rs · hungarian.rs · regulator.rs · aavin-server/pipeline.rs',
  steps(
    [
      'Associate pouches with containers',
      'Start at ' +
        c('segment_crates_and_packets_with_workspace') +
        '. Inspect the crate boxes, packet centres and retained classes. Look for merged neighbours. The segmenter can split oversized boxes and cluster loose packets.',
    ],
    [
      'Check geometry and movement',
      'Use the true work dimensions. ' +
        c('compute_gate_coords') +
        ' puts the reference at 50% of width and 52% of height. Compare optical flow in cv.rs with the observed direction. The low-resolution motion image is 160 × 120.',
    ],
    [
      'Match observations',
      'Inspect predicted centres, overlap scores, Kalman state and Hungarian assignment in ' +
        c('CrateAccuracyRegulator') +
        '. Check whether a disappearance creates a new track or matches a previously logged position.',
    ],
    [
      'Check the area of interest',
      'The ROI is the usable inspection area. The centre gate is the region a track must reach for normal qualification. Confirm consecutive observations and the active track before investigating the writer.',
    ],
  ),
  config([
    [
      'CONVEYOR_AXIS',
      'auto, horizontal or vertical. Explicit values win. For second-pass gating, auto treats live CCTV as horizontal and otherwise uses the tracker axis.',
    ],
    [
      'BELT_DIRECTION',
      'auto, ltr, rtl, ttb or btt. The last four mean left to right, right to left, top to bottom or bottom to top. Match actual travel.',
    ],
  ]),
  note(
    'Required regression cases',
    'Replay adjacent crates, a stop and restart in the gate, a partial entry, reversing movement, camera reconnection and a crop near each edge. Check identities and saved rows as well as bounding boxes.',
  ),
)

add(
  15,
  'Consensus and exit',
  'Decide when a count is final',
  'The regulator keeps a bounded history of observations. A single strong frame does not determine the entire inspection.',
  'aavin-track/regulator.rs · aavin-track/tests/consensus_accumulator_tests.rs · p1_tracking_safety_tests.rs',
  flow(['Entry', 'Scanning'], ['Inside ROI', 'Consensus'], ['Centre', 'Lock result'], ['Exit', 'Admit once']),
  text(
    'How the vote works',
    'The ROI ring holds up to 300 observations. The accumulator groups counts and variant weights. It prefers centre evidence when available and filters weak low counts. The highest sufficiently sustained count wins initially. If none qualifies, frequency, summed confidence and count break ties.',
  ),
  text(
    'Why the maximum can lose',
    'For at least five clean observations the support threshold is the larger of 3 and rounded 12% of the clean set. With two to four observations it is 2. The regulator rechecks an over-target peak against other support and weighs the dominant variant before applying capacity rules.',
  ),
  grid(
    [
      [
        'Stable result',
        'Centre entry and six consecutive ROI frames can establish a stable lock. A non-passing track can still improve.',
      ],
      [
        'Early passing result',
        'Requires centre entry, a pure nonempty target result, at least five ROI frames and a pass-confirmation score of five or more. Disagreement can reduce the score.',
      ],
      [
        'Qualified exit',
        'Skip logged tracks. Require a locked result and a qualified gate history. The normal exit path accepts a pass lock or a stable lock with at least six consecutive frames at its best.',
      ],
    ],
    28,
    ['Transition', 'Evidence to inspect'],
  ),
  note(
    'After changing correction policy',
    'Turning effective correction off advances the unlock epoch and requests a tolerance unlock. Test a crate already inside the gate, then verify the next exit and its adjustment note.',
  ),
)

add(
  16,
  'Class and verdict rules',
  'Preserve the packing rules',
  'Class order connects training labels, model output, tracking, pricing and reports. The five pouch targets each represent 12 litres.',
  'aavin-core/lib.rs · aavin-track/regulator.rs · frontend/src/lib/variants.ts · scripts/train_rfdetr_nano_v2.py',
  table(
    ['ID', 'Training label', 'Runtime ID', 'Product', 'Count', '₹ each'],
    [
      ['0', 'Blue_Crater', 'blue_crater', 'Outer crate', '—', '—'],
      ['1', 'Orange_Crater', 'orange_crater', 'Outer crate', '—', '—'],
      ['2', 'Purple_Packet', 'blue_500', 'Delite 500 ml', '24', '22'],
      ['3', 'Purple_Packet_200', 'blue_200', 'Delite 200 ml', '60', '10'],
      ['4', 'Red_Packet', 'red_1000', 'TeaMate 1 L', '12', '68'],
      ['5', 'Red_Packet_500', 'red_500', 'TeaMate 500 ml', '24', '34'],
      ['6', 'Yellow_Packet', 'gold_500', 'Gold 500 ml', '24', '28'],
    ],
    [7, 27, 19, 23, 12, 12],
  ),
  text(
    'Count before verdict',
    'For a pure observation with effective correction, a positive count one either side of target can resolve to target. Strict counting disables this. For normal purity checks, the dominant variety and other varieties with at least two pouches are significant. A stray detection may be ignored.',
  ),
  text(
    '200 ml is a special case',
    'After the regulator selects blue_200, a positive count resolves to 60 even in strict mode. The regulator removes blue_500 and weak secondary evidence in this case. A pass cannot prove the physical lower layers are present.',
  ),
  text(
    'How the result reaches the totals',
    'At target, pure passes and mixed warns. Below target is a defect. Above target and empty are warnings. Every non-pass increases defect_crates. The dominant product drives volume, value and normal inventory attribution. Preserve the breakdown for investigation.',
  ),
  note(
    'A change to pricing affects future records',
    'The values above are code constants. Agree the effective date with the business owner. Keep historical saved values intact unless a separate, reviewed migration is required.',
  ),
)

group = 'Storage and recovery design'
add(
  17,
  'SQLite schema',
  'Understand the two databases',
  'The two databases use SQLite write-ahead logging (WAL) with synchronous FULL. The production database owns saved results. The journal owns work waiting for completion.',
  'aavin-store/db.rs · outbox.rs · web_dashboard/db.py · scripts/db_backup_tool.py',
  grid(
    [
      [
        c('shifts'),
        'One active row supplies started_at, total_crates, passes, defects, pouches, litres, rupees and two per-variant maps. A reset creates a new row.',
      ],
      [
        c('crates'),
        'shift_id links to shifts.id. Store created_at, crate_id, dominant SKU, raw, verified and expected counts, compensation, breakdown JSON, verdict and photo URLs.',
      ],
      [
        c('alerts'),
        'Time, shift, message, level and optional crate reference. A failed inspection can generate its alert in the inspection transaction.',
      ],
      [
        c('booth_state'),
        'Dispatch state and loaded inventory. The current dashboard has no separate vehicle assignment view.',
      ],
      [
        c('app_settings'),
        'Saved values for strict counting, error correction and ROI margin. Read on startup.',
      ],
    ],
    31,
    ['aavin_production.db', 'Purpose'],
  ),
  grid(
    [
      [
        c('pending'),
        'Unique crate_id, shift_id, observed time, serialised record, dimensions and optional raw BGR or JPEG pair.',
      ],
      [
        c('quarantined_pending'),
        'Unusable records retained with original payload, evidence, reason and resolution fields.',
      ],
      [
        c('unresolved_exits'),
        'Shutdown or recovery cases awaiting review. Check resolved_at and the reason. The emergency fallback file is unresolved_exits.jsonl.',
      ],
    ],
    37,
    ['pending_inspections.db', 'Purpose'],
  ),
  note(
    'Schema changes cross three implementations',
    'Check Rust schema creation and compatibility reads, Python utilities and the backup tool’s schema checks and digests. Test an upgrade and rollback on a restored copy with legacy data. Never split the pair.',
    'warn',
  ),
)

add(
  18,
  'Writer and crash windows',
  'Know when an exit is durable',
  'The live loop gives automatic exits to a worker. A track marked logged can still be waiting for durable storage.',
  'aavin-server/state.rs · pipeline.rs · aavin-store/outbox.rs · snapshots.rs · db.rs',
  flow(
    ['RAM', 'Frozen exit'],
    ['Journal', 'Durable row'],
    ['Evidence', 'JPEG pair'],
    ['Commit', 'Totals + ID'],
  ),
  steps(
    [
      'Freeze and reserve',
      'Preserve the original observation time, shift, source session, ID, evaluation and available frame. Admission can mark a track logged after staging. Up to 32 items can be in memory. Abrupt power loss can lose work here.',
    ],
    [
      'Write the outbox',
      'InspectionWriter compresses available frames away from the vision loop and flushes staged work to pending_inspections.db. The drain batch size is 16. Once journalled, the original record can be retried.',
    ],
    [
      'Publish the evidence',
      'Look up existing crate IDs in one batch. For new rows, publish snapshot and thumbnail before production commit. Stop on an unexpected shift or promised evidence that cannot be supplied.',
    ],
    [
      'Commit and acknowledge',
      'For each new ID, persist the crate, totals, booth and any inspection alert together. Refresh memory after commit, attempt CSV append, then acknowledge committed journal IDs. A failed CSV append schedules repair.',
    ],
  ),
  note(
    'Crash after commit, before acknowledgement',
    'On the next drain, the writer finds the existing ID and can acknowledge it without incrementing totals again. The database trigger also blocks new duplicate crate IDs. A duplicate physical crate under a new ID requires human reconciliation.',
  ),
  text(
    'Capacity',
    'Health reports staged plus pending work. The warning starts at 96. Capacity is 128 including admission reservations. Watch staging pressure separately. ' +
      see(32, 'Journal diagnosis'),
  ),
)

add(
  19,
  'Manual, reset and shutdown',
  'Coordinate competing writes',
  'A manual inspection, an automatic exit, a source switch and a shift reset can race. Preserve their ownership checks when changing concurrency.',
  'aavin-server/state.rs · shutdown.rs · pipeline.rs · tests/staging_and_lock_tests.rs',
  text(
    'Manual admission',
    'The server checks source eligibility, active track, current evidence, inspection_ready, logged and in-flight state, stall flags and frame age. A frame older than 2.5 s is rejected. The manual path reserves the track and calls ' +
      c('persist_direct_reserved') +
      ' to write evidence and commit directly.',
  ),
  text(
    'Collision with an automatic exit',
    'The reservation uses shift epoch, source session and track ID. A competing exit waits or retries. A committed manual result suppresses the duplicate. Failed or stale reservations allow re-evaluation. Mark reconciliation covers a dropped pipeline command.',
  ),
  grid(
    [
      [
        'Pause',
        'reset_shift serialises callers and asks a running vision loop to pause. A two-second timeout returns a deferred reset.',
      ],
      [
        'Drain',
        'Close admission for the transition. Drain staging and outbox outside the admission lock. Reject unresolved, quarantined, blocked or failed writer state.',
      ],
      [
        'Rotate',
        'Under the persistence lock start the new shift. Advance the epoch, invalidate old reservations and clear the runtime counters and frame. Rehydrate clients on the reset event.',
      ],
    ],
    22,
    ['Reset step', 'Invariant'],
  ),
  note(
    'Graceful shutdown',
    'The template sends SIGTERM with a 10 s service timeout. The server budgets 8 s, with at most 2 s for HTTP drain. Finish outstanding writes and review any unresolved exits on restart. Forced termination can skip the flush.',
    'warn',
  ),
  text(
    'Review rule',
    'Keep the admission critical section short. Avoid holding it across SQLite, snapshot I/O or an alert write. Exercise concurrent manual and auto logging plus a reset on a slow disk.',
  ),
)

add(
  20,
  'Audit and CSV semantics',
  'Reconcile two kinds of shift',
  'A shift ID starts when counters are created or reset. A calendar folder is chosen from the observed local time. Neither boundary implies the other.',
  'aavin-store/shift_logs.rs · aavin-server/routes.rs · frontend/src/views/AuditLog.tsx',
  table(
    ['Calendar window', 'Folder', 'Date rule'],
    [
      ['09:00 – 14:00', 'Morning_Shift', 'Same date'],
      ['14:00 – 21:00', 'Evening_Shift', 'Same date'],
      ['21:00 – 06:00', 'Night_Shift', 'Previous date before 06:00'],
      ['06:00 – 09:00', 'Off_Shift', 'Same date'],
    ],
    [28, 30, 42],
  ),
  text(
    'A record at 02:15 on 30 December 2026',
    'Use the night of 29 December, including that date’s month and ISO week. The date changes the same way across month and year boundaries. Confirm the host clock. The analytics screen parses plant timestamps with a +05:30 offset.',
  ),
  shell('logs/2026-12/Week-53/2026-12-29/Night_Shift/audit_log.csv'),
  pair(
    text(
      'Named folder',
      'GET ' +
        c('/api/logs/export') +
        ' streams the selected file. It includes Shift. Folder records can draw on database matches for photos. The screen requests 500 rows.',
    ),
    text(
      'Current counters',
      'GET ' +
        c('/api/export_csv') +
        ' captures the active shift and maximum row ID. Pages of 256 rows stream from SQLite without a Shift column. Screen filters do not limit this export.',
    ),
  ),
  note(
    'Investigate a discrepancy',
    'Match the period and time zone first. Compare distinct IDs and counts. Open the hierarchy to trigger needed repair, inspect partial-folder warnings and audit_errors, then compare again. Preserve the original files before intervention.',
  ),
  text(
    'Example',
    'A 10:00 reset splits a Morning folder between two counter periods. Exporting only the current counters omits the 09:00–10:00 records.',
  ),
)

add(
  21,
  'Photos, uploads and disk',
  'Plan for storage pressure',
  'Evidence, uploads, backups and raw recordings have different lifetimes. Estimate daily growth from this line and reserve space for a restore as well as normal operation.',
  'aavin-store/snapshots.rs · aavin-server/state.rs · routes.rs · scripts/record_cctv.sh',
  grid(
    [
      [
        'Snapshots',
        'snapshots/crate_{id}.jpg and thumb_{id}.jpg. Full quality 92, thumbnail quality 80 at 160 px width. The writer stages partial files before renaming and syncing.',
      ],
      [
        'Pruning',
        'The server starts the snapshot writer with seven days and 5 GiB. Size pressure can remove younger photos. The pruner targets 85% of the budget and periodically reconciles disk state.',
      ],
      [
        'Space check',
        'The snapshot worker checks for 500 MiB free when it can measure space. Uploads default to a 2 GiB reserve and a 4 GiB aggregate cap. A healthy upload check does not measure pending database growth.',
      ],
      [
        'Raw camera video',
        'scripts/record_cctv.sh runs an independent segmented recording with a recorder lock. Defaults are 300 s segments, 50 GiB cap and a 5 GiB free reserve unless overridden. Obtain site approval and verify the storage path first.',
      ],
    ],
    26,
    ['Data', 'Lifecycle'],
  ),
  shell(`df -h "$AAVIN_DATA_DIR"
df -i "$AAVIN_DATA_DIR"
du -sh "$AAVIN_DATA_DIR"/{snapshots,uploads,logs}`),
  text(
    'Sizing example',
    'At 1,000 crates per hour and an observed mean of 200 KiB per pair, 5 GiB holds roughly 26 hours before pruning overhead. Replace both numbers with measured values. A missing old picture need not mean its crate row was lost.',
  ),
  note(
    'Preserve evidence separately',
    'The database backup helper does not archive snapshots, shift CSVs, uploaded clips or recordings. Agree retention and access with the site owner. Copy relevant evidence before pruning or a rollback.',
    'warn',
  ),
)

group = 'Application contracts'
add(
  22,
  'Reads and exports',
  'Read the HTTP interface',
  'All routes here use GET. The server serves the web application at the root. Keep path prefixes intact through the proxy.',
  'aavin-server/routes.rs · aavin-core/dto.rs · frontend/src/types/index.ts',
  table(
    ['Route', 'Access', 'Response or purpose'],
    [
      [
        c('/') + ' · ' + c('/monitor') + ' · ' + c('/assets/…'),
        'Open',
        'Dashboard HTML, kiosk HTML and compiled web assets.',
      ],
      [
        c('/livez') + ' · ' + c('/readyz') + ' · ' + c('/healthz'),
        'Open',
        'Process liveness and operational readiness. See page 26.',
      ],
      [c('/api/auth/status'), 'Open', 'authenticated, auth_required and kiosk_public_reads.'],
      [
        c('/api/stats') + ' · ' + c('/api/crates') + ' · ' + c('/api/alerts'),
        'Kiosk',
        'ProductionStats, most recent crate records and alerts. Server caches up to 50 crates and 40 alerts.',
      ],
      [
        c('/api/v1/stream') + ' · ' + c('/video_feed'),
        'Kiosk',
        'Named server-sent events and a multipart JPEG stream.',
      ],
      [
        c('/api/cameras') + ' · ' + c('/api/v1/diagnostics'),
        'Operator',
        'Source choices and active state / pipeline diagnostics and GStreamer log ring.',
      ],
      [c('/api/logs/hierarchy'), 'Operator', 'Folder tree, current shift, totals and partial-read warnings.'],
      [
        c('/api/logs/records') + ' · ' + c('/api/logs/export'),
        'Operator',
        'Folder rows or a CSV file. Supply month, week, day and shift from the hierarchy. Records limit defaults to 500, clamped to 1–2,000.',
      ],
      [
        c('/api/export_csv'),
        'Operator',
        'Current counter period, streamed CSV. Four concurrent export permits are shared across both export paths.',
      ],
      [
        c('/metrics') + ' · ' + c('/api/outbox/quarantine'),
        'Operator',
        'Prometheus text / lists of quarantined and unresolved records.',
      ],
    ],
    [35, 16, 49],
  ),
  note(
    'Protect the network boundary',
    'Kiosk access depends on the listener policy. This revision serves snapshot files directly under /snapshots/ with public caching for a day. Restrict the site and its image paths to authorised networks and review cache policy before wider deployment.',
    'warn',
  ),
)

add(
  23,
  'Settings and writes',
  'Handle control requests safely',
  'These routes use POST. Authenticate each operation and read the response before retrying. Camera switches and logging can outlive a browser timeout.',
  'aavin-server/routes.rs · state.rs · frontend/src/lib/api.ts · views/SettingsView.tsx',
  grid(
    [
      [
        c('/api/auth/login') + ' and ' + c('/api/auth/logout'),
        'Login accepts JSON with a token field. Logout expires the browser session cookie. Confirm the returned authenticated state.',
      ],
      [
        c('/api/trigger_crate'),
        'No body required. Success includes crate. Expect 400 for no crate, 409 for stale, ineligible or duplicate, and 503 for a write failure. Inspect recent IDs before any retry.',
      ],
      [
        c('/api/reset_shift'),
        'No body required. A busy or failed rotation can return 503. Read shift_start and outstanding work before resubmitting.',
      ],
      [
        c('/api/settings'),
        'Partial JSON patch. Supported keys are confidence_threshold, auto_log_enabled, strict_counting, error_correction_enabled, roi_margin and camera_index.',
      ],
      [
        c('/api/upload_video'),
        'Multipart field video. Accepts mp4, avi, mov, mkv, webm, ts or m4v. Request limit 512 MiB. The server probes and publishes the file, then requests activation.',
      ],
      [
        c('/api/outbox/…'),
        'Resolution of a specific quarantine or unresolved exit is a separate reviewed action. ' +
          see(32, 'Resolution procedure'),
      ],
    ],
    34,
    ['Route', 'Request and result'],
  ),
  text('Example patch for an isolated test instance'),
  shell('{"confidence_threshold":0.45,"auto_log_enabled":true}'),
  text(
    'Partial success matters',
    'The UI slider covers 0.10–0.90. The server clamps to 0.05–0.95. Durable fields are written before runtime values and a requested source switch. Inspect durable_settings_saved, source_switched, settings_revision and the returned settings even on failure. A published clip can remain after a switch error.',
  ),
)

add(
  24,
  'Browser and kiosk code',
  'Find a dashboard behaviour',
  'The two Vite entries share types and stream handling. Treat the server’s serialised fields and the TypeScript definitions as one contract.',
  'web_dashboard/frontend/vite.config.ts · src/App.tsx · src/hooks/ · src/lib/api.ts',
  grid(
    [
      [
        c('main.tsx') + ' → ' + c('App.tsx'),
        'Dashboard routing, operator state, mutations and lazy views. Navbar and dashboard-shell supply the surrounding controls.',
      ],
      [
        c('monitor.tsx') + ' → ' + c('kiosk/KioskApp.tsx'),
        'Dedicated overhead display with protected sign-in, fullscreen and reload logic. It uses the monitor option of useSSE.',
      ],
      [
        c('views/LiveOperations.tsx'),
        'Frame status, precision controls, verdict and inspection button. Visibility alone is insufficient. Check inspection_ready, active_is_logged and source and storage gates.',
      ],
      [
        c('views/QualityControl.tsx'),
        'Full shift statistics plus recent issue counts grouped by dominant variant. Check lib/variants.ts when adding a product.',
      ],
      [
        c('views/AnalyticsView.tsx'),
        'Elapsed time uses shift_start and server_time. Average rates include idle time. Pouch mix uses nonzero variant counts.',
      ],
      [
        c('views/AuditLog.tsx'),
        'Folder selection, abortable record loads, search, verdict filtering, 15 rows per page, photo modal and both CSV download paths.',
      ],
      [
        c('views/SettingsView.tsx'),
        'Separate source, settings and upload actions. Camera and diagnostic reads refresh when authentication changes.',
      ],
      [
        c('hooks/useSSE.ts') + ' and ' + c('lib/api.ts'),
        'Selector store, REST hydration and event merging. Auth generation protects newer sessions from late responses.',
      ],
    ],
    38,
    ['Under frontend/src', 'Responsibilities'],
  ),
  note(
    'A common change',
    'For a new frame field, update FrameStatus and its default, set it in the pipeline, expose the field in types/index.ts and select it in the smallest subscribing component. Add tests for missing data, reset and reconnect.',
  ),
)

add(
  25,
  'Streaming and sessions',
  'Keep the display in sync',
  'The camera and the numbers arrive over separate connections. A functioning JPEG stream can coexist with delayed statistics or an expired operator session.',
  'aavin-server/auth.rs · routes.rs · frontend/src/hooks/useSSE.ts · useCameraFeed.ts · useKioskAutoReload.ts',
  text(
    'SSE lifecycle',
    'The server emits an initial tick and then publishes at 250 ms intervals for subscribers. Events are tick, crate, alert and reset. A lagged broadcast receiver disconnects. The browser hydrates again and merges live arrivals so a late REST response does not erase a new crate.',
  ),
  grid(
    [
      [
        'Timing',
        'The UI allows 4.5 s for a silent stream and 3.5 s between live ticks. It replaces a permanently closed EventSource. Check proxy buffering if arrivals come in bursts.',
      ],
      [
        'History',
        'The browser merges up to 100 crates and 50 alerts. Initial reads can be smaller. A reset clears stale data. Source generation or shift changes trigger fresh reads.',
      ],
      [
        'Camera',
        'useCameraFeed waits 5 s for initial load, retries errors after 3 s and has a 15 s stalled retry. Check both transport and frame age.',
      ],
      [
        'Kiosk',
        'useKioskAutoReload probes /livez, compares boot IDs and checks monitor HTML and assets. Default check intervals are 3 s disconnected and 30 s connected.',
      ],
    ],
    23,
    ['Component', 'Recovery behaviour'],
  ),
  text(
    'Operator authentication',
    'The server uses AAVIN_API_TOKEN if set, else a private .aavin_api_token under the data directory, generated with mode 0600 when missing. Operator APIs accept a Bearer token, X-Aavin-Token or the aavin_session cookie. The cookie lasts 12 hours and is HttpOnly and SameSite=Strict.',
  ),
  note(
    'Shared sign-in limit',
    'Ten failed logins in 60 seconds can throttle a transport peer. Clients behind one proxy or socket may share the bucket. Honour Retry-After. Check Host forwarding and the Secure cookie flag. AAVIN_CORS_ORIGINS accepts comma-separated exact origins and ignores *.',
    'warn',
  ),
)

add(
  26,
  'Health and metrics',
  'Read the health signals together',
  'During an incident, compare at least two samples. Treat liveness, a current picture, GPU inference and successful persistence as separate checks.',
  'aavin-server/routes.rs · state.rs · telemetry.rs · tests/prometheus_metrics_tests.rs',
  grid(
    [
      [
        c('/livez'),
        '200 while the process is live, 503 when shutting down or the pipeline exited. boot_id identifies a process lifetime.',
      ],
      [
        c('/healthz') + ' and ' + c('/readyz'),
        'Same health handler. A 500 ms build timeout yields 503 and health_timed_out. Check ready, status, source_kind, source_frame_id, pipeline_status and frame_age_ms.',
      ],
      [
        'Inference',
        'Healthy simulation or --no-infer can still have inference_ready=false. For CCTV require LIVE, advancing IDs, an unstalled source, fresh frames and a qualified provider. Health allows up to 5 s frame age on a running source.',
      ],
      [
        'Persistence',
        'persistence_ok requires fewer than three consecutive DB failures, a functioning worker, no journal block and no unresolved or quarantined entries. Inspect journal_paused and depth separately.',
      ],
      [
        'Eligibility',
        'Check current_frame.logging_eligible and auto_log_enabled in stats. Confirm the source. counting_active alone is insufficient to confirm a save.',
      ],
    ],
    28,
    ['Signal', 'Interpretation'],
  ),
  text('Prometheus series worth collecting'),
  shell(`aavin_stage_latency_ms
aavin_inference_duration_seconds_bucket
aavin_pipeline_capture_fps
aavin_pipeline_dropped_frames_total
aavin_staging_pending_inspections
aavin_outbox_pending_inspections
aavin_snapshot_queue_depth`),
  text(
    'Compare like units',
    'Stage percentiles are rolling milliseconds. The inference histogram uses cumulative seconds. Look at counter changes across equal periods within the same boot ID. Stream FPS can be zero with no viewers.',
  ),
)

group = 'Deploy and qualify'
add(
  27,
  'Service and proxy',
  'Install the service and proxy',
  'Verify the host paths before installing the unit. For an existing line, follow the cutover procedure on page 36.',
  'aavin-vision.service · .env.example · deploy/nginx-aavin-vision.conf · deploy/Caddyfile',
  flow(['Browser', 'Plant HTTPS'], ['Proxy', 'Nginx or Caddy'], ['Socket', '0660'], ['Server', 'Rust / Axum']),
  steps(
    [
      'Review the service template',
      'Set User, Group, WorkingDirectory, ExecStart and AAVIN_DATA_DIR to the actual host. The account needs GPU and device access, readable model and frontend files, and writable data and cache directories. Check disk space and the plant time zone.',
    ],
    [
      'Provision the environment',
      'Use /etc/aavin-vision/aavin-vision.env with restricted ownership and 0600 permissions. Set the source, operator access and camera secret using approved channels. With AAVIN_USE_SOCKET=1, AAVIN_SOCKET_PATH defaults to /run/aavin-vision/gunicorn.sock.',
    ],
    [
      'Configure the proxy',
      'Choose one template, set the real name, trusted certificate and socket access for the worker. Preserve Host and disable buffering on SSE and MJPEG. Set AAVIN_COOKIE_SECURE=1 for HTTPS. Set AAVIN_KIOSK_PUBLIC_READS=0 for protected screens. Public reads default on for loopback TCP only.',
    ],
    [
      'Validate the installation',
      'Check the edited unit and proxy configuration. On a new, authorised installation, install the reviewed unit and enable the service. Verify from the proxy and from the operator station.',
    ],
  ),
  shell(`systemd-analyze verify ./aavin-vision.service
sudo install -m 0644 ./aavin-vision.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now aavin-vision.service`),
  note(
    'When replacing a host',
    'A fresh data directory is initialised on startup. The cutover dry run expects an existing database. When replacing a host, restore the validated data and evidence under controlled conditions before allowing production traffic.',
    'warn',
  ),
)

add(
  28,
  'Software and release checks',
  'Qualify the release revision',
  'Keep the commit, web bundle, server binary, models and evidence together. A release candidate must pass the repository gates on the same revision.',
  'RELEASE.md · .github/workflows/{ci,security,codeql,gpu-hardware-tests}.yml · scripts/verify_release_readiness.sh',
  grid(
    [
      [
        'CI Required Gate',
        'Python lint, compile and pytest. Rust Clippy and software tests. Frontend type check, production build and Vitest. Shell, service and metadata checks.',
      ],
      [
        'Security Required Gate',
        'Cargo, Python and npm audits, Bandit and secret scanning. Review the separate CodeQL results for unresolved high-severity alerts. Use the private reporting path in SECURITY.md.',
      ],
      [
        'Hardware validation',
        'The self-hosted Linux GPU job is triggered manually or by a v* tag. Keep the hardware-validation-report artifact including the commit, fixture checksums, actual step outcomes and model evidence.',
      ],
      [
        'Workstation evidence',
        'The local verifier is supplementary. Run it in a clean release checkout with its tools and fixtures provisioned. Archive the JSON outside /tmp and inspect every skipped check.',
      ],
    ],
    31,
    ['Gate', 'Evidence to retain'],
  ),
  shell(`git rev-parse HEAD
git status --porcelain
./scripts/verify_release_readiness.sh --strict-git --with-gpu`),
  text(
    'Version discipline',
    'Use an annotated vMAJOR.MINOR.PATCH-rc.N candidate. Confirm all checks, then tag the approved release revision with its final semantic version. Record the actual image and model hashes in the change record. An application version string cannot distinguish two builds of the same release.',
  ),
  note(
    'Check what the evidence describes',
    'The hardware workflow’s hash lookup can prefer the packaged model while the runtime defaults to model/. Compare the real primary and dynamic paths and hashes independently, including any overrides. Do not infer approval from the presence of an artifact.',
    'warn',
  ),
)

add(
  29,
  'Replay and GPU tests',
  'Reproduce the model checks',
  'Use the recorded-detection replay to isolate tracking logic. Use both strict GPU runs to verify inference and log parity on the target hardware.',
  'rust_backend/crates/aavin-bench/src/main.rs · rust_backend/fixtures/video_replay_oracle.json · gpu-hardware-tests.yml',
  text(
    'Stage the reference clips',
    'The demo is ' +
      c('web_dashboard/uploads/conveyor_inspection_demo.mp4') +
      '. The 5 MP clip is ' +
      c('part001_170914_00000.mkv') +
      '. The workflow defaults to recordings/session_2026-12-15_17-09-14. Set AAVIN_5MP_TEST_MKV for a different approved path. FFmpeg and ffprobe must be available.',
  ),
  shell(`bench=(cargo run --manifest-path rust_backend/Cargo.toml)
bench+=(--release --locked -p aavin-bench --)
"\${bench[@]}" replay
"\${bench[@]}" all --strict --no-batched-tta --json-report seq.json
"\${bench[@]}" all --strict --batched-tta --json-report batch.json`),
  grid(
    [
      [
        'Replay failure',
        'Confirm clip hashes, frame count, resolution and order. The replay feeds recorded pass-two detections into tracking and evaluation. Compare the first divergent frame and expected saved IDs.',
      ],
      [
        'Only strict GPU fails',
        'Check actual provider, model pair, cache and preprocessing. Compare frame outputs and logged crates independently. Batched mode must actually use the dynamic model.',
      ],
      [
        'Hardware-only tests',
        'Run kernel_parity and gpu_hardware_tests. The video suite covers diagnostics, RTSP watchdog recovery and a 5 MP multi-loop NVDEC soak with warm and cold registries.',
      ],
    ],
    29,
    ['Result', 'Next investigation'],
  ),
  note(
    'A synthetic CI clip is insufficient',
    'The software job can generate a short test pattern. Replace it with the exact approved media for reference replay and hardware qualification. Store generated reports outside the release checkout before a strict clean-tree check.',
    'warn',
  ),
)

add(
  30,
  'Shadow run and tuning',
  'Measure a candidate off the line',
  'Run the shadow harness on a separate workstation when possible. A second GPU workload can slow the live process even with separate data directories.',
  'scripts/shadow_run_rust.sh · aavin-infer/engine.rs · aavin-server/telemetry.rs',
  text(
    'Example using the approved 5 MP file',
    'Use a clean environment without a production socket, explicit data path or operator token. Place the clip under web_dashboard/uploads in the test checkout. The harness copies it into its own uploads folder.',
  ),
  shell(`AAVIN_USE_SOCKET=0 AAVIN_ALLOW_REPLAY_PERSISTENCE=0 \\
AAVIN_SHADOW_WARMUP_SECS=60 ./scripts/shadow_run_rust.sh \\
  --port 5001 --seconds 300 --sample-interval 15 --keep-data \\
  --source file:part001_170914_00000.mkv`),
  text(
    'Read the artifacts',
    'Keep shadow_metrics.csv and shadow_server.log from the printed path. Require settled healthy responses, the expected source and provider, and advancing frames. Review transport and parsing errors as well as the exit code. Allow for cold engine builds when selecting warm-up and duration.',
  ),
  config([
    [
      'MODEL_PATH / TRT_CACHE',
      'Primary weights and cache. Use distinct writable caches for comparably measured candidate runs.',
    ],
    [
      'DYN_PASS2_ONNX / DYN_PASS2_CACHE',
      'Optional dynamic model and its own cache. Defaults are under model/dyn_test.',
    ],
    [
      'BATCHED_TTA',
      'Auto if the dynamic file exists. Explicit 0 forces sequential. Confirm actual use with strict qualification.',
    ],
    ['CUDA_DEVICE_ID', 'Device index, default 0. Check which physical GPU that means on this host.'],
  ]),
  note(
    'Change one thing at a time',
    'Hold the clip, clock, device, warm-up and viewer count constant. Compare saved outcomes, capture FPS, pass-one p95, pass-two and tracking time, DB latency, resident memory and VRAM. Investigate any changed verdict first.',
  ),
)

group = 'Incidents and recovery'
add(
  31,
  'Incident triage',
  'Respond to a line incident',
  'Ask the operator for the last confirmed crate ID, time, product and screen message. Establish which line and time range may need a manual check.',
  'aavin-server/state.rs · shutdown.rs · aavin-vision.service · scripts/backup_and_cutover.sh',
  note(
    'Stop unverified production',
    'If logging has paused, have the authorised operator stop the conveyor under the plant procedure. Keep the last confirmed record and isolate the affected period. Avoid a reset or a forced restart while the writer is behind.',
    'danger',
  ),
  text(
    'Collect evidence on the service host',
    'Use the installed socket path. On a TCP development host omit --unix-socket and use the configured port. Capture the body even for HTTP 503. Keep logs inside the support team and redact sensitive values.',
  ),
  shell(`systemctl status aavin-vision.service --no-pager
journalctl -u aavin-vision.service --since '15 min ago' --no-pager
sock=/run/aavin-vision/gunicorn.sock
curl -sS --max-time 4 --unix-socket "$sock" http://localhost/livez
curl -sS --max-time 4 --unix-socket "$sock" http://localhost/healthz`),
  grid(
    [
      [
        'Unreachable',
        'Check unit status, socket ownership and template paths. If local health works, compare the proxy and certificate from the operator station.',
      ],
      [
        'Frames stop',
        'Compare source_frame_id, frame_age_ms, capture_errors and boot_id six seconds apart. ' +
          see(33, 'Camera and GPU faults'),
      ],
      [
        'Frames advance',
        'Check LIVE, provider, source, Auto-log, gate and counting mode. Rising staging or pending counts point to the writer. ' +
          see(32, 'Journal diagnosis'),
      ],
      [
        'Reports disagree',
        'Compare observed time, shift ID and calendar window. Check for partial CSVs. ' +
          see(37, 'Reconcile a shift'),
      ],
    ],
    26,
    ['Symptom', 'Next decision'],
  ),
  text(
    'Return to service',
    'Confirm fresh frames, correct camera and settings, healthy persistence, drained queues and one new record for a known crate. Obtain shift-lead clearance and assign an owner to the affected interval.',
  ),
)

add(
  32,
  'Journal and unresolved exits',
  'Recover blocked inspections',
  'Preserve both databases and all available evidence. Acknowledgement closes a case without adding a production count. Replay puts work back in the queue.',
  'aavin-server/routes.rs · state.rs · aavin-store/outbox.rs · aavin-core/dto.rs',
  steps(
    [
      'Remove the cause of the backlog',
      'With the line held, check free space, inodes, permissions, DB errors, snapshot failures and competing writers. Restore storage and watch the queue drain. Do not delete the journal, WAL files or data lock.',
    ],
    [
      'Identify records needing a decision',
      'With operator access, GET ' +
        c('/api/outbox/quarantine') +
        '. Compare quarantined and unresolved_exits with health counts. Match each ID, original shift, time, evidence and existing production row. Stop if the list and counts conflict.',
    ],
  ),
  text(
    'Choose the correct POST route',
    'Replace {id} with the exact crate ID. Use a reviewed request in the authenticated maintenance client. Record the approver and evidence before changing a case.',
  ),
  shell(`/api/outbox/quarantine/{id}/resolve
/api/outbox/unresolved/{id}/resolve`),
  grid(
    [
      [
        'Quarantined',
        'For action replay supply record_json as a JSON-encoded string containing the complete repaired CrateRecord. Preserve its ID and validated evidence URLs. Check the original media before replay.',
      ],
      [
        'Unresolved',
        'For action replay the stored record is used unless record_json is supplied. This path does not recreate missing photos. Verify the current shift and any promised files first.',
      ],
      [
        'Acknowledgement',
        'Only after an authorised disposition, send action acknowledge_unresolved and a meaningful note. Record any count adjustment through the site’s reconciliation process.',
      ],
    ],
    28,
    ['Case', 'JSON body and checks'],
  ),
  note(
    'Confirm the outcome',
    'A successful replay request means queued. Verify one committed row, the correct totals and photos, zero unresolved counts and healthy storage. If the shift differs, evidence is missing or the original count is uncertain, preserve the case for review.',
    'warn',
  ),
)

add(
  33,
  'Camera and GPU faults',
  'Separate capture from inference',
  'Start with the earliest stage that has stopped progressing. Compare the direct health response, operator diagnostics and the last working build.',
  'aavin-video/rtsp.rs · diagnostics.rs · aavin-infer/engine.rs · aavin-server/pipeline.rs',
  flow(['Source', 'Frame ID'], ['Inference', 'Provider'], ['Tracking', 'Gate'], ['Browser', 'Picture + tick']),
  grid(
    [
      [
        'No source frames',
        'Confirm the expected source_kind, camera availability with the site team, network path, configuration and the correct decoder. For USB check /dev/videoN and service permissions. Review the GStreamer ring before it rolls over.',
      ],
      [
        'RTSP reconnects',
        'Compare rtsp_reconnect_count and frame age. Confirm codec, rtspsrc and matching NVDEC element under the unit account. A working file replay narrows the problem to the camera or stream path.',
      ],
      [
        'Frames but no inference',
        'Check inference_ready, has_pipeline_error, readable model and ORT paths, GPU memory and the first loader error. Both TensorRT and the CUDA fallback need a working GPU stack. Check for a test flag left on.',
      ],
      [
        'High latency',
        'Compare capture, processed and dropped frames against a warm baseline. Check stage p95, decode mode, number of viewers and GPU contention. Reproduce on the same clip before tuning.',
      ],
      [
        'No picture in browser',
        'If source IDs advance, compare direct and proxied /video_feed, the SSE connection, status code, authentication and buffering. Verify both web entries and asset references.',
      ],
    ],
    28,
    ['First failing signal', 'Checks in order'],
  ),
  text(
    'If a model or driver changed',
    'Keep the previous release files. Test with a new writable cache path on the qualification host. Compare both strict modes. If the candidate fails, restore the known-good binary, web bundle, model and runtime as a unit.',
  ),
  note(
    'After recovery',
    'Verify that a crate stopped in the gate did not produce two rows across reconnect. Compare the last pre-fault ID, the first post-fault ID and the operator’s physical count.',
  ),
)

add(
  34,
  'Backup and verification',
  'Create a verified offline backup',
  'Practise on the stopped simulation first. A backup needs an idle journal and exclusive ownership of the directory.',
  'scripts/backup_and_cutover.sh · scripts/db_backup_tool.py · aavin-store/db.rs · outbox.rs',
  text(
    'Exercise using the shell from page 8',
    'The LAB variable must still name the private simulation directory. The helper uses the current shell environment. Set the paths explicitly.',
  ),
  shell(`export AAVIN_DATA_DIR="\${LAB:?use the stopped lab from page 8}"
export AAVIN_BACKUP_ROOT="$(mktemp -d)"
./scripts/backup_and_cutover.sh --backup`),
  text(
    'For a planned production backup',
    'Set both variables to verified absolute paths in a separate maintenance shell. Check backup space and permissions. Run as the data owner.',
  ),
  steps(
    [
      'Quiesce writes',
      'Hold the line. Verify zero pending, quarantined and unresolved counts. Record shift, totals and last ID. Stop the service gracefully and confirm inactive. Check for desktop launches as well.',
    ],
    [
      'Run --backup and record its output',
      'The helper obtains the data lock, checks the paired state and fallback file, and uses SQLite online backup on each database while offline. It compares state before and after copying and verifies the archive.',
    ],
    [
      'Check and retain the set',
      'Expect “Verified backup”, a timestamped pre_rust_cutover directory, both .db files and backup_manifest.json. Retain any included fallback JSONL. Copy to approved off-host storage and verify the transferred copy.',
    ],
  ),
  note(
    'If refused',
    'A running owner, incomplete swap, active pending work or unaccounted fallback exits require investigation. Preserve the files. Reconcile with the normal writer under a controlled stop before retrying. ' +
      see(32, 'Journal procedure'),
    'warn',
  ),
  text(
    'Preserve the rest',
    'Archive the matching snapshots, logs, configurations, models and deployment artifacts separately. If this was backup only, restart and complete the return checks on page 31.',
  ),
)

add(
  35,
  'Restore and interrupted swaps',
  'Restore the database pair',
  'Use a verified recovery point. Replacing a pair can remove newer inspections, settings and unresolved work. Keep the original files and a record of all differences.',
  'scripts/db_backup_tool.py · scripts/backup_and_cutover.sh · tests/test_p0_remediation.py',
  text(
    'First verify the selected archive',
    'Continue in the maintenance shell from page 34. Set ARCHIVE to the timestamped folder. Confirm the target path.',
  ),
  shell(`python3 scripts/db_backup_tool.py \\
  --data-dir "\${AAVIN_DATA_DIR:?choose target}" \\
  --backup-root "\${AAVIN_BACKUP_ROOT:?choose backup root}" \\
  verify-backup "\${ARCHIVE:?choose archive}" --target-backend rust`),
  text(
    'Restore only after the decision to replace data',
    'Stop all owners. Practise on a copy first. The helper expects an existing pair. On a blank host, initialise an isolated empty pair and stop the service.',
  ),
  shell(`./scripts/backup_and_cutover.sh --restore-backup "$ARCHIVE" \\
  --confirm-restore --target-backend rust`),
  note(
    'If the tool reports differences',
    'Review the affected records and time interval with the data owner. Preserve the target. Use --force only with approval for the data loss. The active-owner lock still applies.',
    'danger',
  ),
  text(
    'If the swap is interrupted',
    'The helper saves a pre_restore archive, stages both files and writes .restore_swap_plan.json. Keep the plan and staging files intact. With all owners stopped and paths unchanged, resume below. Escalate any mismatch.',
  ),
  shell('./scripts/backup_and_cutover.sh --recover-swap'),
  text(
    'Validate before restart',
    'Check file ownership, both databases, CSVs and photos against the recovery point. Reconcile totals on page 37, then verify the service on page 36.',
  ),
)

add(
  36,
  'Cutover and rollback',
  'Change the production release',
  'Use an agreed maintenance window. Record who can stop the line, approve the change and authorise rollback. Keep the old release ready to reinstall.',
  'RELEASE.md · scripts/backup_and_cutover.sh · aavin-vision.service · launch_dashboard.sh',
  steps(
    [
      'Prepare the exact artifacts',
      'Finish pages 27–30. Stage the binary, web dist, model and unit together. Preserve current unit, overrides, environment and release files. Check the new unit points to the intended server and data.',
    ],
    [
      'Run preflight with explicit site paths',
      'Check AAVIN_DATA_DIR, AAVIN_BACKUP_ROOT, AAVIN_MODEL_PATH, AAVIN_RUST_BIN and AAVIN_SOCKET_PATH. AAVIN_DIST_SRC is the helper’s validation path. Align it with the served AAVIN_FRONTEND_DIST.',
    ],
  ),
  shell('./scripts/backup_and_cutover.sh --dry-run'),
  text(
    'What apply changes',
    'Dry run checks the binary, existing DB, both entry pages and referenced assets, model and unit. With the line idle, journal drained and service stopped, apply takes a verified backup, removes rollback-python.conf, installs the repository unit, reloads systemd, restarts and checks health.',
  ),
  shell(`sudo systemctl stop aavin-vision.service
./scripts/backup_and_cutover.sh --apply`),
  text(
    'Acceptance gate',
    'Run ' +
      c('./scripts/backup_and_cutover.sh --verify rust') +
      ' to repeat verification. By default it checks two CCTV samples six seconds apart, an -rs version, LIVE, ready inference, TensorRtFp16 or Cuda and increasing source_frame_id. Check the web sessions and one known save too.',
  ),
  note(
    'A failed check does not roll back',
    'Keep the line held. Inspect the service and journal, then stop the failed candidate gracefully. Reinstall the old compatible Rust release and unit, reload systemd, start and verify. Preserve newer data. Restore the pair only for an approved data rollback. ' +
      see(35, 'Restore procedure'),
    'danger',
  ),
)

add(
  37,
  'Reconcile a shift',
  'Prove a shift balances',
  'Set ARCHIVE to the verified offline copy. This read-only Python 3 check compares active totals with the underlying rows.',
  'aavin-store/db.rs · aavin-server/state.rs · scripts/db_backup_tool.py · aavin-store/shift_logs.rs',
  shell(`python3 - "\${ARCHIVE:?choose archive}" <<'PY'
import sqlite3, sys
from pathlib import Path
def open_copy(name):
    p = (Path(sys.argv[1]) / name).resolve()
    return sqlite3.connect(p.as_uri() + "?mode=ro", uri=True)
db = open_copy("aavin_production.db")
q = open_copy("pending_inspections.db")
print("Active", db.execute("""
 SELECT s.id, s.total_crates, count(c.id), s.passed_crates,
        coalesce(sum(c.verdict_level='pass'),0), s.defect_crates,
        coalesce(sum(c.verdict_level!='pass'),0), s.total_packets,
        coalesce(sum(c.verified_packets),0)
 FROM shifts s LEFT JOIN crates c ON s.id=c.shift_id
 WHERE s.is_active=1 GROUP BY s.id""").fetchall())
print("Latest", db.execute("""
 SELECT crate_id, created_at FROM crates
 ORDER BY id DESC LIMIT 1""").fetchone())
for name in ("pending", "quarantined_pending", "unresolved_exits"):
    cond = "" if name=="pending" else " WHERE resolved_at IS NULL"
    print(name, q.execute("SELECT count(*) FROM "+name+cond).fetchone())
PY`),
  text(
    'Read the output',
    'Expect one active row. After the shift ID, each pair should agree in order — crates, passes, defects and verified pouches. The latest row is across all shifts. An empty database can show None. A clean backup should show zero for each journal count.',
  ),
  note(
    'If a total differs',
    'Keep the copy and manifest. Compare timestamps, duplicate historical IDs, reset history and the shift folder. Confirm the affected interval with the operator. Investigate the first divergent inspection before approving any data repair.',
    'warn',
  ),
)

group = 'Maintenance and transfer'
add(
  38,
  'Regression tests',
  'Choose tests for a change',
  'Start from the clean build on page 7. Work away from production. Several tests start local servers, build storage state or depend on specific media.',
  '.github/workflows/ci.yml · rust_backend/crates/*/tests · tests/ · frontend/src/__tests__/',
  text(
    'Run the software checks',
    'Follow CI to create .venv_ci with Python 3.11, CPU torch and torchvision. Install requirements-dev.txt there. Stage the demo file as described on page 29.',
  ),
  shell(`.venv_ci/bin/python -m pytest -q tests/
npm --prefix web_dashboard/frontend test
cargo clippy --manifest-path rust_backend/Cargo.toml \\
  --workspace --all-targets --locked -- -D warnings
cargo test --manifest-path rust_backend/Cargo.toml --locked \\
  -p aavin-core -p aavin-track -p aavin-store -p aavin-server \\
  --all-targets`),
  grid(
    [
      [
        'Product / verdict',
        'Run golden_capacity and Python test_c01_c02_capacity_parity. Add a case at each changed boundary. Keep both implementations in agreement.',
      ],
      [
        'Movement / count',
        'Run golden_parity, consensus_accumulator_tests and p1_tracking_safety_tests. Replay both clips and compare the first changed frame.',
      ],
      [
        'Durability',
        'Run staging_and_lock_tests, r01_r02_durability_tests and wal_concurrency_tests. Include csv_repair_tests and snapshot_pruner for file changes. Test interrupted restores with tests/test_p0_remediation.py.',
      ],
      [
        'Browser / API',
        'Run api_tests plus the frontend auditLog, authSessionSafety, streamRecovery and kioskAutoReload suites. Check both built HTML entries against the lab.',
      ],
    ],
    28,
    ['Area', 'Tests to inspect first'],
  ),
  note(
    'Finish with release checks',
    'Run the remaining infer, video and bench targets from CI. A green software run still leaves hardware qualification on ' +
      see(29, 'the GPU runner') +
      '.',
  ),
)

add(
  39,
  'Training and evaluation',
  'Train and evaluate a candidate',
  'Use a separate GPU workstation and a versioned copy of the dataset. Keep the current production model and its training inputs available throughout.',
  'scripts/train_rfdetr_nano_v2.py · scripts/evaluate_rfdetr.py · dataset/data.yaml',
  steps(
    [
      'Prepare the environment',
      'Use the GPU setup on page 10. Confirm that Python can import torch and rfdetr and that CUDA is available. The training script sets RF_HOME to runs/rf_home unless overridden. Allow space for weights, caches and checkpoints.',
    ],
    [
      'Inspect the dataset',
      'Place data.yaml at dataset/data.yaml. Check train, valid and test with images and matching YOLO labels. Each label row contains the zero-based class index and normalised centre x, centre y, width and height. Verify nc=7 and the exact names and order on page 16.',
    ],
    [
      'Protect the comparison',
      'Keep neighbouring video frames from the same event in one split. Freeze the test split. Record label revisions, missing-packet examples, empty crates, corner cases and lighting conditions.',
    ],
  ),
  shell(`PY=.venv_linux/bin/python
RUN="runs/nano_v2_$(date +%Y%m%d_%H%M%S)"
"$PY" scripts/train_rfdetr_nano_v2.py \\
  --epochs 100 --batch-size 8 --output-dir "$RUN"
"$PY" scripts/evaluate_rfdetr.py \\
  --checkpoint "$RUN/checkpoint_best_total.pth" --split all`),
  text(
    'What the scripts do',
    'Training uses a learning rate of 0.0001, seed 42, four workers and a test run. An existing output directory is refused unless you supply --resume with an existing checkpoint. Evaluation accepts val, test or all. Save the printed metrics and compare like splits.',
  ),
  note(
    'Record the weights that actually loaded',
    'Evaluation and export can fall back to checkpoint_best_ema.pth in the same folder if the requested file is absent. Check the printed path and hash the file before drawing conclusions.',
    'warn',
  ),
)

add(
  40,
  'Export and sample inspection',
  'Check a model before promotion',
  'Keep the printed path, checkpoint hash, class map and package versions.',
  'scripts/export_rfdetr.py · scripts/aavin_inspector.py · AAVIN_TRAINED_MODEL_CORE/minimal_inference_example/',
  text('Export the checkpoint from page 39'),
  shell(`"$PY" scripts/export_rfdetr.py \\
  --checkpoint "$RUN/checkpoint_best_total.pth" \\
  --output-dir "$RUN/exported_onnx" --opset 17 --size 544`),
  text(
    'Run a known image first',
    'Use Python 3.11 with NumPy, Pillow, OpenCV and ONNX Runtime. Repeat with the candidate path and a new output folder.',
  ),
  shell(`SAMPLE=AAVIN_TRAINED_MODEL_CORE/minimal_inference_example
OUT=$(mktemp -d)
python3 scripts/aavin_inspector.py \\
  --model model/rfdetr-nano-544.onnx --conf 0.40 \\
  --source "$SAMPLE/sample_crate.jpg" --output-dir "$OUT"
cat "$OUT/crate_audit_log.csv"`),
  pair(
    '<figure><div class="frame"><img src="screens/inspected_sample_crate.jpg" alt="Twelve red pouches marked in the central blue crate" style="display:block;width:100%"></div><figcaption><b>FIGURE</b>Reference image inspection.</figcaption></figure>',
    text(
      'Expected reference result',
      'The CSV shows <b>PASSED (12/12)</b> and Red_Packet: 12. Compare the boxes in inspected_sample_crate.jpg. This test exercises image inference. Tracking, exit timing and journal writes require separate checks.',
    ),
    'middle',
  ),
  note(
    'Dynamic export is a separate dependency',
    'Obtain the matching dynamic graph and its build procedure. This exporter has no batch-two option. Verify tensor shapes, both strict modes and a shadow run. Retain the previous pair. ' +
      see(29, 'Qualification'),
    'warn',
  ),
)

add(
  41,
  'Change recipes',
  'Make a change across the stack',
  'Start with an example of the existing behaviour and the result you want. Carry the example through the model, stored record, screen and export as applicable.',
  'aavin-core/{lib,dto}.rs · aavin-infer/engine.rs · aavin-track/regulator.rs · aavin-server/{state,routes}.rs',
  text(
    'Add or rename a product',
    'First decide whether this is a display name, a changed business rule or a new class that must be learned. Preserve old identifiers in historical rows and reports.',
  ),
  steps(
    [
      'Define the mapping',
      'Update VARIANTS, PACKET_VARIANT_IDS, aliases, capacity rules and value calculations in aavin-core. Check the order in KNOWN_VARIANT_LEX_ORDER and the special BLUE_200_IDX logic in the regulator.',
    ],
    [
      'Keep model indices compatible',
      'For new learned classes revise training labels and annotations, package metadata, inspector class lists and output dimensions in the inference engine. Retrain and export. Keep old graphs paired with code that understands their output.',
    ],
    [
      'Follow the value to the user',
      'Update lib/variants.ts, TypeScript types, dashboard and kiosk views, CSV headings and Python parity logic. Test empty, mixed and pure crates, one above and below target, and historical rows.',
    ],
  ),
  text(
    'Add a durable setting',
    'Define the default and bounds. Extend SettingsPatch, validation and the app_settings read and write paths. Publish the effective value in the DTO and UI after persistence. Exercise concurrent requests, failed writes, restart and a source change.',
  ),
  text(
    'Change the database',
    'Check both Rust initialisation and Python readers, pending payload compatibility, backup validation and CSV repair. Test upgrade and interrupted recovery on a historical copy. If the old binary cannot read the new state, arrange a recovery point and explicitly plan for intervening writes.',
  ),
  note(
    'Before merging',
    'Link the change to its test case, migration or rollback procedure and release evidence. Update the relevant page of this guide and any affected operator pictures.',
  ),
)

add(
  42,
  'Utilities and upkeep',
  'Maintain the supporting tools',
  'Keep diagnostic programs, recording and training separate from the running inspection service. Check who owns a camera before opening it a second time.',
  'system_doctor.sh · launch_webcam_test.sh · scripts/{aavin_inspector,recorder}.py · scripts/record_cctv.sh',
  grid(
    [
      [
        'System doctor',
        'Read system_doctor.sh first. It can install packages or create an environment. Run it on a prepared maintenance host. Capture version differences before making changes.',
      ],
      [
        'Webcam check',
        'The desktop launchers use the standalone inspector. Use OpenCV with GUI support. On a numeric camera, C cycles devices. S saves a picture, + and − change confidence by 0.05, Q or Esc quits. Verify the output folder.',
      ],
      [
        'Other Python tools',
        'deploy_aavin_inspector.py is a separate image inspection path. cctv_stream.py, gst_worker.py and conveyor_crate_tracker.py support Python workflows. Production capture and tracking run in Rust.',
      ],
      [
        'Recording',
        'record_cctv.sh launches recorder.py via system Python with GI and GStreamer. H.265 is segmented into MKV without re-encoding. Configure AAVIN_RECORD_DIR, AAVIN_RECORD_SEGMENT_SEC and AAVIN_MAX_RECORD_GIB. See page 21 for defaults.',
      ],
    ],
    27,
    ['Entry point', 'Operating notes'],
  ),
  note(
    'The recorder can remove older files',
    'Keep approved fixtures in a separate archive. Cleanup searches under the recording root for closed MKV segments. Verify the directory before use. The stop_recording_at_limit.sh utility assumes an independently installed recorder service.',
    'warn',
  ),
  text(
    'Suggested maintenance rhythm',
    '<b>Each shift</b> check one saved inspection, free space, queue health and clock. <b>Weekly</b> compare disk growth, latency, dropped frames and unresolved counts. Check backups and expiry dates. <b>Before each release</b> practise recovery, retest both GPU modes and check both screens. Agree the schedule with site operations.',
  ),
)

add(
  43,
  'Reference files and results',
  'Identify the reference build',
  'These fingerprints describe the local handover checkout in December 2026. Compare the deployed files independently before using them as a baseline.',
  'Local SHA-256 measurements · rust_backend/fixtures/video_replay_oracle.json · scripts/aavin_inspector.py',
  shell(`# Git revision
3eb9dca4538933e848ce17c445d14e25f40d48d4
# model/rfdetr-nano-544.onnx
7371132955429a3efefc629fb2ec411b7e955019c9b10f58d065fb02affc45a7
# model/dyn_test/rfdetr-nano-544-dyn.onnx
88ce5d76decb732b3374de29702f5a283531b206d4c45caf169994fba0657507
# web_dashboard/uploads/conveyor_inspection_demo.mp4
3d3fbb5b80bce77f78b9eb060c29cbdb374d5f33004f050ad54441c138c83841
# web_dashboard/uploads/part001_170914_00000.mkv
3f076f551d1cf7ccbdc6b15cb817c73c839d4a697f9b683273ff414fbd61aa1a`),
  text(
    'Compare with sha256sum',
    'The primary file in AAVIN_TRAINED_MODEL_CORE/model matched the first ONNX digest. Keep a release manifest outside this checkout with the approved asset revisions and retrieval locations.',
  ),
  grid(
    [
      [
        'Replay',
        '120 demo and 90 CCTV frames matched the reference product, raw count, verified count and logged results. No dropped frames in the replay.',
      ],
      [
        'Focused tests',
        '16 Rust tests for capacity, tracking, staging, durability and CSV repair. 15 Python tests for storage and parity. 40 dashboard tests. All passed.',
      ],
      [
        'Isolated operation',
        'Checked sign-in, Audit Log, reset cancellation and locking. Backup and restore preserved an empty pair and a synthetic shift of three crates, two passes, one defect and 35 pouches. The CPU image test found 12 red pouches.',
      ],
    ],
    29,
    ['Local check', 'Observed outcome'],
  ),
  note(
    'Still required on site',
    'Verify the installed camera, GPU driver and providers, strict GPU runs, production service and proxy, and a restore drill with representative data. Use the actual release candidate for sign-off.',
    'warn',
  ),
)

add(
  44,
  'Ownership worksheet',
  'Record the transfer of ownership',
  'Keep this sheet with the signed handover and supporting evidence.',
  '',
  lines(
    'Primary maintainer / team',
    'Deputy and escalation contact',
    'Shift supervisor / line identifier',
    'Site IT / camera and network owner',
    'Repository and GPU runner owner',
    'Model, dataset and registry owner',
    'Backup owner / restore contact',
    'Certificate owner / renewal date',
    'Release record / revision',
    'Last restore drill / elapsed time',
    'Maximum acceptable data loss',
    'Target time to restore service',
  ),
  text('Acceptance checks'),
  checks(
    'A second engineer built and ran the lab, then traced a saved inspection.',
    'The team has company access to weights, clips, data, checkpoints and the dynamic model build procedure.',
    'The team verified access to site settings, deployment files and the secret store. Personal access has an agreed end date.',
    'A restore matched known totals, records and photos. The team practised rollback and assigned owners to outstanding issues.',
  ),
  lines('Outstanding issue register / due date', 'Accepted by / date'),
  note(
    'Keep secrets out of this sheet',
    'Use a restricted reference or a team name. Omit tokens, camera credentials and private keys.',
  ),
)
