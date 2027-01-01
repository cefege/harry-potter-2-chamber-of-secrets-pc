#!/usr/bin/env python3
"""Deterministic single-map wgpu renderer smoke for HP2.

Wraps the current hp2_game_rust build with:
  - a generated Engine.ini selecting WgpuDrv.WgpuRenderDevice
    (ApplyPortableConfig preserves valid custom selections),
  - fixed ticks/timeout, isolated HOME, structured schema-v1 report.

No ICD/loader environment is needed: wgpu's Metal backend talks to the
system Metal framework directly, so there is nothing to point at.

Exit codes: 0 pass, 1 fail, 2 blocked(reason).
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


def blocked(name: str, reason: str) -> int:
    print(json.dumps({"schema": 1, "name": name, "status": "blocked",
                      "invariant": "wgpu_renderer_boots_and_ticks_a_map",
                      "reason_code": reason, "data": {}, "artifacts": [],
                      "exit_reason": "prerequisite_missing"}))
    return 2


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--build-dir", required=True, help="build dir containing hp2_game_rust")
    ap.add_argument("--engine-bin", help="explicit game executable; defaults to <build-dir>/hp2_game_rust")
    ap.add_argument("--data-root", default="HarryPotter2/Unreal")
    ap.add_argument("--map", default="Entry")
    ap.add_argument("--ticks", type=int, default=300)
    ap.add_argument("--timeout", type=float, default=180)
    ap.add_argument("--name", default="renderer_smoke_wgpu")
    args = ap.parse_args()

    repo = Path(__file__).resolve().parent.parent
    executable = "hp2_game_rust.exe" if os.name == "nt" else "hp2_game_rust"
    binary = (Path(args.engine_bin) if args.engine_bin else Path(args.build_dir) / executable).resolve()
    data_root = (repo / args.data_root).resolve()

    if not binary.is_file():
        return blocked(args.name, "renderer.binary_missing")
    if not (data_root / "System" / "Default.ini").is_file():
        return blocked(args.name, "data.prototype_missing")

    # `base` is the pre-created directory owned by the caller (ctest's
    # per-test HP2_ARTIFACT_DIR, or a fresh tempdir for a manual run --
    # never cwd, which would write into the repo working tree for a
    # manual run from the repo root). `work` is always a subdirectory
    # this script creates and owns itself, never `base` directly: an
    # earlier version of this script used `base` itself as `work` and
    # called shutil.rmtree(work) on it, which would have deleted
    # ctest's own pre-created artifact directory out from under it
    # (caught on review, not self-caught).
    base = Path(os.environ.get("HP2_ARTIFACT_DIR") or tempfile.mkdtemp(prefix="hp2-wgpu-smoke-"))
    work = base / "wgpu-smoke"
    home = work / "Home"
    shutil.rmtree(work, ignore_errors=True)
    (home / "Library/Application Support/Harry Potter 2/User").mkdir(parents=True)

    engine_ini = (data_root / "System" / "Default.ini").read_text(errors="replace")
    for key in ("GameRenderDevice", "WindowedRenderDevice", "RenderDevice"):
        engine_ini = re.sub(rf"{key}=.*", f"{key}=WgpuDrv.WgpuRenderDevice", engine_ini)
    ini_path = work / "Engine.ini"
    ini_path.write_text(engine_ini)

    env = dict(os.environ)
    env["HOME"] = str(home)
    env["TMPDIR"] = str(work)

    cmd = [str(binary), f"-datadir={data_root}", f"-INI={ini_path}",
           args.map, "-NOFRONTEND", "-window", "-nosound",
           f"-testticks={args.ticks}", "-log"]
    try:
        proc = subprocess.run(cmd, cwd=work, env=env,
                               capture_output=True, timeout=args.timeout)
        log_bytes = proc.stdout + proc.stderr
        rc, timed_out = proc.returncode, False
    except subprocess.TimeoutExpired as e:
        log_bytes = e.stdout or b""
        rc, timed_out = None, True

    log_path = work / "wgpu-smoke.log"
    log_path.write_bytes(log_bytes)
    text = log_bytes.decode("utf-8", errors="replace")

    failure = re.search(r"History:|General protection|Assertion|Access violation|"
                        r"no compatible GPU adapter|Failed to initialize", text, re.I)
    legacy_adapter = re.search(r'WgpuDrv: adapter "(.+?)" backend (\S+)', text)
    selected_adapter = re.search(r"^WgpuDrv: selected adapter (.+)$", text, re.M)
    adapter = (legacy_adapter.group(1).strip() if legacy_adapter else
               selected_adapter.group(1).strip() if selected_adapter else None)
    backend = legacy_adapter.group(2).strip() if legacy_adapter else None

    # "WgpuDrv: frames presented=N occluded=M outdated=K
    # other_failure=J", logged once by UWgpuRenderDevice::Exit. Used
    # to require more than "did not crash while trying": a real
    # -window run (hardcoded above) that booted cleanly but never
    # actually presented a frame is a known, honestly-reported
    # condition (WgpuDrv.h's own doc on a real such run on this
    # project's own dev machine), not silently treated as success
    # (caught on review: an earlier version of this script reported
    # "pass" on exactly such a run). Exit itself was confirmed
    # unreachable in a -testticks run until a real, separate fix
    # landed (USDLViewport::Destroy was independently destroying the
    # SDL window via GC before the viewport's own RenDev cleanup ever
    # ran -- SDLViewport.cpp's own Destroy/ShutdownAfterError now
    # fix this at the source); a missing tally line here, even on an
    # otherwise-clean boot, is its own distinct finding -- something
    # broke the Exit path again, or the log line's own format
    # changed -- and must not be silently read the same as "tally
    # found, presented is zero" (caught on review).
    tally_match = re.search(
        r"WgpuDrv: frames presented=(\d+) occluded=(\d+) outdated=(\d+) "
        r"other_failure=(\d+)", text)
    tally = None
    if tally_match:
        tally = {
            "presented": int(tally_match.group(1)),
            "occluded": int(tally_match.group(2)),
            "outdated": int(tally_match.group(3)),
            "other_failure": int(tally_match.group(4)),
        }

    booted = (rc == 0) and (not timed_out) and bool(adapter) and not failure
    presented_frames = bool(tally and tally["presented"] > 0)
    passed = booted and presented_frames

    if booted and tally is None:
        status = "blocked"
        reason_code = "renderer.no_frame_tally"
    elif booted and not presented_frames:
        status = "blocked"
        reason_code = "renderer.zero_frames_presented"
    elif not booted:
        status = "fail"
        reason_code = (
            "process.timeout" if timed_out else
            ("engine.wgpu_adapter_absent" if not adapter else
             ("process.exit_status" if rc else "marker.failure")))
    else:
        status = "pass"
        reason_code = None

    report = {
        "schema": 1, "name": args.name,
        "status": status,
        "invariant": "wgpu_renderer_boots_and_ticks_a_map",
        "reason_code": reason_code,
        "data": {"profile": "prototype", "frame_tally": tally},
        "artifacts": [{"kind": "log", "path": str(log_path)}],
        "command": cmd,
        "exit_reason": ("timeout" if timed_out else
                        f"exit_{rc}" if rc is not None else "unknown"),
        "adapter": adapter,
        "backend": backend,
        "ticks_requested": args.ticks,
    }
    print(json.dumps(report))
    (work / "wgpu-smoke-report.json").write_text(json.dumps(report, indent=2))
    return 0 if passed else (2 if status == "blocked" else 1)


if __name__ == "__main__":
    sys.exit(main())
