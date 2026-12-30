"""Synthetic regression tests for shift recovery, evidence and operator tooling."""

import argparse
import ast
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import shlex
import sqlite3
import subprocess
import sys
from types import SimpleNamespace
from unittest.mock import patch

import numpy as np
import pytest

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "scripts"), str(ROOT / "web_dashboard")]
from benchmark_evidence import read_benchmarks
from conveyor_crate_tracker import ConveyorCrateTracker
from db import InspectionOutbox, ProductionDB
import recorder
import shift_logs


def test_csv_authority_and_failed_preservation(tmp_path):
    dt = datetime(2026, 11, 29, 10, 15)
    record = dict(
        crate_id="c1",
        total_packets=60,
        total_liters=12,
        total_value_rs=600,
        verdict="PASSED",
        breakdown={"Purple_Packet_200": 3},
    )
    file = shift_logs.append_crate_to_shift_log(tmp_path, dt, record)
    original = file.read_text()

    def read(**kwargs):
        return shift_logs.read_shift_folder_records(
            tmp_path, *file.relative_to(tmp_path).parts[:-1], **kwargs
        )

    class DB:
        def iter_shift_crates_for_csv(self, sid):
            return [
                dict(
                    record,
                    created_at=str(dt),
                    verified_packets=60,
                    breakdown_json=json.dumps(record["breakdown"]),
                )
            ]

        def get_crates_by_ids(self, ids):
            return {
                "c1": dict(
                    record,
                    created_at=str(dt),
                    verified_packets=60,
                    raw_optical_packets=3,
                )
            }

    assert read()[0]["expected_packets"] == 60
    assert read()[0]["raw_optical_packets"] is None
    assert read()[0]["is_compensated"] is None
    assert read(db=DB())[0]["raw_optical_packets"] == 3
    file.write_text(original + original.splitlines()[1] + "\n")
    shift_logs.sync_db_crates_to_folders(tmp_path, DB())
    assert len(read()) == 1
    file.write_text(original.replace(",60,", ",6,"))
    shift_logs.sync_db_crates_to_folders(tmp_path, DB())
    assert read()[0]["verified_packets"] == 60
    file.write_text(original.replace(",60,", ",bad,"))
    assert shift_logs._summarize_csv_checked(file)[1]
    assert not read()
    damaged = original.replace("Timestamp", "Damaged")
    file.write_text(damaged)
    with (
        patch("shutil.copy2", side_effect=OSError("copy failed")),
        pytest.raises(OSError),
    ):
        shift_logs.append_crate_to_shift_log(tmp_path, dt, dict(record, crate_id="c2"))
    assert file.read_text() == damaged
    shift_logs.append_crate_to_shift_log(tmp_path, dt, dict(record, crate_id="c2"))
    assert {r["crate_id"] for r in read()} == {"c1", "c2"}
    file.write_text(original.replace("c1", "c2").replace("10:15", "10:16"))
    shift_logs.sync_db_crates_to_folders(tmp_path, DB())
    assert read(limit=1)[0]["crate_id"] == "c2"


def record():
    return dict(
        crate_id="CR-TEST",
        timestamp="14:10:00",
        dominant_id="red_1000",
        dominant_name="Red_Packet",
        raw_optical_packets=12,
        verified_packets=12,
        expected_packets=12,
        total_packets=12,
        total_liters=12.0,
        total_value_rs=816.0,
        verdict="PASSED",
        verdict_level="pass",
        breakdown={"red_1000": 12},
        snapshot_url="",
        thumbnail_url="",
        is_compensated=False,
        overlap_note="",
    )


def test_validate_before_push_and_replay(tmp_path):
    ob = InspectionOutbox(tmp_path)
    dt = datetime(2026, 1, 2, 14, 10, tzinfo=timezone.utc)
    partial = record()
    del partial["is_compensated"]
    for when, payload in [(dt, partial), (dt.replace(tzinfo=None), record())]:
        with pytest.raises(ValueError):
            ob.push(1, when, payload, None)
        assert ob.depth == 0
    ob.push(1, dt, record(), None)
    with sqlite3.connect(ob.path) as con:
        con.execute("UPDATE pending SET width=1")
    con.close()
    ob.next_valid_or_quarantine()
    assert ob.quarantined_count() == 1
    with pytest.raises(ValueError):
        ob.replay_quarantined("CR-TEST", json.dumps(record()))
    assert ob.quarantined_count() == 1 and ob.depth == 0


@pytest.mark.parametrize("interrupt", [True, False])
def test_restore_preserves_emergency_journal_and_resumes_across_cwd(
    tmp_path, interrupt
):
    data = tmp_path / "data"
    data.mkdir()
    other = tmp_path / "other"
    other.mkdir()
    vault = tmp_path / "archives"
    ProductionDB(data / "aavin_production.db")
    InspectionOutbox(data)

    def call(*args, cwd=tmp_path, fault=""):
        p = subprocess.run(
            [
                sys.executable,
                ROOT / "scripts/db_backup_tool.py",
                "--data-dir",
                "data" if cwd == tmp_path else data,
                "--backup-root",
                vault,
                *args,
            ],
            cwd=cwd,
            env={**os.environ, "AAVIN_TEST_FAULT": fault},
            capture_output=True,
            text=True,
            timeout=30,
        )
        assert p.returncode == (1 if fault else 0), p.stderr

    call("backup")
    first = next(vault.glob("pre_rust_cutover_*"))
    if interrupt:
        call("restore-backup", first, "--confirm-restore", fault="after_first_swap")
        call("recover-swap", cwd=other)
        call("recover-swap")
    else:
        trace = data / "unresolved_exits.jsonl"
        payload = (
            json.dumps(
                dict(
                    crate_id="CR-TEST",
                    shift_id=1,
                    observed="2026-01-02T14:10:00+00:00",
                    record=record(),
                    reason="shutdown_lock",
                )
            )
            + "\n"
        )
        trace.write_text(payload)
        call("restore-backup", first, "--confirm-restore", "--force")
        archive = next(vault.glob("pre_restore_*"))
        call("verify-backup", archive)
        call("restore-backup", archive, "--confirm-restore")
        assert trace.read_text() == payload


@pytest.mark.parametrize(
    "accepted,event,prior,expected",
    [
        (False, None, 0, 3),
        (True, None, 0, 3),
        (True, 1, 0, 0),
        (True, 2, 0, 3),
        (False, None, 2, 2),
    ],
)
def test_recorder_requires_eos_confirmation(accepted, event, prior, expected):
    gst = SimpleNamespace(
        SECOND=10**9,
        Event=SimpleNamespace(new_eos=lambda: 1),
        MessageType=SimpleNamespace(EOS=1, ERROR=2),
    )
    pipeline = SimpleNamespace(send_event=lambda _: accepted)
    bus = SimpleNamespace(
        timed_pop_filtered=lambda *_: (
            None if event is None else SimpleNamespace(type=event)
        )
    )
    assert recorder.finalize(pipeline, bus, gst, prior) == expected


@pytest.mark.parametrize("mode", ["seq", "batched"])
def test_evidence_requires_active_model_digest(tmp_path, mode):
    file = tmp_path / f"bench-{mode}.json"
    payload = dict(
        mode="all",
        strict=True,
        strict_ok=True,
        status="passed",
        actual_batched_tta=mode == "batched",
        onnx="test.onnx",
        onnx_sha256="a" * 64,
    )
    if mode == "batched":
        payload["dyn_pass2_onnx"] = "other.onnx"
        payload["dyn_pass2_onnx_sha256"] = "b" * 64
    file.write_text(json.dumps(payload))
    assert not read_benchmarks(tmp_path, {mode: "pass"})[1]
    del payload["onnx_sha256" if mode == "seq" else "dyn_pass2_onnx_sha256"]
    file.write_text(json.dumps(payload))
    assert read_benchmarks(tmp_path, {mode: "pass"})[1]


@pytest.mark.parametrize(
    "name", ["train_rfdetr_nano_v2", "evaluate_rfdetr", "export_rfdetr"]
)
def test_readme_commands_parse_without_model_imports(name, monkeypatch):
    readme = (ROOT / "README.md").read_text().replace("\\\n", " ")
    path = Path("scripts") / (name + ".py")
    command = next(
        s
        for s in readme.splitlines()
        if s.startswith("./.venv_linux/bin/python " + str(path))
    )
    fn = next(
        x
        for x in ast.parse((ROOT / path).read_text()).body
        if isinstance(x, ast.FunctionDef) and x.name == "parse_args"
    )
    ns = dict(
        Path=Path,
        argparse=argparse,
        PROJECT_DIR=ROOT,
        DEFAULT_CHECKPOINT=Path("fake.pth"),
        DEFAULT_OUTPUT_DIR=Path("out"),
    )
    exec(compile(ast.Module(body=[fn], type_ignores=[]), str(path), "exec"), ns)
    monkeypatch.setattr(sys, "argv", shlex.split(command)[1:])
    ns["parse_args"]()


def frame(t, i, mode):
    y = 170 + 5 * i
    boxes = [[50, y - 70, 250, y + 70], [130, y - 10, 145, y + 10]]
    classes = [0, 3]
    if mode == "edge":
        boxes = [
            [50, y - 70, 250, y + 70],
            [250, y - 70, 450, y + 70],
            [239, y - 10, 245, y + 10],
        ]
        classes = [0, 1, 2]
    if mode == "absent":
        if i == 3:
            boxes = []
            classes = []
        else:
            classes = [0, 2]
    if mode == "blank" and i > 0:
        boxes = boxes[:1]
        classes = [0]
    return t.update(
        np.zeros((400, 500, 3), dtype=np.uint8),
        np.array(boxes, dtype=np.float32),
        np.full(len(boxes), 0.95),
        np.array(classes),
    )


@pytest.mark.parametrize(
    ("mode", "counts"),
    [("200ml", [60]), ("edge", [1, 0]), ("absent", []), ("blank", [0])],
)
def test_tracker_gate_ownership_and_aging(mode, counts):
    tracker = ConveyorCrateTracker()
    for i in range(4):
        result = frame(tracker, i, mode)
    events = result["newly_logged_crates"]
    assert [e["total_packets"] for e in events] == counts
    if mode == "200ml":
        assert events[0]["volume_liters"] == 12.0


def test_sink_failure_does_not_consume_exit(tmp_path):
    tracker = ConveyorCrateTracker(event_sink_path=tmp_path)
    with pytest.raises(OSError):
        for i in range(4):
            frame(tracker, i, "200ml")
    assert tracker.lifetime_crates_counted == 0
    tracker.event_sink_path = tmp_path / "events.jsonl"
    assert len(frame(tracker, 4, "200ml")["newly_logged_crates"]) == 1
    assert len(tracker.event_sink_path.read_text().splitlines()) == 1


@pytest.mark.parametrize(
    "mode,expected",
    [
        ("inactive", 0),
        ("missing", 1),
        ("bad_du", 1),
        ("bad_df", 1),
        ("over_cap", 0),
        ("stop_unknown", 1),
        ("no_poll", 2),
    ],
)
def test_watcher_confirms_state_and_samples(tmp_path, mode, expected):
    # No service manager or real filesystem statistics are used in this test.
    commands = {
        "sleep": "exit 0",
        "systemctl": """
if [[ $1 == stop ]]; then touch "$HOME/stopped"; exit 0; fi
if [[ $MODE == missing || ($MODE == stop_unknown && -f $HOME/stopped) ]]; then exit 1; fi
echo LoadState=loaded
echo Result=success
if [[ $MODE == inactive || -f $HOME/stopped ]]; then echo ActiveState=inactive; else echo ActiveState=active; fi
""",
        "du": 'echo "1073741825 footage"; [[ $MODE != bad_du ]]',
        "df": 'echo header; if [[ $MODE == bad_df ]]; then echo "x 1 2 3x"; else echo "x 1 2 9876543210"; fi',
    }
    for name, body in commands.items():
        f = tmp_path / name
        f.write_text("#!/bin/bash\n" + body + "\n")
        f.chmod(0o700)
    env = dict(
        PATH=f"{tmp_path}:/usr/bin:/bin",
        HOME=str(tmp_path),
        AAVIN_RECORD_DIR=str(tmp_path / "recordings"),
        MODE=mode,
        AAVIN_MAX_RECORD_GIB="1",
        AAVIN_RECORD_WATCH_POLL_SEC="0" if mode == "no_poll" else "1",
    )
    result = subprocess.run(
        ["bash", ROOT / "scripts/stop_recording_at_limit.sh"], env=env, timeout=18
    )
    assert result.returncode == expected
    assert (tmp_path / "stopped").exists() == (mode in ("over_cap", "stop_unknown"))


@pytest.mark.parametrize("code", [0, 3])
def test_stop_waits_for_recorder_and_propagates_status(tmp_path, code):
    import fcntl
    import shutil
    import time

    wrapper = tmp_path / "record_cctv.sh"
    shutil.copy2(ROOT / "scripts/record_cctv.sh", wrapper)
    child = tmp_path / "recorder.py"
    child.write_text(
        "import signal,sys,pathlib,time\n"
        "def finish(*args):\n"
        "    time.sleep(.1)\n"
        "    pathlib.Path(__file__).with_suffix('.done').touch()\n"
        f"    sys.exit({code})\n"
        "signal.signal(signal.SIGTERM,finish)\n"
        "pathlib.Path(__file__).with_suffix('.ready').touch()\n"
        "signal.pause()\n"
    )
    data = tmp_path / "test footage"
    env = dict(
        PATH="/usr/bin:/bin",
        AAVIN_ENV_FILE="/dev/null",
        AAVIN_RECORD_DIR=str(data),
        AAVIN_CCTV_RTSP="test",
    )
    with subprocess.Popen(["bash", wrapper], env=env) as proc:
        try:
            for _ in range(200):
                if child.with_suffix(".ready").exists():
                    break
                time.sleep(0.01)
            assert child.with_suffix(".ready").exists()
            proc.terminate()
            assert proc.wait(timeout=5) == code
            assert child.with_suffix(".done").exists()
            assert not (data / "recorder.pid").exists()
            with (data / "recorder.lock").open() as lock:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        finally:
            if proc.poll() is None:
                proc.terminate()


def test_shift_count_index_is_optional_and_checks_identity(tmp_path):
    item = dict(record(), db_row_id=99, raw_optical_packets=11, is_compensated=True)
    file = shift_logs.append_crate_to_shift_log(
        tmp_path, datetime(2026, 11, 29, 10, 15), item
    )

    def read():
        return shift_logs.read_shift_folder_records(
            tmp_path, *file.relative_to(tmp_path).parts[:-1]
        )[0]

    assert read()["raw_optical_packets"] == 11
    assert read()["is_compensated"] is True
    assert read()["db_row_id"] == 99
    file.write_text(file.read_text().replace("CR-TEST", "CR-OTHER"))
    assert read()["raw_optical_packets"] is None


def test_sync_ignores_legacy_same_second_duplicate_id(tmp_path):
    dt = datetime(2026, 11, 29, 10, 15, 0)
    rec = dict(
        crate_id="CR-DUP-SEC",
        created_at=str(dt),
        verdict="PASSED",
        verified_packets=60,
        raw_optical_packets=3,
        is_compensated=1,
        total_liters=12.0,
        total_value_rs=600.0,
        breakdown_json=json.dumps({"Purple_Packet_200": 3}),
        id=1,
    )

    class LegacyDupDB:
        def stream_shift_crates_for_csv(self, sid=None):
            return [rec, dict(rec, id=2, raw_optical_packets=4)]

    added = shift_logs.sync_db_crates_to_folders(tmp_path, LegacyDupDB())
    assert added == 1
    rows = shift_logs.read_shift_folder_records(
        tmp_path, "2026-11", "Week-48", "2026-11-29", "Morning_Shift"
    )
    assert len(rows) == 1
    assert rows[0]["raw_optical_packets"] == 3
