#!/usr/bin/env python3
"""Exercise renderer-smoke executable selection without starting a GPU process."""

import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
ARTIFACTS = Path(os.environ["HP2_ARTIFACT_DIR"]).resolve()
sys.path.insert(0, str(ROOT / "Build"))
import run_wgpu_smoke  # noqa: E402


class WgpuSmokeToolTests(unittest.TestCase):
    def setUp(self):
        ARTIFACTS.mkdir(parents=True, exist_ok=True)
        self.work = Path(tempfile.mkdtemp(prefix=self._testMethodName + "-", dir=ARTIFACTS))
        self.build = self.work / "build with spaces"
        self.build.mkdir()
        self.data = self.work / "data"
        (self.data / "System").mkdir(parents=True)
        (self.data / "System/Default.ini").write_text("[Engine.Engine]\nGameRenderDevice=fixture\n")
        self.results = {}

    def engine(self, name, tally=True, status=0, legacy=False, presented=2):
        binary = self.build / (name + (".exe" if os.name == "nt" else ""))
        marker = ('WgpuDrv: adapter "fixture adapter" backend Metal' if legacy else
                  'WgpuDrv: selected adapter fixture adapter')
        lines = [marker]
        if tally:
            lines.append(f"WgpuDrv: frames presented={presented} occluded=0 outdated=0 other_failure=0")
        binary = binary.resolve()
        binary.touch()
        self.results[str(binary)] = (status, ("\n".join(lines) + "\n").encode())
        return binary

    def run_smoke(self, *extra):
        command = [str(ROOT / "Build/run_wgpu_smoke.py"),
                   "--build-dir", str(self.build), "--data-root", str(self.data),
                   "--ticks", "2", *extra]

        def run_engine(args, **kwargs):
            status, stdout = self.results[args[0]]
            return subprocess.CompletedProcess(args, status, stdout, b"")

        output = io.StringIO()
        with (
            patch.object(sys, "argv", command),
            patch.dict(os.environ, HP2_ARTIFACT_DIR=str(self.work / "evidence")),
            patch.object(run_wgpu_smoke.subprocess, "run", side_effect=run_engine),
            contextlib.redirect_stdout(output),
        ):
            status = run_wgpu_smoke.main()
        return status, json.loads(output.getvalue())

    def test_defaults_to_current_rust_product(self):
        binary = self.engine("hp2_game_rust")
        code, report = self.run_smoke()
        self.assertEqual(code, 0, report)
        self.assertEqual(report["status"], "pass")
        self.assertEqual(report["command"][0], str(binary))
        self.assertEqual(report["data"]["frame_tally"]["presented"], 2)

    def test_legacy_adapter_marker_remains_supported(self):
        self.engine("hp2_game_rust", legacy=True)
        code, report = self.run_smoke()
        self.assertEqual(code, 0, report)
        self.assertEqual(report["adapter"], "fixture adapter")
        self.assertEqual(report["backend"], "Metal")

    def test_current_marker_does_not_invent_a_backend(self):
        self.engine("hp2_game_rust")
        code, report = self.run_smoke()
        self.assertEqual(code, 0, report)
        self.assertEqual(report["adapter"], "fixture adapter")
        self.assertIsNone(report["backend"])

    def test_zero_presented_frames_remain_blocked(self):
        self.engine("hp2_game_rust", presented=0)
        code, report = self.run_smoke()
        self.assertEqual(code, 2, report)
        self.assertEqual(report["reason_code"], "renderer.zero_frames_presented")

    def test_explicit_executable_overrides_default(self):
        self.engine("hp2_game_rust", status=1)
        binary = self.engine("explicit engine")
        code, report = self.run_smoke("--engine-bin", str(binary))
        self.assertEqual(code, 0, report)
        self.assertEqual(report["command"][0], str(binary))

    def test_obsolete_filename_does_not_qualify_current_product(self):
        self.engine("hp2_game")
        code, report = self.run_smoke()
        self.assertEqual(code, 2, report)
        self.assertEqual(report["reason_code"], "renderer.binary_missing")

    def test_missing_tally_remains_blocked(self):
        self.engine("hp2_game_rust", tally=False)
        code, report = self.run_smoke()
        self.assertEqual(code, 2, report)
        self.assertEqual(report["reason_code"], "renderer.no_frame_tally")

    def test_nonzero_exit_remains_failure(self):
        self.engine("hp2_game_rust", status=1)
        code, report = self.run_smoke()
        self.assertEqual(code, 1, report)
        self.assertEqual(report["status"], "fail")


if __name__ == "__main__":
    unittest.main(verbosity=2)
