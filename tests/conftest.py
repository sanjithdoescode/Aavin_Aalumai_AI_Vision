"""Pytest session isolation so tests never mutate the live production database or start camera capture."""

from __future__ import annotations

import atexit
import os
import tempfile

_ISOLATED_TEST_DIR = tempfile.TemporaryDirectory(prefix="aavin_pytest_data_")
atexit.register(_ISOLATED_TEST_DIR.cleanup)

os.environ["AAVIN_DATA_DIR"] = _ISOLATED_TEST_DIR.name
os.environ["AAVIN_DISABLE_CAPTURE_START"] = "1"
os.environ["AAVIN_CAMERA_SOURCE"] = "sim"
os.environ["AAVIN_ENV_FILE"] = "/dev/null"
