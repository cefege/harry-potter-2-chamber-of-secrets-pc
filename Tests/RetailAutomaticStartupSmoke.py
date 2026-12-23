#!/usr/bin/env python3
"""macOS retail startup: no map, datadir, replay, or input is needed to show Main."""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine-bin", type=Path, required=True)
    parser.add_argument("--data-root", type=Path, required=True)
    parser.add_argument("--artifact-dir", type=Path, default=os.environ.get("HP2_ARTIFACT_DIR"), required="HP2_ARTIFACT_DIR" not in os.environ)
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("this process check covers the macOS Applications startup path")
    engine = args.engine_bin.resolve(strict=True)
    retail = args.data_root.resolve(strict=True)
    if json.loads((retail / "overlay-manifest.json").read_text())["profile"] != "retail-only":
        parser.error("a retail-only overlay is required")
    artifacts = args.artifact_dir.resolve()
    artifacts.mkdir(parents=True, exist_ok=False)
    home = artifacts / "home"
    data = home / "Library/Application Support/Harry Potter 2/Data"
    data.mkdir(parents=True)
    (data / "Retail").symlink_to(retail, target_is_directory=True)
    env = {"PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "HOME": str(home),
           "CFFIXED_USER_HOME": str(home), "LC_ALL": "C", "TZ": "UTC",
           "HP2_BACKGROUND": "1", "HP2_HIGHDPI": "0", "HP2_UI_DEBUG": "1",
           "HP2_TEST_NAME": "retail_automatic_startup", "HP2_ARTIFACT_DIR": str(artifacts),
           "HP2_CAPTURE_FRAMES": str(artifacts / "frames"), "HP2_CAPTURE_FRAME_INDICES": "0,150"}
    for key, name in [("TMPDIR", "tmp"), ("XDG_CONFIG_HOME", "config"),
                      ("XDG_CACHE_HOME", "cache"), ("XDG_DATA_HOME", "data"),
                      ("XDG_STATE_HOME", "state")]:
        path = artifacts / name
        path.mkdir()
        env[key] = str(path)
    # A checkout cwd also exercises preference for installed retail over checkout fixtures.
    cwd = Path(__file__).resolve().parents[1]
    command = [str(engine), "-testticks=180", "--fixed-dt=0.033333335", "-log"]
    (artifacts / "command.json").write_text(json.dumps({"command": command, "cwd": str(cwd), "environment": env}, indent=2))
    with (artifacts / "stdout.log").open("wb") as output:
        process = subprocess.run(command, cwd=cwd, env=env, stdout=output, stderr=subprocess.STDOUT, timeout=120, check=False)
    log = (artifacts / "stdout.log").read_text(errors="replace")
    failures = []
    if process.returncode != 0:
        failures.append(f"game exit {process.returncode}")
    if "HP2_UI_PAINT FEMainPage Paint" not in log:
        failures.append("the main menu was not painted without user input")
    page_changes = [line for line in log.splitlines() if line.startswith("ChangePage ") or "ScriptLog: ChangePage " in line]
    if not page_changes or "FEMainPage" not in page_changes[-1]:
        failures.append("startup did not leave the main menu active")
    visible_controls = [line for line in log.splitlines()
                        if "HP2_UI_CHILD FEMainPage " in line and "vis=true " in line]
    captions = {json.loads(match.group(1)) for line in visible_controls
                if (match := re.search(r'text=("(?:\\.|[^"\\])*") textxy=', line))}
    if not {"New Game", "Load Game", "Options", "Quit"}.issubset(captions):
        failures.append("the playable main-menu controls were not visible")
    if any(caption in captions for caption in ("Test Level", "Privet Drive", "Whomping Willow")):
        failures.append("startup exposed the development level selector")
    captures = [artifacts / "frames" / f"frame_{index:06}.png" for index in (0, 150)]
    if not all(path.is_file() for path in captures):
        failures.append("missing startup visual checkpoints")
    result = {"passed": not failures, "failures": failures, "exit": process.returncode,
              "platform": "macOS arm64", "profile": "retail-only", "retail_root": str(retail),
              "captures": [str(path) for path in captures], "visual_review_required": True}
    (artifacts / "result.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result, indent=2))
    return int(bool(failures))


if __name__ == "__main__":
    raise SystemExit(main())
