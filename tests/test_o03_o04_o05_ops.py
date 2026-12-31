from __future__ import annotations

import hashlib
import json
import os
import shutil
import socket
import subprocess
import sys
import textwrap
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parent.parent


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def _make_ops_fixture_repo(tmp_path: Path) -> tuple[Path, Path]:
    repo = tmp_path / "repo"
    (repo / "scripts").mkdir(parents=True)
    (repo / "AAVIN_TRAINED_MODEL_CORE" / "metadata").mkdir(parents=True)
    (repo / "rust_backend" / "fixtures").mkdir(parents=True)
    (repo / "web_dashboard" / "frontend" / "src").mkdir(parents=True)
    (repo / ".github" / "workflows").mkdir(parents=True)

    shutil.copy2(PROJECT_ROOT / "scripts" / "verify_release_readiness.sh", repo / "scripts" / "verify_release_readiness.sh")
    os.chmod(repo / "scripts" / "verify_release_readiness.sh", 0o755)
    shutil.copy2(PROJECT_ROOT / "scripts/benchmark_evidence.py", repo / "scripts")
    (repo / "aavin_launch_video").mkdir()
    for filename in ("package.json", "package-lock.json", "tsconfig.json"):
        (repo / "aavin_launch_video" / filename).write_text("{}\n", encoding="utf-8")
    (repo / "ok.sh").write_text("#!/usr/bin/env bash\nset -euo pipefail\necho ok\n", encoding="utf-8")
    os.chmod(repo / "ok.sh", 0o755)

    (repo / "AAVIN_TRAINED_MODEL_CORE" / "metadata" / "model_metadata.json").write_text('{"ok": true}\n', encoding="utf-8")
    (repo / "AAVIN_TRAINED_MODEL_CORE" / "metadata" / "class_labels.yaml").write_text("0: Blue_Crater\n", encoding="utf-8")
    (repo / "rust_backend" / "fixtures" / "sample.json").write_text('{"v": 1}\n', encoding="utf-8")
    for name in ("package.json", "package-lock.json", "tsconfig.json", "components.json"):
        (repo / "web_dashboard" / "frontend" / name).write_text("{}\n", encoding="utf-8")
    (repo / ".github" / "workflows" / "ci.yml").write_text("name: CI\non: [push]\n", encoding="utf-8")
    (repo / "rust_backend" / "Cargo.lock").write_text("# lock\n", encoding="utf-8")
    (repo / "requirements.txt").write_text("pytest\n", encoding="utf-8")
    (repo / "requirements-dev.txt").write_text("ruff\n", encoding="utf-8")

    subprocess.run(["git", "init", "-q"], cwd=repo, check=True)
    subprocess.run(["git", "add", "."], cwd=repo, check=True)
    subprocess.run(
        ["git", "-c", "user.name=Audit", "-c", "user.email=audit@local", "commit", "-q", "-m", "init"],
        cwd=repo,
        check=True,
    )

    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    sc = bin_dir / "shellcheck"
    sc.write_text("#!/usr/bin/env bash\nexit 0\n", encoding="utf-8")
    sc.chmod(0o755)
    return repo, bin_dir


def _run_verifier(repo: Path, extra_args: list[str], env: dict[str, str], out_json: Path) -> tuple[subprocess.CompletedProcess[str], dict]:
    res = subprocess.run(
        ["bash", "scripts/verify_release_readiness.sh", *extra_args, "--output", str(out_json)],
        cwd=repo,
        env=env,
        capture_output=True,
        text=True,
        timeout=30,
    )
    manifest = json.loads(out_json.read_text(encoding="utf-8")) if out_json.is_file() else {}
    return res, manifest


def test_o03_ops_checks_propagate_shell_yaml_tool_and_perm_failures(tmp_path: Path):
    repo, bin_dir = _make_ops_fixture_repo(tmp_path)
    py_bin = Path(sys.executable).parent
    base_env = {
        "PATH": f"{bin_dir}:{py_bin}:/usr/bin:/bin",
        "HOME": str(tmp_path),
        "TMPDIR": str(tmp_path),
    }

    # 1. The clean ops step passes but skipped software checks prevent qualification
    res, man = _run_verifier(
        repo,
        ["--skip-python", "--skip-rust", "--skip-frontend"],
        base_env,
        tmp_path / "clean.json",
    )
    assert res.returncode == 2, res.stderr
    assert man["overall_status"] == "incomplete"
    assert man["release_eligible"] is False
    assert "rust_bench_tests" in man["incomplete_checks"]
    assert "ops_shell_and_json" not in man["incomplete_checks"]

    # 2. Broken shell script must fail step & overall status despite ok.sh existing
    bad_sh = repo / "bad.sh"
    bad_sh.write_text("#!/usr/bin/env bash\nif true; then\n", encoding="utf-8")
    res_bad_sh, man_bad_sh = _run_verifier(
        repo,
        ["--skip-python", "--skip-rust", "--skip-frontend"],
        base_env,
        tmp_path / "bad_sh.json",
    )
    assert res_bad_sh.returncode != 0
    assert man_bad_sh["overall_status"] == "fail"
    assert dict((c["name"], c["status"]) for c in man_bad_sh["checks"])["ops_shell_and_json"] == "fail"
    bad_sh.unlink()

    # 3. Missing shellcheck must fail when ops checks run (isolated PATH excludes /usr/bin)
    no_sc_bin = tmp_path / "no_sc_bin"
    no_sc_bin.mkdir()
    for tool in (
        "bash", "sh", "git", "mktemp", "rm", "cat", "date", "find",
        "chmod", "mkdir", "cp", "mv", "ln", "ls", "dirname", "readlink",
        "awk", "sed", "grep", "sort", "tr", "wc", "env",
    ):
        found = shutil.which(tool)
        if found:
            (no_sc_bin / tool).symlink_to(found)
    assert shutil.which("shellcheck", path=f"{no_sc_bin}:{py_bin}") is None
    no_sc_env = {
        "PATH": f"{no_sc_bin}:{py_bin}",
        "HOME": str(tmp_path),
        "TMPDIR": str(tmp_path),
    }
    res_nosc, man_nosc = _run_verifier(
        repo,
        ["--skip-python", "--skip-rust", "--skip-frontend"],
        no_sc_env,
        tmp_path / "no_sc.json",
    )
    assert res_nosc.returncode != 0
    assert "shellcheck is required" in res_nosc.stderr
    assert dict((c["name"], c["status"]) for c in man_nosc["checks"])["ops_shell_and_json"] == "fail"

    # 4. Broken workflow YAML must fail
    broken_yml = repo / ".github" / "workflows" / "broken.yml"
    broken_yml.write_text("name: broken\njobs: [unclosed\n", encoding="utf-8")
    res_yml, man_yml = _run_verifier(
        repo,
        ["--skip-python", "--skip-rust", "--skip-frontend"],
        base_env,
        tmp_path / "bad_yml.json",
    )
    assert res_yml.returncode != 0
    assert dict((c["name"], c["status"]) for c in man_yml["checks"])["ops_shell_and_json"] == "fail"
    broken_yml.unlink()

    # 5. World-writable script (S02) must fail ops check
    os.chmod(repo / "ok.sh", 0o777)
    res_perm, man_perm = _run_verifier(
        repo,
        ["--skip-python", "--skip-rust", "--skip-frontend"],
        base_env,
        tmp_path / "bad_perm.json",
    )
    assert res_perm.returncode != 0
    assert dict((c["name"], c["status"]) for c in man_perm["checks"])["ops_shell_and_json"] == "fail"
    os.chmod(repo / "ok.sh", 0o755)


def test_o04_model_precedence_and_gpu_preflight_enforcement(tmp_path: Path):
    repo, bin_dir = _make_ops_fixture_repo(tmp_path)
    custom_model = tmp_path / "custom.onnx"
    custom_dyn = tmp_path / "custom-dyn.onnx"
    custom_model.write_bytes(b"primary-onnx-bytes")
    custom_dyn.write_bytes(b"dyn-onnx-bytes")

    # Simulate a failing release storage test without touching hardware.
    cargo_stub = bin_dir / "cargo"
    cargo_stub.write_text(
        '#!/usr/bin/env bash\n'
        'if [[ "$*" == *"--release"* && "$*" == *"--test staging_and_lock_tests"* ]]; then exit 1; fi\n'
        'exit 0\n',
        encoding="utf-8",
    )
    cargo_stub.chmod(0o755)

    py_bin = Path(sys.executable).parent
    env = {
        "PATH": f"{bin_dir}:{py_bin}:/usr/bin:/bin",
        "HOME": str(tmp_path),
        "TMPDIR": str(tmp_path),
        "AAVIN_MODEL_PATH": str(custom_model),
        "AAVIN_DYN_PASS2_ONNX": str(custom_dyn),
    }

    res, man = _run_verifier(
        repo,
        ["--skip-python", "--skip-rust", "--skip-frontend", "--skip-ops", "--with-gpu"],
        env,
        tmp_path / "gpu_ok.json",
    )
    # The storage failure and the two missing benchmark reports are independent.
    assert res.returncode == 1, res.stderr
    assert man["overall_status"] == "fail"
    assert "storage_admission" in man["required_checks"]
    assert "storage_admission" in man["incomplete_checks"]
    assert {c["name"]: c["status"] for c in man["checks"]}["storage_admission"] == "fail"
    assert len(man["evidence_errors"]) == 2
    assert {c["name"]: c["status"] for c in man["checks"]}["gpu_model_preflight"] == "pass"
    assert man["artifacts"]["onnx_model_path"] == str(custom_model)
    assert man["artifacts"]["onnx_model_sha256"] == hashlib.sha256(b"primary-onnx-bytes").hexdigest()
    assert man["artifacts"]["dyn_pass2_onnx_path"] == str(custom_dyn)
    assert man["batched_tta_active"] is True
    assert man["execution_mode"] == "gpu"

    # Explicit opt-out AAVIN_BATCHED_TTA=0 overrides presence of dyn file
    env_nobatch = {**env, "AAVIN_BATCHED_TTA": "0"}
    res_nb, man_nb = _run_verifier(
        repo,
        ["--skip-python", "--skip-rust", "--skip-frontend", "--skip-ops"],
        env_nobatch,
        tmp_path / "cpu_nobatch.json",
    )
    assert res_nb.returncode == 2
    assert man_nb["overall_status"] == "incomplete"
    assert not man_nb["release_eligible"]
    assert "storage_admission" not in man_nb["required_checks"]
    assert man_nb["batched_tta_active"] is False

    # Missing primary ONNX MUST fail gpu_model_preflight when --with-gpu is passed
    env_missing = {**env, "AAVIN_MODEL_PATH": str(tmp_path / "absent.onnx")}
    res_miss, man_miss = _run_verifier(
        repo,
        ["--skip-python", "--skip-rust", "--skip-frontend", "--skip-ops", "--with-gpu"],
        env_missing,
        tmp_path / "gpu_miss.json",
    )
    assert res_miss.returncode != 0
    assert dict((c["name"], c["status"]) for c in man_miss["checks"])["gpu_model_preflight"] == "fail"


def _write_mock_shadow_server(path: Path) -> None:
    path.write_text(
        textwrap.dedent("""\
        #!/usr/bin/env python3
        import json, os, signal, sys, time
        from http.server import BaseHTTPRequestHandler, HTTPServer

        args = sys.argv[1:]
        host = args[args.index("--host") + 1]
        port = int(args[args.index("--port") + 1])

        mode = os.environ.get("MOCK_SHADOW_MODE", "good")
        state = {"fid": 0}

        def on_term(signum, frame):
            if mode == "ignore_term":
                return
            if mode == "nonzero_term":
                sys.exit(2)
            sys.exit(0)

        signal.signal(signal.SIGTERM, on_term)

        class H(BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass
            def do_GET(self):
                if self.path != "/healthz":
                    self.send_response(404)
                    self.end_headers()
                    return
                if mode == "static_fid":
                    state["fid"] = 1
                else:
                    state["fid"] += 1
                payload = {
                    "status": "ok",
                    "ready": True,
                    "persistence_ok": True,
                    "inference_ready": True,
                    "inference_provider": "TensorRTExecutionProvider",
                    "source_kind": "sim" if mode == "wrong_source_kind" else "cctv",
                    "pipeline_status": "SIM" if mode == "wrong_source_kind" else "LIVE",
                    "source_frame_id": state["fid"],
                    "decode_mode": "NVDEC",
                    "capture_fps": 25.0,
                    "inference_fps": 25.0,
                }
                body = json.dumps(payload).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        HTTPServer((host, port), H).serve_forever()
        """),
        encoding="utf-8",
    )
    path.chmod(0o755)


def test_o05_shadow_run_rejects_wrong_source_static_fid_and_bad_sigterm(tmp_path: Path):
    mock_bin = tmp_path / "mock_aavin_server.py"
    _write_mock_shadow_server(mock_bin)
    shadow_script = PROJECT_ROOT / "scripts" / "shadow_run_rust.sh"

    def run_shadow(mode: str, seconds: int = 2, interval: int = 1, stop_timeout: int = 3):
        port = _free_port()
        data_dir = tmp_path / f"data_{mode}_{port}"
        env = {
            **os.environ,
            "AAVIN_SHADOW_BIN": str(mock_bin),
            "AAVIN_SHADOW_STOP_TIMEOUT_SECS": str(stop_timeout),
            "MOCK_SHADOW_MODE": mode,
        }
        return subprocess.run(
            [
                "bash",
                str(shadow_script),
                "--port", str(port),
                "--source", "cctv",
                "--seconds", str(seconds),
                "--sample-interval", str(interval),
                "--data-dir", str(data_dir),
            ],
            env=env,
            capture_output=True,
            text=True,
            timeout=25,
        )

    assert run_shadow("good", seconds=4, interval=1).returncode == 0
    assert run_shadow("wrong_source_kind", seconds=4, interval=1).returncode != 0
    assert run_shadow("static_fid", seconds=4, interval=1).returncode != 0
    # Fewer than 2 settled samples (single initial sample only) must fail active source check
    assert run_shadow("good", seconds=1, interval=5).returncode != 0
    bad_stop = run_shadow("nonzero_term", seconds=4, interval=1)
    assert bad_stop.returncode != 0
    assert "exited non-zero on SIGTERM (exit=2)" in bad_stop.stderr
    assert run_shadow("ignore_term", seconds=4, interval=1, stop_timeout=1).returncode != 0
