"""Validate the per-run model identities recorded by aavin-bench."""

import json
from pathlib import Path
import re


def read_benchmarks(folder: Path, outcomes: dict[str, str]):
    reports = {}
    errors = []
    for name, stem, batched in (
        ("sequential", "seq", False),
        ("batched_tta", "batched", True),
    ):
        outcome = outcomes.get(stem)
        if outcome not in ("pass", "success", "fail", "failure"):
            continue
        try:
            raw = json.loads(
                (folder / f"bench-{stem}.json").read_text(encoding="utf-8")
            )
            if not isinstance(raw, dict):
                raise ValueError("expected an object")
            reports[name] = raw
            if raw.get("status") == "failed" and outcome in ("fail", "failure"):
                continue
            if (
                raw.get("status") != "passed"
                or raw.get("actual_batched_tta") is not batched
                or raw.get("mode") != "all"
                or raw.get("strict_ok") is not True
                or raw.get("strict") is not True
            ):
                raise ValueError("invalid benchmark status, mode or strict result")
            for key in ["onnx", "dyn_pass2_onnx"]:
                digest = raw.get(key + "_sha256")
                if key == "dyn_pass2_onnx" and not batched:
                    if raw.get(key) is not None or digest is not None:
                        raise ValueError("unexpected dynamic model")
                elif not raw.get(key) or not re.fullmatch(r"[0-9a-f]{64}", str(digest)):
                    raise ValueError(f"missing {key} identity")
        except (OSError, ValueError) as error:
            errors.append(f"{name} evidence unavailable or invalid ({error})")
    return reports, errors
