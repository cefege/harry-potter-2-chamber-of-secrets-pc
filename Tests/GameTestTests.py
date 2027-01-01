#!/usr/bin/env python3
"""Contract tests for Build/game_test.py without opening the HP2 application."""

from __future__ import annotations

import hashlib
import struct
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
from unittest.mock import patch
import unittest

REPOSITORY_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPOSITORY_ROOT / "Build"))
import game_test  # noqa: E402
from oracle_test_support import mocked_native_preflight
import package79_reference  # noqa: E402
import smoke_maps  # noqa: E402


class GameTestContracts(unittest.TestCase):
    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory(prefix="hp2-game-test-contract-")
        self.root = Path(self.temporary.name)
        self.data_root = self.root / "Unreal"
        (self.data_root / "System").mkdir(parents=True)
        (self.data_root / "System" / "Default.ini").write_text(
            "[Core.System]\n[Engine.Engine]\nGameRenderDevice=D3D11Drv.D3D11RenderDevice\n"
            "WindowedRenderDevice=D3D11Drv.D3D11RenderDevice\nRenderDevice=D3D11Drv.D3D11RenderDevice\n"
        )

    def tearDown(self) -> None:
        self.temporary.cleanup()

    def _map(self, relative: str) -> Path:
        path = self.data_root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b"map")
        return path

    @staticmethod
    def _package_map(names: tuple[str, ...] = ()) -> bytes:
        name_table = b"".join(
            package79_reference.encode_compact_index(len(encoded) + 1)
            + encoded + b"\0" + struct.pack("<I", 0)
            for encoded in (name.encode("ascii") for name in names)
        )
        names_end = 64 + len(name_table)
        summary = struct.pack(
            "<IIIiiiiii4Ii2i",
            package79_reference.PACKAGE_TAG,
            package79_reference.PACKAGE_VERSION,
            0,
            len(names),
            64,
            0,
            names_end,
            0,
            names_end,
            0, 0, 0, 0,
            1,
            0,
            len(names),
        )
        return summary + name_table

    @staticmethod
    def _observed_fidelity_state(actors: list[dict[str, object]]) -> dict[str, object]:
        return {
            field: {
                "value": actors if field == "actors" else f"{field}-value",
                "availability": {"status": "observed"},
            }
            for field, _owner in game_test.FIDELITY_FIELDS
        }

    @staticmethod
    def _successful_process(log_path: Path | None = None) -> dict[str, object]:
        if log_path is not None:
            log_path.write_text(
                "<HP2_VERIFY> input=isolated\n"
                f"<HP2_VERIFY> audio={'loopback' if log_path.parent.name == 'cpp' else 'rust-mixer'} rate=44100 channels=2 format=short\n"
                "<HP2_VERIFY> visuals=tick\n"
            )
        return {
            "passed": True,
            "resources": {
                "script_deferred": 0,
                "script_deferral_reasons": {},
                "script_deferral_subjects": {},
            },
        }

    @unittest.skipIf(sys.platform == "win32", "os.uname is POSIX-only; Windows PE rules: HarnessProcessTests.py")
    def test_elf_images_must_match_the_supported_linux_host(self) -> None:
        executable = self.root / "game.elf"
        header = bytearray(64)
        header[:7] = b"\x7fELF\x02\x01\x01"
        for machine, native, foreign in (("aarch64", 0xB7, 0x3E), ("x86_64", 0x3E, 0xB7)):
            with (
                self.subTest(machine=machine),
                patch.object(game_test.sys, "platform", "linux"),
                patch.object(
                    game_test.os, "uname",
                    return_value=os.uname_result(("Linux", "test", "0", "0", machine)),
                ),
            ):
                struct.pack_into("<H", header, 18, native)
                executable.write_bytes(header)
                game_test._validate_native_executable(executable)
                struct.pack_into("<H", header, 18, foreign)
                executable.write_bytes(header)
                with self.assertRaises(game_test.GameTestError):
                    game_test._validate_native_executable(executable)

    def test_maps_are_bytewise_sorted_and_tokens_are_derived(self) -> None:
        self._map("Maps/zeta.unr")
        self._map("Maps/Alpha.unr")
        self._map("Other/level.UNR")
        (self.data_root / "Maps" / "ignored.txt").write_text("not a map")

        self.assertEqual(
            game_test.list_maps(self.data_root),
            [
                {"map": "Maps/Alpha.unr", "map_token": "..\\Maps\\Alpha.unr"},
                {"map": "Maps/zeta.unr", "map_token": "..\\Maps\\zeta.unr"},
                {"map": "Other/level.UNR", "map_token": "..\\Other\\level.UNR"},
            ],
        )
        selected_path, token = game_test._resolve_map(self.data_root, "Maps/Alpha.unr")
        self.assertEqual(selected_path, self.data_root / "Maps" / "Alpha.unr")
        self.assertEqual(token, "..\\Maps\\Alpha.unr")
        with self.assertRaisesRegex(game_test.GameTestError, "exact listed map"):
            game_test._resolve_map(self.data_root, "maps/Alpha.unr")

    def test_symlinked_maps_are_rejected(self) -> None:
        target = self._map("Maps/target.unr")
        (self.data_root / "Maps" / "linked.unr").symlink_to(target)
        with self.assertRaisesRegex(game_test.GameTestError, "refusing symlinked map"):
            game_test.list_maps(self.data_root)

    def test_maps_cli_emits_only_versioned_json(self) -> None:
        self._map("Maps/Entryhall_hub.unr")
        completed = subprocess.run(
            [sys.executable, str(REPOSITORY_ROOT / "Build" / "game_test.py"), "maps", "--data-root", str(self.data_root)],
            check=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        self.assertEqual(
            json.loads(completed.stdout),
            {"version": 1, "maps": [{"map": "Maps/Entryhall_hub.unr", "map_token": "..\\Maps\\Entryhall_hub.unr"}]},
        )
        self.assertEqual(completed.stderr, "")

    def test_validation_rejects_invalid_inputs_before_spawn(self) -> None:
        with self.assertRaisesRegex(game_test.GameTestError, "System/Default.ini"):
            game_test.list_maps(self.root)
        self._map("Maps/Entryhall_hub.unr")
        for retired in ("metal", "xopengl", "vulkan"):
            with self.assertRaisesRegex(game_test.GameTestError, "unsupported renderer"):
                game_test.build_launch_command(Path("app"), self.data_root, "..\\Maps\\Entryhall_hub.unr", retired, 1)
        with self.assertRaisesRegex(game_test.GameTestError, "positive integer"):
            game_test.build_launch_command(
                Path("app"), self.data_root, "..\\Maps\\Entryhall_hub.unr", "wgpu", 0,
                ini_file=Path("/artifacts/wgpu-engine.ini"),
            )
        with self.assertRaisesRegex(game_test.GameTestError, "positive finite"):
            game_test.run_command([sys.executable, "-c", "raise SystemExit(0)"], repo_root=self.root, timeout_seconds=float("inf"), log_path=self.root / "never.log")

    def test_launch_command_preserves_sound_by_default(self) -> None:
        ini_file = Path("/artifacts/wgpu-engine.ini")
        application = self.root / "application"
        command = game_test.build_launch_command(
            application, self.data_root, "..\\Maps\\Entryhall_hub.unr", "wgpu", 42,
            ini_file=ini_file,
        )
        self.assertEqual(
            command,
            [
                str(application), f"-datadir={self.data_root}", "..\\Maps\\Entryhall_hub.unr",
                "-wgpu", "-NOFRONTEND", "-window", "-testticks=42", "-log", f"-INI={ini_file}",
            ],
        )
        self.assertNotIn("-nosound", command)
        self.assertIn(
            "-nosound",
            game_test.build_launch_command(
                application, self.data_root, "..\\Maps\\Entryhall_hub.unr", "wgpu", 1,
                no_sound=True, ini_file=ini_file,
            ),
        )

    def test_build_launch_command_wgpu_requires_device_ini(self) -> None:
        with self.assertRaisesRegex(game_test.GameTestError, "needs an Engine.ini"):
            game_test.build_launch_command(
                Path("/application"), self.data_root, "..\\Maps\\Entryhall_hub.unr", "wgpu", 42
            )
        ini_file = Path("/artifacts/wgpu-engine.ini")
        command = game_test.build_launch_command(
            Path("/application"), self.data_root, "..\\Maps\\Entryhall_hub.unr", "wgpu", 42,
            ini_file=ini_file,
        )
        self.assertIn(f"-INI={ini_file}", command)
        with self.assertRaisesRegex(game_test.GameTestError, "unsupported renderer"):
            game_test.build_launch_command(Path("app"), self.data_root, "..\\Maps\\Entryhall_hub.unr", "metal", 1)

    def test_render_device_engine_ini_selects_wgpu_and_rejects_ambiguous_keys(self) -> None:
        destination = self.root / "wgpu-engine.ini"
        game_test.render_device_engine_ini(self.data_root, destination, "wgpu")
        text = destination.read_text(encoding="utf-8")
        for key in ("GameRenderDevice", "WindowedRenderDevice", "RenderDevice"):
            self.assertIn(f"{key}=WgpuDrv.WgpuRenderDevice", text)
        with self.assertRaisesRegex(game_test.GameTestError, "unsupported renderer"):
            game_test.render_device_engine_ini(self.data_root, self.root / "x.ini", "xopengl")
        default_path = self.data_root / "System" / "Default.ini"
        default_path.write_text(
            "[Engine.Engine]\nGameRenderDevice=A\nWindowedRenderDevice=A\nRenderDevice=A\nRenderDevice=B\n",
            encoding="utf-8",
        )
        with self.assertRaisesRegex(game_test.GameTestError, "expected exactly one RenderDevice"):
            game_test.render_device_engine_ini(self.data_root, self.root / "y.ini", "wgpu")

    def test_replay_launch_command_replaces_map_with_replay_source(self) -> None:
        command = game_test.build_launch_command(
            Path("/application"), self.data_root, None, "wgpu", 42,
            replay_stem="privet_rng", ini_file=Path("/artifacts/wgpu-engine.ini"),
        )
        self.assertEqual(command[2], "-REPLAY=privet_rng")
        self.assertNotIn("..\\Maps\\PrivetDr.unr", command)
        self.assertNotIn("--fixed-dt=0.02", command)

    def test_replay_fixture_metadata_and_home_staging_are_retained(self) -> None:
        fixture = self.root / "privet_rng.txt"
        fixture_bytes = b"tick 0.125\nidle 3\n"
        fixture.write_bytes(fixture_bytes)
        artifact_root = self.root / "paired-artifacts"

        replay = game_test._compile_replay_scenario(
            fixture, "..\\Maps\\PrivetDr.unr", artifact_root, self.root,
        )
        user_directory = game_test._stage_replay_home(self.root / "cpp-home", self.data_root, replay)
        metadata = json.loads((artifact_root / "replay" / "metadata.json").read_text())

        self.assertEqual(replay.frame_count, 4)
        self.assertEqual(replay.tick_delta, 0.125)
        self.assertEqual(metadata["url"], "..\\Maps\\PrivetDr.unr")
        self.assertEqual(metadata["fixture"]["sha256"], hashlib.sha256(fixture_bytes).hexdigest())
        self.assertEqual(metadata["compiled"]["sha256"], hashlib.sha256(replay.replay_bytes).hexdigest())
        self.assertEqual((artifact_root / "replay" / "privet_rng.rep").read_bytes(), replay.replay_bytes)
        self.assertEqual((user_directory / "privet_rng.rep").read_bytes(), replay.replay_bytes)

    def test_replay_scenario_rejects_event_first_fixture_before_staging(self) -> None:
        fixture = self.root / "event_first.txt"
        artifact_root = self.root / "artifacts"
        fixture.write_text("tick 0.05\npress K\n")

        with self.assertRaisesRegex(game_test.GameTestError, "begin with an empty frame"):
            game_test._compile_replay_scenario(
                fixture, "..\\Maps\\PrivetDr.unr", artifact_root, self.root,
            )

        self.assertFalse((artifact_root / "replay").exists())

    def test_replay_staging_uses_run_commands_actual_generated_home(self) -> None:
        fixture = self.root / "privet_rng.txt"
        fixture.write_text("tick 0.05\nidle 1\n")
        replay = game_test._compile_replay_scenario(
            fixture, "..\\Maps\\PrivetDr.unr", self.root / "artifacts", self.root,
        )
        staged_directories: list[Path] = []

        def prepare_home(home: Path) -> None:
            staged_directories.append(game_test._stage_replay_home(home, self.data_root, replay))

        replay_relative_path = (
            (game_test._REPLAY_USER_DIRECTORY / "privet_rng.rep").as_posix()
        )
        result = game_test.run_command(
            [
                sys.executable,
                "-c",
                (
                    "import os, pathlib, sys; "
                    f"path = pathlib.Path(os.environ['HOME']) / {replay_relative_path!r}; "
                    "raise SystemExit(0 if path.is_file() else 1)"
                ),
            ],
            repo_root=self.root,
            timeout_seconds=5.0,
            log_path=self.root / "cpp" / "stdout-stderr.log",
            home_parent=self.root / "cpp",
            prepare_home=prepare_home,
        )

        self.assertTrue(result["passed"])
        self.assertEqual(staged_directories[0].parents[4], self.root / "cpp")
        self.assertEqual((staged_directories[0] / "privet_rng.rep").read_bytes(), replay.replay_bytes)

    def test_paired_replay_requires_complete_matching_consumption(self) -> None:
        fixture = self.root / "privet_rng.txt"
        fixture.write_text("tick 0.05\nidle 1\n")
        replay = game_test._compile_replay_scenario(
            fixture, "..\\Maps\\PrivetDr.unr", self.root / "artifacts", self.root,
        )
        bits = struct.unpack("<I", struct.pack("<f", replay.tick_delta))[0]
        log_path = self.root / "rust.log"
        for url, frames, tick_bits, seed in (
            (replay.url, replay.frame_count - 1, bits, 1),
            ("Wrong.unr", replay.frame_count, bits, 1),
            (replay.url, replay.frame_count, bits + 1, 1),
            (replay.url, replay.frame_count, bits, 2),
        ):
            with self.subTest(url=url, frames=frames, tick_bits=tick_bits, seed=seed):
                log_path.write_text(
                    f"<HP2_REPLAY> url={url} frames={frames} "
                    f"first_tick_bits={tick_bits:08x} seed={seed} status=consumed\n"
                )
                result: dict[str, object] = {"passed": True, "replay": {}}
                game_test._apply_rust_replay_marker(result, log_path, replay)
                self.assertFalse(result["passed"])
                self.assertEqual(result["replay"]["rust_capability"]["status"], "invalid")
        log_path.write_text("engine initialized\n")
        result = {"passed": True, "replay": {}}
        game_test._apply_rust_replay_marker(result, log_path, replay)
        self.assertFalse(result["passed"])
        self.assertEqual(result["replay"]["rust_capability"]["status"], "missing")

    @mocked_native_preflight
    def test_paired_side_rejects_missing_or_nonzero_script_deferrals(self) -> None:
        checkpoint_manifest = self.root / "checkpoints.json"
        checkpoint_manifest.write_text("{}")

        def run_with(resources: dict[str, object]) -> dict[str, object]:
            with patch.object(
                game_test,
                "run_command",
                return_value={"passed": True, "resources": resources},
            ):
                result, _, _ = game_test._run_fidelity_side(
                    name="cpp",
                    executable=self.root / "cpp",
                    data_root=self.data_root,
                    selected_map="Maps/Test.unr",
                    map_token="..\\Maps\\Test.unr",
                    renderer="wgpu",
                    ticks=1,
                    fixed_dt=0.02,
                    input_script=None,
                    replay=None,
                    timeout_seconds=1.0,
                    artifact_root=self.root / "artifacts",
                    checkpoint_manifest=checkpoint_manifest,
                    start_gate=threading.Barrier(1),
                    rng_trace_path=None,
                    shadow_update_trace_path=None,
                )
            return result

        missing = run_with({})
        self.assertFalse(missing["passed"])
        self.assertEqual(
            missing["script_deferral_violation"],
            "script_deferred marker missing",
        )
        deferred = run_with({
            "script_deferred": 2,
            "script_deferral_reasons": {"native.body_deferred": 2},
            "script_deferral_subjects": {"Engine.Actor.Foo": 2},
        })
        self.assertFalse(deferred["passed"])
        self.assertEqual(deferred["script_deferral_violation"], "script_deferred=2")

    def test_supervised_command_captures_output_to_log(self) -> None:
        log_path = self.root / "logs" / "child.log"
        command = [sys.executable, "-c", "print('controlled child output')"]
        result = game_test.run_command(command, repo_root=self.root, timeout_seconds=5.0, log_path=log_path)
        self.assertTrue(result["passed"])
        self.assertEqual(result["command"], command)
        self.assertEqual(log_path.read_text(), "controlled child output\n")
        self.assertEqual(result["captured_output_bytes"], len(log_path.read_bytes()))
        self.assertNotIn("isolated_home", result)

    def test_timeout_kills_the_complete_process_group(self) -> None:
        child_pid_path = self.root / "worker.pid"
        log_path = self.root / "timeout.log"
        code = (
            "import pathlib, subprocess, sys, time; "
            "worker = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)']); "
            f"pathlib.Path({str(child_pid_path)!r}).write_text(str(worker.pid)); "
            "time.sleep(60)"
        )
        result = game_test.run_command(
            [sys.executable, "-c", code], repo_root=self.root, timeout_seconds=0.2, log_path=log_path
        )
        self.assertTrue(result["timed_out"])
        self.assertFalse(result["passed"])
        self.assertIn(result["process_group_cleanup"], ("sigterm", "sigkill"))
        worker_pid = int(child_pid_path.read_text())
        deadline = time.monotonic() + 2.0
        while True:
            if sys.platform == "win32":
                # os.kill(pid, 0) would terminate the worker on Windows; ask the OS instead.
                if not game_test.hp2_proc._win32().process_alive(worker_pid):
                    break
            else:
                try:
                    os.kill(worker_pid, 0)
                except ProcessLookupError:
                    break
            if time.monotonic() >= deadline:
                self.fail("timed-out child process group left its worker alive")
            time.sleep(0.05)

    def test_localization_rows_follow_native_case_duplicate_and_contiguous_rules(self) -> None:
        rows = game_test._ini_localize_rows(
            b"[ThReAd_0]\r\n"
            b"line_0=\"Talk hello\"\r\n"
            b"LINE_0=Sleep 1\r\n"
            b"line_1=Walk to marker\r\n"
            b"line_3=Talk unreachable\r\n",
            0,
        )
        self.assertEqual(rows, [(0, "Talk hello"), (1, "Walk to marker")])
        self.assertEqual(
            game_test._ini_localize_rows(
                b"\xff\xfe" + "[THREAD_19]\nline_0=Talk fin\x00".encode("utf-16le"),
                19,
            ),
            [(0, "Talk fin")],
        )

    def test_localization_rejects_runtime_thread_array_overflow(self) -> None:
        source = b"[Thread_0]\n" + b"".join(
            f"line_{index}=Sleep {index}\n".encode("ascii") for index in range(4096)
        )
        self.assertEqual(game_test._ini_localize_rows(source, 0)[-1], (4095, "Sleep 4095"))
        with self.assertRaisesRegex(game_test.GameTestError, r"lineArray\[4096\]"):
            game_test._ini_localize_rows(source + b"line_4096=Sleep 4096\n", 0)

    def test_inline_cursor_uses_cr_and_native_character_advance(self) -> None:
        script = "Sleep 1\r\nTalk two\rSleep 3\nTalk final"
        # Native advances by two at a bare CR too, skipping the following S.
        self.assertEqual(
            list(game_test._inline_cutscript_lines(script)),
            [(0, "Sleep 1"), (9, "Talk two"), (19, "leep 3\nTalk final")],
        )
        self.assertTrue(game_test._selected_cutscript_command("Talk hello"))
        self.assertTrue(game_test._selected_cutscript_command("Actor FlyTo marker Time=2"))
        self.assertFalse(game_test._selected_cutscript_command("Set foo 1"))

    def test_tick_checkpoint_provenance_is_map_bound(self) -> None:
        map_path = self._map("Maps/Entry.unr")
        map_bytes = b"valid selected map identity"
        map_path.write_bytes(map_bytes)
        rows = game_test._tick_checkpoints(map_path, self.data_root, 5)
        self.assertEqual([row["tick"] for row in rows], [1, 2, 5])
        self.assertTrue(all(
            row["source_line"]["sha256"] == hashlib.sha256(map_bytes).hexdigest()
            and row["source_line"]["path"] == "Maps/Entry.unr"
            for row in rows
        ))

    def test_missing_localization_reference_is_not_treated_as_absence(self) -> None:
        (self.data_root / "System" / "CUTSCENES").mkdir()
        with self.assertRaisesRegex(game_test.GameTestError, "cutscript_disk_unresolved"):
            game_test._localization_file(self.data_root, "Required.int")

    def test_paired_comparison_rejects_missing_telemetry(self) -> None:
        checkpoint = {
            "source_line": {
                "kind": "disk", "path": "System/CUTSCENES/example.int", "line": 12,
                "thread": "Thread0", "text": "Sleep 1",
            },
        }
        result = game_test._compare_checkpoint(
            checkpoint, None, None,
            {"code": "fidelity.telemetry_absent"},
            {"code": "fidelity.telemetry_absent"},
        )

        self.assertEqual(result["status"], "diverged")
        self.assertEqual(result["divergence"]["owner"], "render")
        self.assertIsNone(result["divergence"]["cpp"])
    def test_paired_comparison_requires_every_explicit_observation(self) -> None:
        checkpoint = {
            "source_line": {
                "kind": "disk", "path": "System/CUTSCENES/example.int", "line": 12,
                "thread": "Thread0", "text": "Sleep 1",
            },
        }
        state = {
            field: {
                "value": None if field == "camera" else f"{field}-value",
                "availability": (
                    {"status": "known_null", "code": "camera.released"}
                    if field == "camera"
                    else {"status": "observed"}
                ),
            }
            for field, _owner in game_test.FIDELITY_FIELDS
        }
        self.assertEqual(
            game_test._compare_checkpoint(checkpoint, state, state, None, None)["status"],
            "match",
        )

        missing_frame_hash = dict(state)
        del missing_frame_hash["frame_hash"]
        result = game_test._compare_checkpoint(
            checkpoint, state, missing_frame_hash, None, None
        )

        self.assertEqual(result["status"], "diverged")
        self.assertEqual(result["divergence"]["field"], "frame_hash")
        self.assertEqual(
            result["divergence"]["diagnostic"]["rust"]["code"],
            "fidelity.field_missing",
        )

    def test_paired_comparison_requires_matching_runtime_locator(self) -> None:
        checkpoint = {
            "source_line": {"kind": "disk", "path": "System/CUTSCENES/test.int", "line": 4},
            "runtime_locator": {
                "kind": "disk", "actor": "Map.CutScene0",
                "path": "System/CUTSCENES/test.int", "thread_slot": 2, "line_index": 9,
            },
        }
        result = game_test._compare_checkpoint(checkpoint, {}, {}, None, None)

        self.assertEqual(result["status"], "diverged")
        self.assertEqual(result["divergence"]["field"], "cutscene")
        self.assertEqual(
            result["divergence"]["diagnostic"]["cpp"]["code"],
            "fidelity.runtime_locator_missing",
        )

    def test_paired_comparison_allows_only_proven_shared_blocked_data(self) -> None:
        checkpoint = {"source_line": {"path": "CutScenes/test.txt", "line": 1}}
        availability = {
            "status": "blocked_data",
            "code": "asset.absent",
            "asset": "Music/Missing.ogg",
            "profile": "data-prototype",
            "proof": "C++ and Rust both reported package lookup failure",
        }
        state = {
            field: {"value": None, "availability": availability}
            for field, _owner in game_test.FIDELITY_FIELDS
        }

        result = game_test._compare_checkpoint(checkpoint, state, state, None, None)

        self.assertEqual(result["status"], "blocked_data")
        self.assertIsNone(result["divergence"])

    def test_paired_comparison_matches_equal_observed_values(self) -> None:
        checkpoint = {
            "source_line": {"kind": "disk", "path": "System/CUTSCENES/test.int", "line": 1},
            "runtime_locator": {
                "kind": "disk", "actor": "Map.CutScene0",
                "path": "System/CUTSCENES/test.int", "thread_slot": 0, "line_index": 3,
            },
        }
        state = {
            "runtime_locator": checkpoint["runtime_locator"],
            **{
                field: {
                    "value": {"field": field},
                    "availability": {"status": "observed"},
                }
                for field, _owner in game_test.FIDELITY_FIELDS
            },
        }
        self.assertEqual(
            game_test._compare_checkpoint(checkpoint, state, state, None, None)["status"],
            "match",
        )

    def test_paired_comparison_rejects_availability_and_locator_mismatches(self) -> None:
        checkpoint = {
            "source_line": {"kind": "disk", "path": "System/CUTSCENES/test.int", "line": 1},
            "runtime_locator": {
                "kind": "disk", "actor": "Map.CutScene0",
                "path": "System/CUTSCENES/test.int", "thread_slot": 0, "line_index": 3,
            },
        }
        observed = {
            "runtime_locator": checkpoint["runtime_locator"],
            **{
                field: {
                    "value": field,
                    "availability": {"status": "observed"},
                }
                for field, _owner in game_test.FIDELITY_FIELDS
            },
        }
        unavailable = dict(observed)
        unavailable["audio"] = {
            "value": None,
            "availability": {
                "status": "unobserved",
                "code": "fidelity.audio_not_captured",
            },
        }
        result = game_test._compare_checkpoint(checkpoint, observed, unavailable, None, None)
        self.assertEqual(result["status"], "diverged")
        self.assertEqual(result["divergence"]["field"], "audio")

        wrong_locator = dict(observed)
        wrong_locator["runtime_locator"] = {
            **checkpoint["runtime_locator"],
            "line_index": 4,
        }
        result = game_test._compare_checkpoint(checkpoint, observed, wrong_locator, None, None)
        self.assertEqual(result["status"], "diverged")
        self.assertEqual(result["divergence"]["field"], "cutscene")
    def test_runtime_locator_actor_identity_uses_fname_case_folding(self) -> None:
        expected = {
            "kind": "disk", "actor": "Maps.Test.CutScene0",
            "path": "System/CUTSCENES/test.int", "thread_slot": 0, "line_index": 3,
        }
        actual = {**expected, "actor": "maps.test.cutscene0"}
        self.assertTrue(game_test._runtime_locators_equal(expected, actual))
        self.assertFalse(game_test._runtime_locators_equal(
            expected, {**actual, "actor": "maps.test.cutscene1"},
        ))

    def test_script_deferral_telemetry_is_decoded_and_gates_launched_maps(self) -> None:
        resources = game_test._resource_markers(
            b"<HP2_RES> script_deferred=0\n"
            b"<HP2_RES> script_deferral_reasons=none\n"
            b"<HP2_RES> script_deferral_subjects=none\n"
        )
        self.assertEqual(
            resources,
            {
                "script_deferred": 0,
                "script_deferral_reasons": {},
                "script_deferral_subjects": {},
            },
        )
        record: dict[str, object] = {
            "resources": resources,
            "verification_mode": "game_launch",
            "duration_seconds": 1.0,
            "passed": True,
        }
        smoke_maps._apply_budget_contract(
            record,
            max_frame_ms=None,
            max_map_seconds=None,
            frame_samples_ms=[],
        )
        self.assertTrue(record["passed"])
        self.assertIsNone(record["script_deferral_violation"])
        self.assertEqual(
            game_test._script_deferral_violation({}),
            "script_deferred marker missing",
        )


        record["resources"] = game_test._resource_markers(
            b"<HP2_RES> script_deferred=2\n"
            b"<HP2_RES> script_deferral_reasons=2:native.body_deferred\n"
            b"<HP2_RES> script_deferral_subjects="
            b"2:slot%3D0x002A%20Engine.Actor.Foo\n"
        )
        record["passed"] = True
        smoke_maps._apply_budget_contract(
            record,
            max_frame_ms=None,
            max_map_seconds=None,
            frame_samples_ms=[],
        )
        self.assertFalse(record["passed"])
        self.assertEqual(record["reason_code"], "script.deferred")
        self.assertEqual(record["resources"]["script_deferral_reasons"], {"native.body_deferred": 2})
        self.assertEqual(
            record["resources"]["script_deferral_subjects"],
            {"slot=0x002A Engine.Actor.Foo": 2},
        )

    def test_structural_map_deferral_telemetry_stays_null(self) -> None:
        record: dict[str, object] = {
            "resources": {},
            "verification_mode": "package_structure",
            "duration_seconds": 0.0,
            "passed": True,
        }
        smoke_maps._apply_budget_contract(
            record,
            max_frame_ms=None,
            max_map_seconds=None,
            frame_samples_ms=[],
        )
        self.assertTrue(record["passed"])
        self.assertIsNone(record["script_deferral_violation"])
        self.assertEqual(
            {
                key: record["resources"][key]
                for key in (
                    "script_deferred",
                    "script_deferral_reasons",
                    "script_deferral_subjects",
                )
            },
            {
                "script_deferred": None,
                "script_deferral_reasons": None,
                "script_deferral_subjects": None,
            },
        )


    def test_rng_trace_artifacts_are_side_specific_and_require_attributed_v2_samples(self) -> None:
        trace_dir = self.root / "rng-traces"
        trace_dir.mkdir()
        stale = trace_dir / "cpp-rng-trace.json"
        stale.write_text('{"stale": true}')
        paths = game_test._prepare_rng_trace_paths(trace_dir)
        self.assertEqual(set(paths), {"cpp", "rust"})
        self.assertNotEqual(paths["cpp"], paths["rust"])
        self.assertFalse(stale.exists())

        document = {
            "version": 2,
            "enabled": True,
            "rand_max": 2_147_483_647,
            "seed": 1,
            "start_reason": "replay",
            "capture_available": True,
            "limit": 16_384,
            "count": 1,
            "call_count": 1,
            "truncated": False,
            "outputs": [{"ordinal": 0, "raw": 42}],
            "tick_boundaries": [{"index": 0, "phase": "startup"}],
            "samples": [{
                "ordinal": 0,
                "raw": 42,
                "tick": {"index": 0, "phase": "startup"},
                "consumer": {
                    "kind": "native",
                    "actor": "Maps.PrivetDr.GFemRav2_0",
                    "class": "HGame.GFemRav2",
                    "function": "HGame.GFemRav2.Tick",
                    "native": "engine.Rand",
                    "native_slot": 17,
                    "callsite_offset": 92,
                },
                "outer_consumer": {
                    "kind": "function",
                    "actor": "Maps.PrivetDr.Ron0",
                    "class": "HGame.HPawn",
                    "function": "Engine.Actor.PreBeginPlay",
                    "native": None,
                    "native_slot": None,
                    "callsite_offset": None,
                },
            }],
        }
        paths["rust"].write_text(json.dumps(document))
        observation = game_test._rng_trace_observation(paths["rust"], self.root)
        self.assertEqual(observation["status"], "valid")
        self.assertEqual(observation["metadata"]["seed"], 1)
        self.assertNotIn("requested_seed", observation["metadata"])
        self.assertEqual(observation["sample_count"], 1)
        diagnostic = json.loads(json.dumps(document))
        diagnostic["seed"] = 42
        diagnostic["requested_seed"] = 42
        diagnostic["start_reason"] = "diagnostic"
        self.assertIsNone(game_test._validate_rng_trace(diagnostic))
        diagnostic["requested_seed"] = True
        self.assertEqual(
            game_test._validate_rng_trace(diagnostic)["code"],
            "rng_trace.start_metadata_invalid",
        )
        diagnostic["requested_seed"] = 42
        diagnostic["start_reason"] = "replay"
        self.assertEqual(
            game_test._validate_rng_trace(diagnostic)["code"],
            "rng_trace.start_metadata_invalid",
        )
        diagnostic["start_reason"] = "unknown"
        self.assertEqual(
            game_test._validate_rng_trace(diagnostic)["code"],
            "rng_trace.start_metadata_invalid",
        )
        nested_consumer = json.loads(json.dumps(document))
        nested_sample = nested_consumer["samples"][0]
        nested_sample["tick"]["consumer"] = nested_sample.pop("consumer")
        self.assertEqual(
            game_test._validate_rng_trace(nested_consumer),
            {
                "code": "rng_trace.sample_schema_invalid",
                "detail": "sample 0 must contain ordinal, raw, tick, consumer, and outer_consumer",
            },
        )


        missing = game_test._rng_trace_observation(paths["cpp"], self.root)
        self.assertEqual(missing["status"], "missing")
        self.assertEqual(missing["diagnostic"]["code"], "rng_trace.artifact_missing")

    def test_shadow_update_trace_artifacts_are_side_specific_and_diagnose_missing_or_invalid(self) -> None:
        trace_dir = self.root / "shadow-update-traces"
        trace_dir.mkdir()
        stale = trace_dir / "cpp-shadow-update-trace.json"
        stale.write_text('{"stale": true}')
        paths = game_test._prepare_shadow_update_trace_paths(trace_dir)

        self.assertEqual(
            paths,
            {
                "cpp": trace_dir / "cpp-shadow-update-trace.json",
                "rust": trace_dir / "rust-shadow-update-trace.json",
            },
        )
        self.assertFalse(stale.exists())
        missing = game_test._shadow_update_trace_observation(paths["cpp"], self.root)
        self.assertEqual(missing["status"], "missing")
        self.assertEqual(
            missing["diagnostic"]["code"],
            "shadow_update_trace.artifact_missing",
        )

        paths["rust"].write_text(json.dumps({
            "version": 1,
            "enabled": True,
            "limit": 4,
            "count": 0,
            "truncated": False,
            "events": [],
        }))
        valid = game_test._shadow_update_trace_observation(paths["rust"], self.root)
        self.assertEqual(valid["status"], "valid")
        self.assertEqual(valid["event_count"], 0)

        paths["rust"].write_text('{"version": 1}')
        invalid = game_test._shadow_update_trace_observation(paths["rust"], self.root)
        self.assertEqual(invalid["status"], "invalid")
        self.assertEqual(
            invalid["diagnostic"]["code"],
            "shadow_update_trace.artifact_invalid",
        )

    @mocked_native_preflight
    def test_shadow_update_trace_env_is_side_specific_and_missing_trace_fails_leg(self) -> None:
        paths = game_test._prepare_shadow_update_trace_paths(
            self.root / "shadow-update-traces",
        )
        checkpoint_manifest = self.root / "checkpoints.json"
        checkpoint_manifest.write_text("{}")
        published = {
            "version": 1,
            "enabled": True,
            "limit": 4,
            "count": 0,
            "truncated": False,
            "events": [],
        }

        def fake_run_command(*_args: object, **kwargs: object) -> dict[str, object]:
            environment = kwargs["extra_env"]
            assert isinstance(environment, dict)
            path = Path(environment["HP2_SHADOW_UPDATE_TRACE"])
            if path == paths["cpp"]:
                path.write_text(json.dumps(published))
            return self._successful_process(Path(str(kwargs["log_path"])))

        with patch.object(game_test, "run_command", side_effect=fake_run_command):
            cpp_run, _, _ = game_test._run_fidelity_side(
                name="cpp",
                executable=self.root / "cpp",
                data_root=self.data_root,
                selected_map="Maps/Test.unr",
                map_token="..\\Maps\\Test.unr",
                renderer="wgpu",
                ticks=1,
                fixed_dt=0.02,
                input_script=None,
                replay=None,
                timeout_seconds=1.0,
                artifact_root=self.root / "artifacts",
                checkpoint_manifest=checkpoint_manifest,
                start_gate=threading.Barrier(1),
                rng_trace_path=None,
                shadow_update_trace_path=paths["cpp"],
                actor_slot_dump_path=None,
            )
            rust_run, _, _ = game_test._run_fidelity_side(
                name="rust",
                executable=self.root / "rust",
                data_root=self.data_root,
                selected_map="Maps/Test.unr",
                map_token="..\\Maps\\Test.unr",
                renderer="wgpu",
                ticks=1,
                fixed_dt=0.02,
                input_script=None,
                replay=None,
                timeout_seconds=1.0,
                artifact_root=self.root / "artifacts",
                checkpoint_manifest=checkpoint_manifest,
                start_gate=threading.Barrier(1),
                rng_trace_path=None,
                shadow_update_trace_path=paths["rust"],
                actor_slot_dump_path=None,
            )

        self.assertTrue(cpp_run["passed"])
        self.assertEqual(cpp_run["shadow_update_trace"]["status"], "valid")
        self.assertFalse(rust_run["passed"])
        self.assertEqual(rust_run["shadow_update_trace"]["status"], "missing")


    def test_paired_cli_accepts_shadow_update_trace_directory(self) -> None:
        with patch.object(sys, "argv", [
            "game_test.py",
            "paired",
            "--app", "app",
            "--engine-bin", "engine",
            "--data-root", "data",
            "--map", "Maps/Test.unr",
            "--renderer", "wgpu",
            "--ticks", "1",
            "--fixed-dt", "0.02",
            "--checkpoints", "authored",
            "--output", "paired.json",
            "--shadow-update-trace-dir", "shadow-update-traces",
        ]):
            arguments = game_test._arguments()

        self.assertEqual(
            arguments.shadow_update_trace_dir,
            Path("shadow-update-traces"),
        )

    @mocked_native_preflight
    def test_paired_rng_trace_limit_cli_is_strict_and_requires_trace_directory(self) -> None:
        base = [
            "game_test.py", "paired", "--app", "app", "--engine-bin", "engine",
            "--data-root", "data", "--map", "Maps/Test.unr", "--renderer", "wgpu",
            "--ticks", "1", "--fixed-dt", "0.02", "--checkpoints", "authored",
            "--output", "paired.json", "--rng-trace-dir", "rng-traces",
        ]
        with patch.object(sys, "argv", [*base, "--rng-trace-limit", "262144"]):
            self.assertEqual(game_test._arguments().rng_trace_limit, 262_144)
        for limit in ("", "+1", "-1", "0x1", "0", "262145"):
            with self.subTest(limit=limit), patch.object(
                sys, "argv", [*base, "--rng-trace-limit", limit],
            ):
                with self.assertRaises(SystemExit):
                    game_test._arguments()

        self._map("Maps/Test.unr")
        app = self.root / "app"
        engine_bin = self.root / "engine-bin"
        app.write_bytes(b"app")
        engine_bin.write_bytes(b"engine")
        with self.assertRaisesRegex(
            game_test.GameTestError, "--rng-trace-limit requires --rng-trace-dir",
        ):
            game_test.run_paired_game(
                app=app, engine_bin=engine_bin, data_root=self.data_root,
                selected_map="Maps/Test.unr", renderer="wgpu", ticks=1,
                fixed_dt=0.02, timeout_seconds=1.0, output=self.root / "paired.json",
                rng_trace_limit=65_536,
            )


    @mocked_native_preflight
    def test_paired_rng_trace_limit_is_shared_and_opt_in(self) -> None:
        checkpoint_manifest = self.root / "checkpoints.json"
        checkpoint_manifest.write_text("{}")
        trace_paths = {
            "cpp": self.root / "cpp-rng-trace.json",
            "rust": self.root / "rust-rng-trace.json",
        }
        environments: list[dict[str, str]] = []

        def fake_run_command(*_args: object, **kwargs: object) -> dict[str, object]:
            environment = kwargs["extra_env"]
            assert isinstance(environment, dict)
            environments.append(environment)
            return self._successful_process()

        with patch.object(game_test, "run_command", side_effect=fake_run_command):
            for side in ("cpp", "rust"):
                game_test._run_fidelity_side(
                    name=side, executable=self.root / side, data_root=self.data_root,
                    selected_map="Maps/Test.unr", map_token="..\\Maps\\Test.unr",
                    renderer="wgpu", ticks=1, fixed_dt=0.02, input_script=None,
                    replay=None, timeout_seconds=1.0, artifact_root=self.root / "artifacts",
                    checkpoint_manifest=checkpoint_manifest, start_gate=threading.Barrier(1),
                    rng_trace_path=trace_paths[side], shadow_update_trace_path=None,
                    rng_trace_limit=65_536,
                )
            game_test._run_fidelity_side(
                name="cpp", executable=self.root / "cpp", data_root=self.data_root,
                selected_map="Maps/Test.unr", map_token="..\\Maps\\Test.unr",
                renderer="wgpu", ticks=1, fixed_dt=0.02, input_script=None,
                replay=None, timeout_seconds=1.0, artifact_root=self.root / "artifacts",
                checkpoint_manifest=checkpoint_manifest, start_gate=threading.Barrier(1),
                rng_trace_path=trace_paths["cpp"], shadow_update_trace_path=None,
            )

        self.assertEqual(
            [environment["HP2_RNG_TRACE_LIMIT"] for environment in environments[:2]],
            ["65536", "65536"],
        )
        self.assertNotIn("HP2_RNG_TRACE_LIMIT", environments[2])
        self.assertIn("HP2_RNG_TRACE", environments[2])


    @mocked_native_preflight
    def test_paired_rng_trace_limit_report_records_effective_request(self) -> None:
        self._map("Maps/Test.unr")
        app = self.root / "app"
        engine_bin = self.root / "engine-bin"
        app.write_bytes(b"app")
        engine_bin.write_bytes(b"engine")
        trace_dir = self.root / "rng-traces"
        trace_limits: list[object] = []

        def fake_side(
            **kwargs: object,
        ) -> tuple[dict[str, object], dict[str, dict[str, object]], None]:
            trace_limits.append(kwargs["rng_trace_limit"])
            path = kwargs["rng_trace_path"]
            assert isinstance(path, Path)
            return {
                "passed": True,
                "rng_trace": {"status": "valid", "path": str(path)},
            }, {}, None

        with (
            patch.object(game_test, "_bundle_executable", return_value=app),
            patch.object(game_test, "_validate_native_executable"),
            patch.object(game_test, "_source_checkpoints", return_value=[]),
            patch.object(game_test, "_profile_for_data_root", return_value="test"),
            patch.object(game_test, "_run_fidelity_side", side_effect=fake_side),
        ):
            result = game_test.run_paired_game(
                app=app, engine_bin=engine_bin, data_root=self.data_root,
                selected_map="Maps/Test.unr", renderer="wgpu", ticks=1,
                fixed_dt=0.02, timeout_seconds=1.0, output=self.root / "paired.json",
                rng_trace_dir=trace_dir, rng_trace_limit=65_536,
            )

        persisted = json.loads((self.root / "paired.json").read_text())
        self.assertEqual(trace_limits, [65_536, 65_536])
        self.assertEqual(result["rng_trace"]["requested_limit"], 65_536)
        self.assertEqual(persisted["rng_trace"]["requested_limit"], 65_536)


    def test_paired_seed_cli_is_strict_decimal(self) -> None:
        base = [
            "game_test.py", "paired", "--app", "app", "--engine-bin", "engine",
            "--data-root", "data", "--map", "Maps/Test.unr", "--renderer", "wgpu",
            "--ticks", "1", "--fixed-dt", "0.02", "--checkpoints", "authored",
            "--output", "paired.json",
        ]
        with patch.object(sys, "argv", [*base, "--rng-seed", "2147483647"]):
            self.assertEqual(game_test._arguments().rng_seed, 2_147_483_647)
        for seed in ("", "+1", "-1", "0x1", "2147483648"):
            with self.subTest(seed=seed), patch.object(sys, "argv", [*base, "--rng-seed", seed]):
                with self.assertRaises(SystemExit):
                    game_test._arguments()
        self.assertEqual(game_test._effective_rng_seed(0), 1)
        self.assertEqual(game_test._effective_rng_seed(game_test.RNG_SEED_MAX), 1)
        self.assertEqual(game_test._effective_rng_seed(42), 42)

    @mocked_native_preflight
    def test_paired_seed_uses_cpp_environment_and_rust_argument(self) -> None:
        checkpoint_manifest = self.root / "checkpoints.json"
        checkpoint_manifest.write_text("{}")
        launches: list[tuple[list[str], dict[str, str]]] = []

        def fake_run_command(command: list[str], **kwargs: object) -> dict[str, object]:
            environment = kwargs["extra_env"]
            assert isinstance(environment, dict)
            launches.append((command, environment))
            return self._successful_process()

        with patch.object(game_test, "run_command", side_effect=fake_run_command):
            cpp_run, _, _ = game_test._run_fidelity_side(
                name="cpp", executable=self.root / "cpp", data_root=self.data_root,
                selected_map="Maps/Test.unr", map_token="..\\Maps\\Test.unr",
                renderer="wgpu", ticks=1, fixed_dt=0.02, input_script=None,
                replay=None, timeout_seconds=1.0, artifact_root=self.root / "artifacts",
                checkpoint_manifest=checkpoint_manifest, start_gate=threading.Barrier(1),
                rng_trace_path=None, shadow_update_trace_path=None, rng_seed=42,
            )
            rust_run, _, _ = game_test._run_fidelity_side(
                name="rust", executable=self.root / "rust", data_root=self.data_root,
                selected_map="Maps/Test.unr", map_token="..\\Maps\\Test.unr",
                renderer="wgpu", ticks=1, fixed_dt=0.02, input_script=None,
                replay=None, timeout_seconds=1.0, artifact_root=self.root / "artifacts",
                checkpoint_manifest=checkpoint_manifest, start_gate=threading.Barrier(1),
                rng_trace_path=None, shadow_update_trace_path=None, rng_seed=42,
            )

        cpp_command, cpp_environment = launches[0]
        rust_command, rust_environment = launches[1]
        self.assertNotIn("--rng-seed=42", cpp_command)
        self.assertEqual(cpp_environment["HP2_RNG_SEED"], "42")
        self.assertIn("--rng-seed=42", rust_command)
        self.assertNotIn("HP2_RNG_SEED", rust_environment)
        expected_metadata = {"seed": 42, "start_reason": "diagnostic"}
        self.assertEqual(cpp_run["rng_seed"], expected_metadata)
        self.assertEqual(rust_run["rng_seed"], expected_metadata)

    @mocked_native_preflight
    def test_paired_seed_rejects_replay_before_launch(self) -> None:
        self._map("Maps/Test.unr")
        app = self.root / "app"
        engine_bin = self.root / "engine-bin"
        replay = self.root / "seed.rep.txt"
        app.write_bytes(b"app")
        engine_bin.write_bytes(b"engine")
        replay.write_text("tick 0.05\nidle 1\n")

        with self.assertRaisesRegex(game_test.GameTestError, "only for map paired runs"):
            game_test.run_paired_game(
                app=app, engine_bin=engine_bin, data_root=self.data_root,
                selected_map="Maps/Test.unr", renderer="wgpu", ticks=1,
                fixed_dt=0.02, timeout_seconds=1.0, output=self.root / "paired.json",
                replay_fixture=replay, replay_url="..\\Maps\\Test.unr", rng_seed=42,
            )

    def test_actor_slot_dump_artifacts_are_side_specific_and_required(self) -> None:
        dump_dir = self.root / "actor-slots"
        dump_dir.mkdir()
        stale = dump_dir / "cpp-actor-slots.json"
        stale.write_text('{"stale": true}')
        paths = game_test._prepare_actor_slot_dump_paths(dump_dir)

        self.assertEqual(
            paths,
            {
                "cpp": dump_dir / "cpp-actor-slots.json",
                "rust": dump_dir / "rust-actor-slots.json",
            },
        )
        self.assertFalse(stale.exists())
        document = {
            "version": 1,
            "checkpoints": [
                {
                    "checkpoint": "post_deserialize_raw", "sequence": "raw",
                    "i_first_net_relevant_actor": None,
                    "i_first_dynamic_actor": None, "actors": [],
                },
                {
                    "checkpoint": "post_startup_before_first_tick",
                    "sequence": "rearranged", "i_first_net_relevant_actor": 0,
                    "i_first_dynamic_actor": 0, "actors": [],
                },
                {
                    "checkpoint": "post_startup", "sequence": "rearranged",
                    "i_first_net_relevant_actor": 0,
                    "i_first_dynamic_actor": 0, "actors": [],
                },
            ],
        }
        paths["cpp"].write_text(json.dumps(document))
        observation = game_test._actor_slot_dump_observation(paths["cpp"], self.root)
        self.assertEqual(observation["status"], "valid")
        self.assertEqual(observation["metadata"]["checkpoints"], [
            "post_deserialize_raw",
            "post_startup_before_first_tick",
            "post_startup",
        ])
        missing = game_test._actor_slot_dump_observation(paths["rust"], self.root)
        self.assertEqual(missing["status"], "missing")
        self.assertEqual(
            missing["diagnostic"]["code"], "actor_slot_dump.artifact_missing",
        )

    @mocked_native_preflight
    def test_actor_slot_dump_env_is_side_specific_and_missing_dump_fails_leg(self) -> None:
        paths = game_test._prepare_actor_slot_dump_paths(self.root / "actor-slots")
        checkpoint_manifest = self.root / "checkpoints.json"
        checkpoint_manifest.write_text("{}")
        published = {
            "version": 1,
            "checkpoints": [
                {
                    "checkpoint": "post_deserialize_raw", "sequence": "raw",
                    "i_first_net_relevant_actor": None,
                    "i_first_dynamic_actor": None, "actors": [],
                },
                {
                    "checkpoint": "post_startup_before_first_tick",
                    "sequence": "rearranged", "i_first_net_relevant_actor": 0,
                    "i_first_dynamic_actor": 0, "actors": [],
                },
                {
                    "checkpoint": "post_startup", "sequence": "rearranged",
                    "i_first_net_relevant_actor": 0,
                    "i_first_dynamic_actor": 0, "actors": [],
                },
            ],
        }

        def fake_run_command(*_args: object, **kwargs: object) -> dict[str, object]:
            environment = kwargs["extra_env"]
            assert isinstance(environment, dict)
            path = Path(environment["HP2_ACTOR_SLOT_DUMP"])
            if path == paths["cpp"]:
                path.write_text(json.dumps(published))
            return self._successful_process(Path(str(kwargs["log_path"])))

        with patch.object(game_test, "run_command", side_effect=fake_run_command):
            cpp_run, _, _ = game_test._run_fidelity_side(
                name="cpp",
                executable=self.root / "cpp",
                data_root=self.data_root,
                selected_map="Maps/Test.unr",
                map_token="..\\Maps\\Test.unr",
                renderer="wgpu",
                ticks=1,
                fixed_dt=0.02,
                input_script=None,
                replay=None,
                timeout_seconds=1.0,
                artifact_root=self.root / "artifacts",
                checkpoint_manifest=checkpoint_manifest,
                start_gate=threading.Barrier(1),
                rng_trace_path=None,
                shadow_update_trace_path=None,
                actor_slot_dump_path=paths["cpp"],
            )
            rust_run, _, _ = game_test._run_fidelity_side(
                name="rust",
                executable=self.root / "rust",
                data_root=self.data_root,
                selected_map="Maps/Test.unr",
                map_token="..\\Maps\\Test.unr",
                renderer="wgpu",
                ticks=1,
                fixed_dt=0.02,
                input_script=None,
                replay=None,
                timeout_seconds=1.0,
                artifact_root=self.root / "artifacts",
                checkpoint_manifest=checkpoint_manifest,
                start_gate=threading.Barrier(1),
                rng_trace_path=None,
                shadow_update_trace_path=None,
                actor_slot_dump_path=paths["rust"],
            )

        self.assertTrue(cpp_run["passed"])
        self.assertEqual(cpp_run["actor_slot_dump"]["status"], "valid")
        self.assertFalse(rust_run["passed"])
        self.assertEqual(rust_run["actor_slot_dump"]["status"], "missing")

    @mocked_native_preflight
    def test_paired_output_retains_actor_slot_dump_metadata_and_failure(self) -> None:
        self._map("Maps/Test.unr")
        app = self.root / "app"
        engine_bin = self.root / "engine-bin"
        app.write_bytes(b"app")
        engine_bin.write_bytes(b"engine")
        dump_dir = self.root / "actor-slots"
        cpp_dump = {
            "status": "valid",
            "path": str(dump_dir / "cpp-actor-slots.json"),
            "metadata": {"version": 1, "checkpoints": []},
        }
        rust_dump = {
            "status": "missing",
            "path": str(dump_dir / "rust-actor-slots.json"),
            "diagnostic": {
                "code": "actor_slot_dump.artifact_missing",
                "detail": "actor-slot dump was not published",
            },
        }

        def fake_side(**kwargs: object) -> tuple[dict[str, object], dict[str, dict[str, object]], None]:
            name = kwargs["name"]
            assert isinstance(name, str)
            dump = cpp_dump if name == "cpp" else rust_dump
            return {"passed": name == "cpp", "actor_slot_dump": dump}, {}, None

        with (
            patch.object(game_test, "_bundle_executable", return_value=app),
            patch.object(game_test, "_validate_native_executable"),
            patch.object(game_test, "_source_checkpoints", return_value=[]),
            patch.object(game_test, "_profile_for_data_root", return_value="test"),
            patch.object(game_test, "_run_fidelity_side", side_effect=fake_side),
        ):
            result = game_test.run_paired_game(
                app=app,
                engine_bin=engine_bin,
                data_root=self.data_root,
                selected_map="Maps/Test.unr",
                renderer="wgpu",
                ticks=1,
                fixed_dt=0.02,
                timeout_seconds=1.0,
                output=self.root / "paired.json",
                actor_slot_dump_dir=dump_dir,
            )

        persisted = json.loads((self.root / "paired.json").read_text())
        self.assertFalse(result["passed"])
        self.assertFalse(persisted["passed"])
        self.assertEqual(result["actor_slot_dump"]["directory"], str(dump_dir.resolve()))
        self.assertEqual(
            persisted["actor_slot_dump"]["rust"]["diagnostic"]["code"],
            "actor_slot_dump.artifact_missing",
        )

    @mocked_native_preflight
    def test_paired_actor_slot_semantic_join_keeps_raw_ids_diagnostic_only(self) -> None:
        self._map("Maps/Test.unr")
        app = self.root / "app"
        engine_bin = self.root / "engine-bin"
        app.write_bytes(b"app")
        engine_bin.write_bytes(b"engine")
        dump_dir = self.root / "actor-slots"

        def actor(slot: int, path: str) -> dict[str, object]:
            is_cpp = path.startswith("Package2.ActorShadow")
            return {
                "slot": slot,
                "path": path,
                "is_null": False,
                "class": "HGame.CutScript",
                "owner_path": "Package2.CutScene0",
                "owner_class": "HGame.CutScene",
                "role": 2,
                "remote_role": 1,
                "is_deleted": False,
                "is_pending_kill": False,
                "effective_shadow_class": None,
                "spawn_origin": (
                    "level_dynamic_slot"
                    if is_cpp else "HPawn.PreBeginPlay.ShadowClass"
                ),
                "spawn_owner_path": "Package2.CutScene0",
                "spawn_owner_class": "HGame.CutScene",
                "spawn_request_id": None,
                "spawn_order": 3,
                "transform": {"location": [1, 2, 3]},
                "state": {"name": "Running"},
            }

        cpp_document = {
            "version": 1,
            "checkpoints": [
                {
                    "checkpoint": "post_deserialize_raw",
                    "sequence": "raw",
                    "i_first_net_relevant_actor": None,
                    "i_first_dynamic_actor": None,
                    "actors": [actor(0, "Package2.ActorShadow_600")],
                },
                {
                    "checkpoint": "post_startup_before_first_tick",
                    "sequence": "rearranged",
                    "i_first_net_relevant_actor": 0,
                    "i_first_dynamic_actor": 0,
                    "actors": [actor(0, "Package2.ActorShadow_600")],
                },
                {
                    "checkpoint": "post_startup",
                    "sequence": "rearranged",
                    "i_first_net_relevant_actor": 0,
                    "i_first_dynamic_actor": 0,
                    "actors": [actor(0, "Package2.ActorShadow_600")],
                },
            ],
        }
        rust_document = {
            "version": 1,
            "checkpoints": [
                {
                    "checkpoint": "post_deserialize_raw",
                    "sequence": "raw",
                    "i_first_net_relevant_actor": None,
                    "i_first_dynamic_actor": None,
                    "actors": [actor(0, "ScriptSpawn_74")],
                },
                {
                    "checkpoint": "post_startup_before_first_tick",
                    "sequence": "rearranged",
                    "i_first_net_relevant_actor": 0,
                    "i_first_dynamic_actor": 0,
                    "actors": [actor(0, "ScriptSpawn_74")],
                },
                {
                    "checkpoint": "post_startup",
                    "sequence": "rearranged",
                    "i_first_net_relevant_actor": 0,
                    "i_first_dynamic_actor": 0,
                    "actors": [actor(0, "ScriptSpawn_74")],
                },
            ],
        }

        def fake_side(
            **kwargs: object,
        ) -> tuple[dict[str, object], dict[str, dict[str, object]], None]:
            name = kwargs["name"]
            dump_path = kwargs["actor_slot_dump_path"]
            assert isinstance(name, str)
            assert isinstance(dump_path, Path)
            document = cpp_document if name == "cpp" else rust_document
            dump_path.write_text(json.dumps(document))
            return {
                "passed": True,
                "actor_slot_dump": {"status": "valid", "path": str(dump_path)},
            }, {}, None

        with (
            patch.object(game_test, "_bundle_executable", return_value=app),
            patch.object(game_test, "_validate_native_executable"),
            patch.object(game_test, "_source_checkpoints", return_value=[]),
            patch.object(game_test, "_profile_for_data_root", return_value="test"),
            patch.object(game_test, "_run_fidelity_side", side_effect=fake_side),
        ):
            result = game_test.run_paired_game(
                app=app,
                engine_bin=engine_bin,
                data_root=self.data_root,
                selected_map="Maps/Test.unr",
                renderer="wgpu",
                ticks=1,
                fixed_dt=0.02,
                timeout_seconds=1.0,
                output=self.root / "paired.json",
                actor_slot_dump_dir=dump_dir,
            )

        persisted = json.loads((self.root / "paired.json").read_text())
        join = persisted["actor_slot_semantic_join"]
        self.assertTrue(result["passed"])
        self.assertTrue(persisted["passed"])
        self.assertEqual(join["status"], "observed")
        raw_checkpoint = next(
            checkpoint
            for checkpoint in join["checkpoints"]
            if checkpoint["checkpoint"] == "post_deserialize_raw"
        )
        unique_group = raw_checkpoint["groups"][0]
        self.assertEqual(
            unique_group["cpp"]["actors"][0]["path"],
            "Package2.ActorShadow_600",
        )
        self.assertEqual(unique_group["rust"]["actors"][0]["path"], "ScriptSpawn_74")
        self.assertNotIn("path", unique_group["semantic"])
        self.assertEqual(unique_group["semantic"]["transform"], {"location": [1, 2, 3]})
        self.assertEqual(unique_group["semantic"]["state"], {"name": "Running"})
        self.assertNotIn("spawn_origin", unique_group["semantic"])
        self.assertEqual(
            unique_group["cpp"]["actors"][0]["spawn_origin"],
            "level_dynamic_slot",
        )
        self.assertEqual(
            unique_group["rust"]["actors"][0]["spawn_origin"],
            "HPawn.PreBeginPlay.ShadowClass",
        )
        self.assertTrue(join["matches"])
        for checkpoint in join["checkpoints"]:
            self.assertTrue(checkpoint["matches"])
            self.assertTrue(checkpoint["order_match"])
            self.assertTrue(checkpoint["null_positions_match"])
            self.assertTrue(checkpoint["boundaries_match"])
            self.assertEqual(checkpoint["multiset_difference"], [])
            self.assertEqual(checkpoint["ambiguous_groups"], [])

    def test_actor_slot_join_rejects_order_null_and_boundary_mismatches(self) -> None:
        def actor(slot: int, actor_class: str) -> dict[str, object]:
            return {
                "slot": slot,
                "path": f"Package.Actor{slot}",
                "class": actor_class,
                "is_null": False,
            }

        def null(slot: int) -> dict[str, object]:
            return {
                "slot": slot,
                "path": None,
                "class": None,
                "is_null": True,
            }

        def row(
            actors: list[dict[str, object]], first_net: int, first_dynamic: int,
        ) -> dict[str, object]:
            return {
                "checkpoint": "post_startup",
                "sequence": "rearranged",
                "i_first_net_relevant_actor": first_net,
                "i_first_dynamic_actor": first_dynamic,
                "actors": actors,
            }

        cpp = row([actor(0, "Class.A"), null(1), actor(2, "Class.B")], 1, 2)
        wrong_order = row(
            [actor(0, "Class.B"), null(1), actor(2, "Class.A")], 1, 2,
        )
        order = game_test._actor_slot_semantic_checkpoint(
            "post_startup", cpp, wrong_order,
        )
        self.assertEqual(order["multiset_difference"], [])
        self.assertFalse(order["order_match"])
        self.assertFalse(order["matches"])

        wrong_null = row(
            [actor(0, "Class.A"), actor(1, "Class.B"), null(2)], 1, 2,
        )
        nulls = game_test._actor_slot_semantic_checkpoint(
            "post_startup", cpp, wrong_null,
        )
        self.assertFalse(nulls["null_positions_match"])
        self.assertFalse(nulls["matches"])

        wrong_boundaries = row(
            [actor(0, "Class.A"), null(1), actor(2, "Class.B")], 0, 1,
        )
        boundaries = game_test._actor_slot_semantic_checkpoint(
            "post_startup", cpp, wrong_boundaries,
        )
        self.assertTrue(boundaries["order_match"])
        self.assertFalse(boundaries["boundaries_match"])
        self.assertFalse(boundaries["matches"])

    @mocked_native_preflight
    def test_paired_actor_transition_ledger_stages_side_specific_artifacts_and_compares(self) -> None:
        self._map("Maps/Test.unr")
        app = self.root / "app"
        engine_bin = self.root / "engine-bin"
        app.write_bytes(b"app")
        engine_bin.write_bytes(b"engine")
        trace_dir = self.root / "actor-transition-ledgers"
        trace_dir.mkdir()
        stale = trace_dir / "cpp-actor-transition-ledger.json"
        stale.write_text('{"stale": true}')
        document = {
            "version": 2,
            "enabled": True,
            "limit": 4,
            "count": 0,
            "truncated": False,
            "owners": [],
        }

        def fake_side(
            **kwargs: object,
        ) -> tuple[dict[str, object], dict[str, dict[str, object]], None]:
            path = kwargs["actor_transition_ledger_path"]
            assert isinstance(path, Path)
            path.write_text(json.dumps(document))
            return {
                "passed": True,
                "actor_transition_ledger": {"status": "valid", "path": str(path)},
            }, {}, None

        with (
            patch.object(game_test, "_bundle_executable", return_value=app),
            patch.object(game_test, "_validate_native_executable"),
            patch.object(game_test, "_source_checkpoints", return_value=[]),
            patch.object(game_test, "_profile_for_data_root", return_value="test"),
            patch.object(game_test, "_run_fidelity_side", side_effect=fake_side),
            patch.object(
                game_test.actor_transition_ledger,
                "compare_traces",
                wraps=game_test.actor_transition_ledger.compare_traces,
            ) as compare_traces,
        ):
            result = game_test.run_paired_game(
                app=app,
                engine_bin=engine_bin,
                data_root=self.data_root,
                selected_map="Maps/Test.unr",
                renderer="wgpu",
                ticks=1,
                fixed_dt=0.02,
                timeout_seconds=1.0,
                output=self.root / "paired.json",
                actor_transition_ledger_dir=trace_dir,
            )

        persisted = json.loads((self.root / "paired.json").read_text())
        compare_traces.assert_called_once()
        self.assertEqual(json.loads(stale.read_text()), document)
        self.assertTrue(result["passed"])
        self.assertEqual(
            persisted["actor_transition_ledger"]["comparison"],
            {"status": "match", "first_difference": None},
        )
        self.assertTrue(
            (trace_dir / "rust-actor-transition-ledger.json").is_file(),
        )
        self.assertTrue(
            (trace_dir / "actor-transition-ledger-comparison.json").is_file(),
        )

    def test_paired_cli_accepts_actor_transition_ledger_directory(self) -> None:
        with patch.object(sys, "argv", [
            "game_test.py",
            "paired",
            "--app", "app",
            "--engine-bin", "engine",
            "--data-root", "data",
            "--map", "Maps/Test.unr",
            "--renderer", "wgpu",
            "--ticks", "1",
            "--fixed-dt", "0.02",
            "--checkpoints", "authored",
            "--output", "paired.json",
            "--actor-transition-ledger-dir", "actor-transition-ledgers",
        ]):
            arguments = game_test._arguments()

        self.assertEqual(
            arguments.actor_transition_ledger_dir,
            Path("actor-transition-ledgers"),
        )

    @mocked_native_preflight
    def test_actor_transition_ledger_env_is_side_specific_and_missing_artifact_fails_leg(self) -> None:
        paths = game_test._prepare_actor_transition_ledger_paths(
            self.root / "actor-transition-ledgers",
        )
        checkpoint_manifest = self.root / "checkpoints.json"
        checkpoint_manifest.write_text("{}")
        published = {
            "version": 2,
            "enabled": True,
            "limit": 4,
            "count": 0,
            "truncated": False,
            "owners": [],
        }

        def fake_run_command(*_args: object, **kwargs: object) -> dict[str, object]:
            environment = kwargs["extra_env"]
            assert isinstance(environment, dict)
            path = Path(environment["HP2_ACTOR_TRANSITION_LEDGER"])
            if path == paths["cpp"]:
                path.write_text(json.dumps(published))
            return self._successful_process(Path(str(kwargs["log_path"])))

        with patch.object(game_test, "run_command", side_effect=fake_run_command):
            cpp_run, _, _ = game_test._run_fidelity_side(
                name="cpp",
                executable=self.root / "cpp",
                data_root=self.data_root,
                selected_map="Maps/Test.unr",
                map_token="..\\Maps\\Test.unr",
                renderer="wgpu",
                ticks=1,
                fixed_dt=0.02,
                input_script=None,
                replay=None,
                timeout_seconds=1.0,
                artifact_root=self.root / "artifacts",
                checkpoint_manifest=checkpoint_manifest,
                start_gate=threading.Barrier(1),
                rng_trace_path=None,
                shadow_update_trace_path=None,
                actor_transition_ledger_path=paths["cpp"],
            )
            rust_run, _, _ = game_test._run_fidelity_side(
                name="rust",
                executable=self.root / "rust",
                data_root=self.data_root,
                selected_map="Maps/Test.unr",
                map_token="..\\Maps\\Test.unr",
                renderer="wgpu",
                ticks=1,
                fixed_dt=0.02,
                input_script=None,
                replay=None,
                timeout_seconds=1.0,
                artifact_root=self.root / "artifacts",
                checkpoint_manifest=checkpoint_manifest,
                start_gate=threading.Barrier(1),
                rng_trace_path=None,
                shadow_update_trace_path=None,
                actor_transition_ledger_path=paths["rust"],
            )

        self.assertTrue(cpp_run["passed"])
        self.assertEqual(cpp_run["actor_transition_ledger"]["status"], "valid")
        self.assertFalse(rust_run["passed"])
        self.assertEqual(rust_run["actor_transition_ledger"]["status"], "missing")

class RngTraceSchemaContracts(unittest.TestCase):
    """Pure schema tests: no process, game, Cargo, or file access."""

    @staticmethod
    def context(kind: str) -> dict[str, object]:
        return {
            "kind": kind, "actor": "Actor", "class": "Class", "function": "Function",
            "native": "Rand" if kind == "native" else None,
            "native_slot": -1 if kind == "native" else None,
            "callsite_offset": 0 if kind == "native" else None,
        }

    @classmethod
    def document(cls) -> dict[str, object]:
        return {
            "version": 2, "enabled": True, "rand_max": 32767, "count": 2,
            "call_count": 2, "limit": 8, "capture_available": True, "truncated": False,
            "outputs": [{"ordinal": 0, "raw": 0}, {"ordinal": 1, "raw": 1}],
            "tick_boundaries": [{"index": 0, "phase": "startup"}],
            "samples": [
                {"ordinal": 0, "raw": 0, "tick": {"index": 0, "phase": "startup"},
                 "consumer": None, "outer_consumer": None},
                {"ordinal": 1, "raw": 1, "tick": {"index": 1, "phase": "tick"},
                 "consumer": cls.context("native"), "outer_consumer": cls.context("function")},
            ],
        }

    def assert_rejected(self, document: dict[str, object], code: str) -> None:
        problem = game_test._validate_rng_trace(document)
        self.assertIsNotNone(problem)
        self.assertEqual(problem["code"], code)

    def test_nullable_context_combinations_preserve_every_sample(self) -> None:
        native = self.context("native")
        outer = self.context("function")
        for consumer, outer_consumer in ((None, None), (native, None), (None, outer), (native, outer)):
            with self.subTest(consumer=consumer, outer=outer_consumer):
                document = self.document()
                document["samples"][0]["consumer"] = consumer
                document["samples"][0]["outer_consumer"] = outer_consumer
                original = json.dumps(document, sort_keys=True)
                self.assertIsNone(game_test._validate_rng_trace(document))
                self.assertEqual(json.dumps(document, sort_keys=True), original)

    def test_missing_required_context_and_unknown_sample_fields_are_rejected(self) -> None:
        for field in ("consumer", "outer_consumer"):
            with self.subTest(missing=field):
                document = self.document()
                del document["samples"][0][field]
                self.assert_rejected(document, "rng_trace.sample_schema_invalid")
        document = self.document()
        document["samples"][0]["extra"] = None
        self.assert_rejected(document, "rng_trace.sample_schema_invalid")

    def test_nonnull_contexts_require_exact_fields_kind_and_types(self) -> None:
        for name, kind in (("consumer", "native"), ("outer_consumer", "function")):
            for field in self.context(kind):
                with self.subTest(context=name, missing=field):
                    document = self.document()
                    del document["samples"][1][name][field]
                    self.assert_rejected(document, "rng_trace.consumer_invalid")
            for field, value in (("kind", "other"), ("actor", 1), ("class", False),
                                 ("function", []), ("native", {}), ("native_slot", True),
                                 ("callsite_offset", "0"), ("extra", 0)):
                with self.subTest(context=name, field=field):
                    document = self.document()
                    document["samples"][1][name][field] = value
                    self.assert_rejected(document, "rng_trace.consumer_invalid")
            for value in ([], "native", 0, True):
                with self.subTest(context=name, value=value):
                    document = self.document()
                    document["samples"][1][name] = value
                    self.assert_rejected(document, "rng_trace.consumer_invalid")

    def test_context_offsets_match_serialized_signed_integers(self) -> None:
        for field in ("native_slot", "callsite_offset"):
            for value in (None, True, 1.0, -(2**31) - 1, 2**31):
                with self.subTest(field=field, value=value):
                    document = self.document()
                    document["samples"][1]["consumer"][field] = value
                    self.assert_rejected(document, "rng_trace.consumer_invalid")
            for value in (-(2**31), 2**31 - 1):
                with self.subTest(field=field, valid=value):
                    document = self.document()
                    document["samples"][1]["consumer"][field] = value
                    self.assertIsNone(game_test._validate_rng_trace(document))
        for field, value in (("native", "Rand"), ("native_slot", 0), ("callsite_offset", 0)):
            with self.subTest(outer_field=field):
                document = self.document()
                document["samples"][1]["outer_consumer"][field] = value
                self.assert_rejected(document, "rng_trace.consumer_invalid")

    def test_sample_ordinal_and_raw_reject_boolean_and_float_aliases(self) -> None:
        for field in ("ordinal", "raw"):
            for value in (True, 1.0):
                with self.subTest(field=field, value=value):
                    document = self.document()
                    document["samples"][1][field] = value
                    self.assert_rejected(document, "rng_trace.sample_invalid")
        for value in (True, 2.0):
            with self.subTest(version=value):
                document = self.document()
                document["version"] = value
                self.assert_rejected(document, "rng_trace.version_invalid")

    def test_counts_output_and_tick_validation_remain_in_force(self) -> None:
        for field, value, code in (("count", 1, "rng_trace.count_invalid"),
                                   ("call_count", 1, "rng_trace.call_count_invalid"),
                                   ("limit", 0, "rng_trace.boundary_count_invalid")):
            with self.subTest(field=field):
                document = self.document()
                document[field] = value
                self.assert_rejected(document, code)
        document = self.document()
        document["outputs"][1]["raw"] = True
        self.assert_rejected(document, "rng_trace.output_invalid")
        document = self.document()
        document["samples"][1]["tick"]["index"] = True
        self.assert_rejected(document, "rng_trace.sample_tick_invalid")


if __name__ == "__main__":
    unittest.main()
