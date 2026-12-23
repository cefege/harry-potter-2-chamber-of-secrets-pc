#!/usr/bin/env python3
"""Run every verified retail map in a fresh, real-time native process.

This is a bounded survival witness, not a performance, physical-input, or parity
qualification. Inputs and the executable must be supplied explicitly.
"""
from __future__ import annotations

import argparse
import json
import math
import os
from pathlib import Path
import platform
import re
import shutil
import sys

REPO = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO / "Build"))
import game_test
from RetailSmokeInputs import sha256, verify_retail

LOAD = re.compile(r"^Load time (.+): [-+\d.eE]+ seconds total,", re.MULTILINE)
PERF = re.compile(
    r"^<HP2_PERF> (tick|interval) n=(\d+) mean_ms=([\d.]+) "
    r"p50_ms=([\d.]+) p95_ms=([\d.]+) p99_ms=([\d.]+) max_ms=([\d.]+)\s*$",
    re.MULTILINE,
)
LOOP = "Entering main loop."


def set_cap(path: Path) -> None:
    # Config property, not the launcher's restricted UI choices. The single-player
    # GetMaxTickRate path accepts max(0, FrameRateLimit), including 10 Hz.
    text = path.read_text(encoding="utf-8")
    section = re.search(r"(?im)^\[Engine\.GameEngine\][ \t]*$", text)
    if section is None:
        raise ValueError("Engine.ini lacks [Engine.GameEngine]")
    end = re.search(r"(?m)^\[", text[section.end():])
    stop = section.end() + end.start() if end else len(text)
    body = text[section.end():stop]
    body, count = re.subn(r"(?im)^[ \t]*FrameRateLimit[ \t]*=.*$", "FrameRateLimit=10", body)
    if count > 1:
        raise ValueError("duplicate FrameRateLimit entries")
    if not count:
        body = "\nFrameRateLimit=10\n" + body
    path.write_text(text[:section.end()] + body + text[stop:], encoding="utf-8")


def package_name(value: str) -> str:
    return value.split("?", 1)[0].replace("\\", "/").rsplit("/", 1)[-1].casefold()


def observe(text: str, requested: str, seconds: float, minimum_ticks: int) -> dict:
    loads = list(LOAD.finditer(text))
    loop = text.find(LOOP)
    matches = list(PERF.finditer(text))
    stats = {}
    for match in matches:
        label, count, *numbers = match.groups()
        if label in stats:
            raise ValueError("duplicate " + label + " timing summary")
        values = [float(value) for value in numbers]
        if not all(math.isfinite(value) and value >= 0 for value in values):
            raise ValueError("invalid " + label + " timing summary")
        stats[label] = dict(zip(("mean_ms", "p50_ms", "p95_ms", "p99_ms", "max_ms"), values))
        stats[label]["n"] = int(count)
    result = {"completed_map_loads": [m.group(1) for m in loads], "timing": stats}
    if loop < 0 or not any(m.start() < loop and package_name(m.group(1)) == package_name(requested) for m in loads):
        raise ValueError("requested map did not complete loading before the main loop")
    if set(stats) != {"tick", "interval"}:
        raise ValueError("missing timing summaries")
    ticks, intervals = stats["tick"]["n"], stats["interval"]["n"]
    lower_bound = max(0.0, stats["interval"]["mean_ms"] - 0.0005) * intervals / 1000.0
    result["loop_wall_seconds_lower_bound"] = lower_bound
    if ticks < minimum_ticks or intervals != ticks - 1 or lower_bound < seconds:
        raise ValueError("insufficient completed ticks or post-load loop wall time: " + json.dumps(result))
    return result


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine-bin", required=True, type=Path)
    parser.add_argument("--data-root", required=True, type=Path)
    parser.add_argument("--inventory", required=True, type=Path)
    parser.add_argument("--artifact-dir", required=True, type=Path)
    parser.add_argument("--build-provenance", type=Path)
    parser.add_argument("--seconds", type=float, default=10.0)
    args = parser.parse_args()
    if not math.isfinite(args.seconds) or args.seconds < 10:
        parser.error("--seconds must be finite and at least 10")
    engine, data, inventory, output = (p.expanduser().resolve() for p in
                                       (args.engine_bin, args.data_root, args.inventory, args.artifact_dir))
    if output == data or data in output.parents or output in data.parents:
        parser.error("artifact directory and retail root must be disjoint")
    output.mkdir(parents=True, exist_ok=False)
    report = {"status": "running", "platform": sys.platform, "machine": platform.machine(),
              "engine": str(engine), "data_root": str(data), "inventory": str(inventory),
              "seconds": args.seconds, "requested_cap_hz": 10,
              "scope": "survival only; not performance, physical-input, or parity qualification",
              "runs": []}

    def record() -> None:
        game_test._write_atomic(output / "result.json", (json.dumps(report, indent=2, sort_keys=True) + "\n").encode())

    record()
    before = None
    try:
        # run_command copies the parent environment, so remove all inherited HP2
        # switches before it creates its isolated child environment.
        for key in list(os.environ):
            if key.startswith("HP2_"):
                del os.environ[key]
        game_test._validate_native_executable(engine)
        report["engine_sha256"] = sha256(engine)
        if args.build_provenance:
            provenance = args.build_provenance.expanduser().resolve(strict=True)
            report["build_provenance"] = {"path": str(provenance), "sha256": sha256(provenance)}
        before = verify_retail(data, inventory)
        report["retail_before"] = before
        maps = before["maps"]
        if len(maps) != 42 or len(set(maps)) != 42:
            raise ValueError("verified retail index must contain exactly 42 distinct maps")
        record()
        minimum_ticks = math.ceil(args.seconds * 10) + 1
        # Two extra frames provide margin for the rounded timing lower bound.
        ticks = minimum_ticks + 2
        timeout = max(180.0, args.seconds * 20 + 60)
        for index, map_name in enumerate(maps, 1):
            case = output / ("%02d-%s" % (index, Path(map_name).stem))
            case.mkdir()
            artifacts = case / "artifacts"
            artifacts.mkdir()
            ini = game_test.render_device_engine_ini(data, case / "Engine.ini", "wgpu")
            set_cap(ini)
            token = game_test._map_token(data / map_name, data)
            command = game_test.build_launch_command(engine, data, token, "wgpu", ticks,
                                                      no_sound=True, ini_file=ini)
            command[command.index(f'-INI={ini}')] = '-INI="%s"' % ini
            facts = {"map": map_name, "command": command, "ini_sha256": sha256(ini),
                     "timeout_seconds": timeout, "requested_ticks": ticks, "passed": False}
            report["runs"].append(facts)
            record()

            def prepare(home: Path) -> None:
                user = home / game_test._REPLAY_USER_DIRECTORY
                user.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(ini, user / "Game.ini")
                shutil.copyfile(data / "System" / "DefUser.ini", user / "User.ini")

            process = game_test.run_command(command, repo_root=REPO, timeout_seconds=timeout,
                log_path=case / "process.log", home_parent=output / "homes", prepare_home=prepare,
                extra_env={"HP2_BACKGROUND": "1", "HP2_ARTIFACT_DIR": str(artifacts), "HP2_FRAME_TIMING": "1"})
            facts["process"] = process
            text = (case / "process.log").read_text(encoding="utf-8", errors="replace")
            facts["completed_map_loads"] = LOAD.findall(text)
            identity = re.search(r"^<HP2_CONTENT_PROFILE> fingerprint=([0-9a-f]{64}) base_identity=([0-9a-f]{64})$", text, re.MULTILINE)
            if identity is None or re.search(r"^<HP2_CONTENT_MOD> ", text, re.MULTILINE):
                raise ValueError("missing unmodded content-profile witness for " + map_name)
            facts["content_profile"] = dict(zip(("fingerprint", "base_identity"), identity.groups()))
            if "content_profile" not in report:
                report["content_profile"] = facts["content_profile"]
            elif report["content_profile"] != facts["content_profile"]:
                raise ValueError("content identity changed between map processes")
            if not process["passed"]:
                raise ValueError("process failed for " + map_name)
            facts.update(observe(text, map_name, args.seconds, minimum_ticks))
            facts["passed"] = True
            record()
        report["status"] = "passed"
    except Exception as error:
        report["status"] = "failed"
        report["first_failure"] = "%s: %s" % (type(error).__name__, error)
    finally:
        try:
            after = verify_retail(data, inventory)
            report["retail_after"] = after
            if before is not None and before != after:
                raise ValueError("retail verification metadata changed")
            if "engine_sha256" in report and sha256(engine) != report["engine_sha256"]:
                raise ValueError("engine binary changed during run")
        except Exception as error:
            report["status"] = "failed"
            report["final_verification_error"] = "%s: %s" % (type(error).__name__, error)
        record()
    return 0 if report["status"] == "passed" else 1


if __name__ == "__main__":
    raise SystemExit(main())
