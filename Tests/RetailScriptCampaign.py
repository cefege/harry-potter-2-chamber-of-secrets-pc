#!/usr/bin/env python3
"""Retail script campaign harness: authored progression, objective witnesses and
Rust-VM-baseline versus native paired comparison (gate G10, ``retail_script_campaign``).

What this is
------------
* Authored input scripts (the ``Tests/InputScriptSmoke.py`` grammar and FReplay
  compiler, driven through its CLI -- no second input API) plus JSON checkpoint
  manifests under ``Tests/Fixtures/campaign/`` that name the objective witnesses
  a run must exhibit.
* ``pair --pair vm-baseline:native``: runs the same authored route once with the
  frozen pre-port Rust VM executable (``--vm-baseline-bin``) and once with the
  candidate native executable (``--native-bin``), each in a private isolated HOME/
  TMPDIR/XDG tree, and compares RNG traces, canonical actor transition streams,
  actor lifecycle ledgers, map-load order, save files and full-RGBA captures at
  matched replay frames.  Witnesses are evaluated on each side independently; a
  baseline that fails its own witnesses is *blocked evidence*, never a golden.
* ``ledger``: builds the 42-map classification ledger.  ``launched`` and
  ``structurally-inspected`` come from ``Build/smoke_maps.py`` records;
  ``campaign-visited`` and ``objective-complete`` come only from passing campaign
  routes that contain no direct map-open binding.

What this is not
----------------
The reference is a **Rust VM baseline**, not an independent original/C++ oracle.
The independent-oracle mode in ``Build/game_test.py`` (``run_paired_game`` and its
``oracle_preflight`` protection) is neither used nor modified here, and a packaged
Rust binary is never treated as that oracle.  There is no runtime script-mode
switch in the shipped game: the two sides are two different executables.
Self-comparison (same executable on both sides, ``--self-compare``) proves harness
determinism only.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from typing import Any

REPOSITORY_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPOSITORY_ROOT / "Build"))
sys.path.insert(0, str(REPOSITORY_ROOT / "Tests"))
import game_test  # noqa: E402
import actor_transition_ledger  # noqa: E402

MANIFEST_SCHEMA = "hp2.retail_script_campaign.checkpoint/1"
RESULT_SCHEMA = "hp2.retail_script_campaign.pair_result/1"
LEDGER_SCHEMA = "hp2.retail_script_campaign.map_ledger/1"
MANIFEST_DIR = REPOSITORY_ROOT / "Tests" / "Fixtures" / "campaign"
INPUT_SCRIPT_SMOKE = REPOSITORY_ROOT / "Tests" / "InputScriptSmoke.py"
BLOCKED_EXIT_CODE = 3
# Verification-only extended profile; an older engine still fails closed if it clamps.
RNG_TRACE_LIMIT = 1_048_576
# Both the frozen reference and current Rust mixer render audio offline.
# Preserve the reference's marker without accepting physical-device audio.
VERIFY_MARKERS = ("<HP2_VERIFY> input=isolated", "<HP2_VERIFY> visuals=tick")
VERIFY_AUDIO_BACKENDS = frozenset(("loopback", "rust-mixer"))

# Frozen retail input identity (G1).  The root is refused unless both match.
RETAIL_PACKAGE_SHA256 = {
    "System/Core.u": "c480e9a6d7afb8f300c581e79459e28d8611685b8327848898246b056d333d9b",
    "System/Engine.u": "e6e8f3c3e6e346bd53008e89f1706d7a4719317a34ddfb90d73040abcf5fc29c",
}
RETAIL_MAP_COUNT = 42
MAP_STATUSES = ("launched", "structurally-inspected", "campaign-visited", "objective-complete")
# A campaign route reaches maps by UI input and script-driven travel only.
DIRECT_TRAVEL_COMMANDS = re.compile(
    r"^\s*(open|start|travel|servertravel|clienttravel|map|loadgame|changelevel)\b", re.IGNORECASE)
PROTECTED_BINARY_PARTS = ("HarryPotter2.app", "/Applications/", "/dist/")
PROTECTED_DATA_PARTS = ("HarryPotter2/Unreal",)

LOG_STATE = re.compile(r"^HP2_STATE (\S+) (\S+) (\S+) -> (\S+)(?: label=(\S+))?\s*$")
LOG_TRIGGER = re.compile(r"^HP2_TRIGGER (.*)$")
LOG_CALL = re.compile(r"^HP2_CALL (\S+) (\S+)$")
LOG_LOADMAP = re.compile(r"^LoadMap: (.+)$")
LOG_LOADED = re.compile(r"^Load time (.+): [-+\d.eE]+ seconds total,")
LOG_FASTFORWARD = re.compile(r"^\*{5}(STARING|FINISHED) FASTFORWARD\*+")


class CampaignError(ValueError):
    """Invalid manifest, input identity or comparison request."""


# --------------------------------------------------------------------------- inputs

def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def require_retail_root(root: Path) -> dict[str, str]:
    """Refuse prototype/other roots: the frozen Core.u and Engine.u must match."""
    text = root.resolve().as_posix()
    for part in PROTECTED_DATA_PARTS:
        if part in text:
            raise CampaignError(f"prototype data root refused: {root}")
    observed = {}
    for relative, expected in RETAIL_PACKAGE_SHA256.items():
        path = root / relative
        if not path.is_file():
            raise CampaignError(f"retail root is missing {relative}: {root}")
        actual = sha256_file(path)
        if actual != expected:
            raise CampaignError(f"{relative} sha256 {actual} is not the frozen retail identity {expected}")
        observed[relative] = actual
    return observed


def require_binary(path: Path, role: str) -> dict[str, str]:
    resolved = path.resolve()
    text = str(resolved)
    oracle = os.environ.get("HP2_CPP_ORACLE_APP", "")
    if oracle and text.startswith(str(Path(oracle).resolve())):
        raise CampaignError(f"{role} must not be the C++ oracle application: {text}")
    for part in PROTECTED_BINARY_PARTS:
        if part in text:
            raise CampaignError(f"{role} must not be an installed or packaged application: {text}")
    if not resolved.is_file() or not os.access(resolved, os.X_OK):
        raise CampaignError(f"{role} is not an executable file: {text}")
    return {"path": text, "sha256": sha256_file(resolved)}


# ---------------------------------------------------------------------- manifests

KNOWN_MANIFEST_KEYS = {
    "schema", "id", "route", "description", "start_map", "input_script", "ticks", "timeout_seconds",
    "bindings", "expect_map_loads", "capture_frames", "witnesses", "campaign_maps", "objective_maps",
    "save_slots", "gating_surfaces", "gating_capture_frames", "surface_notes", "key_state_classes",
}
SURFACES = ("rng", "actor_transitions", "key_actor_states", "map_loads", "actor_lifecycle_ledger", "saves", "captures")
# Surfaces that must always gate: they are the matched-tick pictures and the campaign route itself.
REQUIRED_GATING = ("captures", "map_loads")
WITNESS_STEP_TYPES = {"state", "log", "map_load", "load_map"}
WITNESS_KINDS = {"sequence", "frame_changes", "frame_not_black", "file_exists"}


def load_manifest(path: Path) -> dict[str, Any]:
    try:
        manifest = json.loads(path.read_text())
    except (OSError, json.JSONDecodeError) as error:
        raise CampaignError(f"{path}: unreadable manifest: {error}") from error
    validate_manifest(manifest, path)
    manifest["_path"] = str(path)
    return manifest


def validate_manifest(manifest: Any, path: Path | str = "<manifest>") -> None:
    def bad(detail: str) -> CampaignError:
        return CampaignError(f"{path}: {detail}")

    if not isinstance(manifest, dict):
        raise bad("manifest must be an object")
    unknown = set(manifest) - KNOWN_MANIFEST_KEYS - {"_path"}
    if unknown:
        raise bad(f"unknown manifest keys {sorted(unknown)}")
    if manifest.get("schema") != MANIFEST_SCHEMA:
        raise bad(f"schema must be {MANIFEST_SCHEMA}")
    for key in ("id", "route", "start_map", "input_script", "ticks", "capture_frames", "witnesses"):
        if key not in manifest:
            raise bad(f"missing {key}")
    if not re.fullmatch(r"[a-z0-9][a-z0-9-]*", manifest["id"]):
        raise bad("id must be lowercase words joined by hyphens")
    if manifest["route"] not in ("campaign", "encounter"):
        raise bad("route must be campaign or encounter")
    ticks = manifest["ticks"]
    if not isinstance(ticks, int) or isinstance(ticks, bool) or ticks <= 0:
        raise bad("ticks must be a positive integer")
    frames = manifest["capture_frames"]
    if (not isinstance(frames, list) or not frames
            or any(not isinstance(f, int) or isinstance(f, bool) or not 0 < f < ticks for f in frames)
            or frames != sorted(set(frames))):
        raise bad("capture_frames must be unique ascending integers within the tick budget")
    bindings = manifest.get("bindings", [])
    if not isinstance(bindings, list) or any(not isinstance(b, str) or "=" not in b for b in bindings):
        raise bad("bindings must be KEY=COMMAND strings")
    if manifest["route"] == "campaign":
        for binding in bindings:
            command = binding.split("=", 1)[1]
            for piece in command.split("|"):
                if DIRECT_TRAVEL_COMMANDS.match(piece):
                    raise bad(f"campaign route contains a direct travel binding: {binding}")
        if manifest["start_map"] != "Startup":
            raise bad("campaign routes must start from the retail Startup frontend")
        if not manifest.get("campaign_maps"):
            raise bad("campaign routes must name the maps their witnesses prove were visited")
    elif manifest.get("campaign_maps") or manifest.get("objective_maps"):
        raise bad("encounter fixtures cannot claim campaign-visited or objective-complete maps")
    gating = manifest.get("gating_surfaces", list(SURFACES))
    if (not isinstance(gating, list) or any(g not in SURFACES for g in gating)
            or any(r not in gating for r in REQUIRED_GATING)):
        raise bad(f"gating_surfaces must be drawn from {SURFACES} and include {REQUIRED_GATING}")
    gated_frames = manifest.get("gating_capture_frames")
    if gated_frames is not None:
        if (not isinstance(gated_frames, list) or not gated_frames
                or any(f not in manifest.get("capture_frames", []) for f in gated_frames)):
            raise bad("gating_capture_frames must be a non-empty subset of capture_frames")
        if set(gated_frames) != set(manifest["capture_frames"]) and "captures" not in manifest.get("surface_notes", {}):
            raise bad("partial gating_capture_frames needs a surface_notes.captures justification")
    notes = manifest.get("surface_notes", {})
    if not isinstance(notes, dict) or any(n not in SURFACES or not isinstance(t, str) for n, t in notes.items()):
        raise bad("surface_notes must map surface names to text")
    for name in SURFACES:
        if name not in gating and name not in notes:
            raise bad(f"ungated surface {name} needs a surface_notes justification")
    for key in ("campaign_maps", "objective_maps"):
        value = manifest.get(key, [])
        if not isinstance(value, list) or any(not isinstance(m, str) or not m for m in value):
            raise bad(f"{key} must be a list of map names")
    witnesses = manifest["witnesses"]
    if not isinstance(witnesses, list) or not witnesses:
        raise bad("at least one objective witness is required; sent keypresses are not witnesses")
    ids = set()
    for witness in witnesses:
        if not isinstance(witness, dict) or witness.get("kind") not in WITNESS_KINDS:
            raise bad(f"witness kind must be one of {sorted(WITNESS_KINDS)}")
        if witness.get("id") in ids or not witness.get("id"):
            raise bad("witness ids must be unique and non-empty")
        ids.add(witness["id"])
        if witness["kind"] == "sequence":
            steps = witness.get("steps")
            if not isinstance(steps, list) or not steps:
                raise bad(f"{witness['id']}: sequence needs steps")
            for step in steps:
                if not isinstance(step, dict) or step.get("type") not in WITNESS_STEP_TYPES:
                    raise bad(f"{witness['id']}: step type must be one of {sorted(WITNESS_STEP_TYPES)}")
                for key in ("regex", "map", "class", "object", "old", "new", "label"):
                    if key in step:
                        try:
                            re.compile(step[key])
                        except (re.error, TypeError) as error:
                            raise bad(f"{witness['id']}: invalid {key} pattern: {error}") from error
        elif witness["kind"] in ("frame_changes", "frame_not_black"):
            for key in ("frames",) if witness["kind"] == "frame_changes" else ("frame",):
                value = witness.get(key)
                listed = value if isinstance(value, list) else [value]
                if not listed or any(f not in frames for f in listed):
                    raise bad(f"{witness['id']}: {key} must reference capture_frames")
    for map_name in manifest.get("objective_maps", []):
        if not any(w["kind"] == "sequence" for w in witnesses):
            raise bad(f"objective map {map_name} has no sequence witness")


# ---------------------------------------------------------------- fixture perturbation

def perturb_fixture(text: str, spec: str) -> str:
    """Negative-control mutation: ``press-delay:KEY:INDEX:FRAMES`` inserts idle frames
    before the INDEXth (0-based) ``press KEY`` line.  Nothing else changes."""
    kind, _, rest = spec.partition(":")
    if kind != "press-delay":
        raise CampaignError(f"unknown perturbation {spec!r}")
    try:
        key, index, frames = rest.split(":")
        index, frames = int(index), int(frames)
    except ValueError as error:
        raise CampaignError("press-delay needs KEY:INDEX:FRAMES") from error
    if frames <= 0 or index < 0:
        raise CampaignError("press-delay INDEX/FRAMES out of range")
    lines, seen, out, done = text.splitlines(), 0, [], False
    for line in lines:
        if not done and line.split() == ["press", key]:
            if seen == index:
                out.append(f"idle {frames}")
                done = True
            seen += 1
        out.append(line)
    if not done:
        raise CampaignError(f"perturbation target press {key} #{index} not found")
    return "\n".join(out) + "\n"


# --------------------------------------------------------------------- observations

def parse_log(text: str) -> dict[str, Any]:
    """Ordered event stream from the engine log (HP2_TRACE_STATES output plus map loads)."""
    events: list[dict[str, Any]] = []
    for number, line in enumerate(text.splitlines(), 1):
        line = line.rstrip("\r")
        match = LOG_STATE.match(line)
        if match:
            events.append({"line": number, "type": "state", "class": match[1], "object": match[2],
                           "old": match[3], "new": match[4], "label": match[5] or ""})
            continue
        match = LOG_TRIGGER.match(line)
        if match:
            events.append({"line": number, "type": "trigger", "text": match[1]})
            continue
        match = LOG_CALL.match(line)
        if match:
            events.append({"line": number, "type": "call", "class": match[1], "text": match[2]})
            continue
        match = LOG_LOADMAP.match(line)
        if match:
            events.append({"line": number, "type": "load_map", "map": match[1]})
            continue
        match = LOG_LOADED.match(line)
        if match:
            events.append({"line": number, "type": "map_load", "map": match[1]})
            continue
        if (LOG_FASTFORWARD.match(line) or line.startswith("ScriptLog:") or "CutError" in line
                or line.startswith(("Loading game slot ", "Saving game... filename:"))):
            events.append({"line": number, "type": "log", "text": line})
    return {"events": events}


def _step_matches(step: dict[str, Any], event: dict[str, Any]) -> bool:
    kind = step["type"]
    if kind == "state":
        if event["type"] != "state":
            return False
        return all(re.fullmatch(step[key], event[key]) for key in ("class", "object", "old", "new", "label")
                   if key in step)
    if kind == "log":
        return event["type"] == "log" and re.search(step["regex"], event["text"]) is not None
    if kind == "map_load":
        return event["type"] == "map_load" and re.fullmatch(step["map"], event["map"].removesuffix(".unr")) is not None
    if kind == "load_map":
        return event["type"] == "load_map" and re.fullmatch(step["map"], event["map"].split("?")[0].removesuffix(".unr")) is not None
    return False


def evaluate_sequence(witness: dict[str, Any], events: list[dict[str, Any]]) -> dict[str, Any]:
    """Each step must match strictly after the previous step; first match wins."""
    cursor, matched = 0, []
    for index, step in enumerate(witness["steps"]):
        for position in range(cursor, len(events)):
            if _step_matches(step, events[position]):
                matched.append({"step": index, "line": events[position]["line"]})
                cursor = position + 1
                break
        else:
            return {"id": witness["id"], "passed": False, "matched": matched,
                    "failed_step": index, "detail": f"step {index} ({step['type']}) never matched after line "
                    f"{matched[-1]['line'] if matched else 0}"}
    return {"id": witness["id"], "passed": True, "matched": matched}


def load_png(path: Path) -> tuple[tuple[int, int], bytes]:
    from PIL import Image
    with Image.open(path) as image:
        rgba = image.convert("RGBA")
        return rgba.size, rgba.tobytes()


def evaluate_frame_witness(witness: dict[str, Any], frames_dir: Path) -> dict[str, Any]:
    def path(frame: int) -> Path:
        return frames_dir / f"frame_{frame:06d}.png"

    try:
        if witness["kind"] == "frame_not_black":
            size, data = load_png(path(witness["frame"]))
            lit = sum(1 for i in range(0, len(data), 4) if data[i] or data[i + 1] or data[i + 2])
            floor = witness.get("min_lit_pixels", size[0] * size[1] // 50)
            return {"id": witness["id"], "passed": lit >= floor, "lit_pixels": lit, "required": floor}
        first, second = witness["frames"]
        (size_a, a), (size_b, b) = load_png(path(first)), load_png(path(second))
        differing = sum(1 for i in range(0, len(a), 4) if a[i:i + 4] != b[i:i + 4]) if size_a == size_b else -1
        floor = witness.get("min_differing_pixels", 1000)
        return {"id": witness["id"], "passed": differing >= floor, "differing_pixels": differing, "required": floor}
    except (OSError, ValueError) as error:
        return {"id": witness["id"], "passed": False, "detail": f"capture unavailable: {error}"}


def evaluate_witnesses(manifest: dict[str, Any], observation: dict[str, Any], frames_dir: Path,
                       files: dict[str, str]) -> list[dict[str, Any]]:
    results = []
    for witness in manifest["witnesses"]:
        if witness["kind"] == "sequence":
            results.append(evaluate_sequence(witness, observation["events"]))
        elif witness["kind"] == "file_exists":
            pattern = re.compile(witness["regex"])
            hits = sorted(name for name in files if pattern.search(name))
            results.append({"id": witness["id"], "passed": bool(hits), "files": hits})
        else:
            results.append(evaluate_frame_witness(witness, frames_dir))
    return results


# --------------------------------------------------------------------- comparators

def compare_rng(a: Any, b: Any) -> dict[str, Any]:
    """Strict: every field of every sample, header counts and tick boundaries."""
    for label, doc in (("A", a), ("B", b)):
        problem = game_test._validate_rng_trace(doc)
        if problem:
            return {"verdict": "BLOCKED", "detail": f"side {label} RNG trace invalid: {problem}"}
        if not doc["capture_available"]:
            return {"verdict": "BLOCKED", "detail": f"side {label} RNG storage unavailable"}
        if not doc["truncated"] and doc["count"] != doc["call_count"]:
            return {"verdict": "BLOCKED", "detail": f"side {label} RNG sample/call count mismatch",
                    "samples": doc["count"], "call_count": doc["call_count"]}
    header = ("rand_max", "count", "limit", "truncated", "seed", "start_reason")
    for key in header:
        if a.get(key) != b.get(key):
            return {"verdict": "DIFFERENT", "first_difference": {"field": key, "a": a.get(key), "b": b.get(key)}}
    for ordinal, (sa, sb) in enumerate(zip(a["samples"], b["samples"])):
        if sa != sb:
            field = next((k for k in sa if sa[k] != sb[k]), "?")
            return {"verdict": "DIFFERENT", "first_difference": {"ordinal": ordinal, "field": field,
                                                                  "a": sa, "b": sb}}
    if a["tick_boundaries"] != b["tick_boundaries"]:
        index = next(i for i, (x, y) in enumerate(zip(a["tick_boundaries"], b["tick_boundaries"])) if x != y) \
            if len(a["tick_boundaries"]) == len(b["tick_boundaries"]) else min(len(a["tick_boundaries"]), len(b["tick_boundaries"]))
        return {"verdict": "DIFFERENT", "first_difference": {"field": "tick_boundaries", "index": index}}
    if a["call_count"] != b["call_count"]:
        return {"verdict": "DIFFERENT", "first_difference": {
            "field": "call_count", "a": a["call_count"], "b": b["call_count"],
            "note": f"the first {a['count']} captured samples are identical; divergence is beyond the capture window"}}
    if a["truncated"]:
        return {"verdict": "BLOCKED", "detail": "RNG trace truncated; uncaptured calls cannot be compared",
                "samples": a["count"], "call_count": a["call_count"]}
    return {"verdict": "SAME", "samples": a["count"], "call_count": a["call_count"], "truncated": a["truncated"],
            "tick_boundaries": len(a["tick_boundaries"])}


def canonical_events(events: list[dict[str, Any]], kinds: tuple[str, ...]) -> list[tuple]:
    out = []
    for event in events:
        if event["type"] in kinds:
            out.append(tuple(v for k, v in event.items() if k != "line"))
    return out


def key_state_events(events: list[dict[str, Any]], classes: tuple[str, ...]) -> list[tuple]:
    """Ordered state transitions of the named actor classes only (e.g. the player and cutscene
    controllers), excluding the crowd/ambient actors whose spawn order differs run to run."""
    return [tuple(v for k, v in e.items() if k != "line") for e in events
            if e["type"] == "state" and e["class"] in classes]


def compare_sequences(a: list[tuple], b: list[tuple], label: str) -> dict[str, Any]:
    for index, (x, y) in enumerate(zip(a, b)):
        if x != y:
            return {"verdict": "DIFFERENT", "first_difference": {"index": index, "a": x, "b": y}, "count_a": len(a),
                    "count_b": len(b), "surface": label}
    if len(a) != len(b):
        index = min(len(a), len(b))
        return {"verdict": "DIFFERENT", "surface": label, "count_a": len(a), "count_b": len(b),
                "first_difference": {"index": index, "a": a[index] if index < len(a) else None,
                                     "b": b[index] if index < len(b) else None}}
    return {"verdict": "SAME", "surface": label, "count": len(a)}


def compare_frames(dir_a: Path, dir_b: Path, indices: list[int], gating: list[int] | None = None) -> dict[str, Any]:
    """Compare every full-RGBA capture without tolerance or masks.

    The historical gating subset is retained as metadata, not as permission to
    ignore differences or missing captures.
    """
    frames, verdict = [], "SAME"
    for index in indices:
        gated = gating is None or index in gating
        name = f"frame_{index:06d}.png"
        pa, pb = dir_a / name, dir_b / name
        if not pa.is_file() or not pb.is_file():
            frames.append({"frame": index, "verdict": "BLOCKED", "detail": "capture missing", "gated": gated,
                           "a": pa.is_file(), "b": pb.is_file()})
            verdict = "BLOCKED" if verdict == "SAME" else verdict
            continue
        (size_a, da), (size_b, db) = load_png(pa), load_png(pb)
        record: dict[str, Any] = {"frame": index, "gated": gated, "size_a": list(size_a), "size_b": list(size_b),
                                  "rgba_sha256_a": hashlib.sha256(da).hexdigest(),
                                  "rgba_sha256_b": hashlib.sha256(db).hexdigest()}
        if size_a != size_b:
            record["verdict"] = "DIFFERENT"
        elif da == db:
            record["verdict"] = "SAME"
        else:
            width = size_a[0]
            differing, first = 0, None
            xs, ys = [width, -1], [size_a[1], -1]
            for offset in range(0, len(da), 4):
                if da[offset:offset + 4] != db[offset:offset + 4]:
                    differing += 1
                    pixel = offset // 4
                    x, y = pixel % width, pixel // width
                    first = first or {"x": x, "y": y, "a": list(da[offset:offset + 4]), "b": list(db[offset:offset + 4])}
                    xs[0], xs[1], ys[0], ys[1] = min(xs[0], x), max(xs[1], x), min(ys[0], y), max(ys[1], y)
            record.update({"verdict": "DIFFERENT", "differing_pixels": differing, "first_pixel": first,
                           "bbox": [xs[0], ys[0], xs[1], ys[1]]})
        if record["verdict"] == "DIFFERENT":
            verdict = "DIFFERENT"
        frames.append(record)
    return {"verdict": verdict, "frames": frames}


def compare_files(files_a: dict[str, str], files_b: dict[str, str]) -> dict[str, Any]:
    names = sorted(set(files_a) | set(files_b))
    differences = [{"file": n, "a": files_a.get(n), "b": files_b.get(n)} for n in names if files_a.get(n) != files_b.get(n)]
    if differences:
        return {"verdict": "DIFFERENT", "first_difference": differences[0], "differences": len(differences)}
    return {"verdict": "SAME", "files": len(names)}


def overall(surfaces: dict[str, dict[str, Any]], coverage_gaps: list[str] | None = None) -> str:
    verdicts = {s["verdict"] for s in surfaces.values()}
    if "BLOCKED" in verdicts:
        return "BLOCKED"
    if "DIFFERENT" in verdicts:
        return "DIFFERENT"
    return "BLOCKED" if coverage_gaps else "SAME"


# ----------------------------------------------------------------------- one side

def _clean_environment() -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith("HP2_")}
    env.update({"LC_ALL": "C", "TZ": "UTC"})
    return env


def run_side(label: str, binary: Path, manifest: dict[str, Any], fixture_text: str, data_root: Path,
             side_dir: Path, timeout_seconds: float) -> dict[str, Any]:
    """One isolated launch through Tests/InputScriptSmoke.py; returns observation+witnesses."""
    side_dir.mkdir(parents=True, exist_ok=True)
    frames_dir = side_dir / "frames"
    fixture = side_dir / "input.txt"
    fixture.write_text(fixture_text)
    rng_path, ledger_path = side_dir / "rng.json", side_dir / "ledger.json"
    env = _clean_environment()
    env.update({
        "HP2_BACKGROUND": "1", "HP2_HIGHDPI": "0", "HP2_DETERMINISTIC_VERIFICATION": "1",
        "HP2_SMOKE_FRONTEND": "1" if manifest["start_map"] == "Startup" else "0",
        "HP2_TEST_NAME": f"retail_script_campaign.{manifest['id']}.{label}",
        "HP2_ARTIFACT_DIR": str(side_dir),
        "HP2_TRACE_STATES": "1",
        "HP2_RNG_TRACE": str(rng_path), "HP2_RNG_TRACE_LIMIT": str(RNG_TRACE_LIMIT),
        "HP2_RNG_TRACE_EXTENDED": "1",
        "HP2_ACTOR_TRANSITION_LEDGER": str(ledger_path),
        "HP2_CAPTURE_FRAMES": str(frames_dir),
        "HP2_CAPTURE_FRAME_INDICES": ",".join(str(f) for f in manifest["capture_frames"]),
    })
    command = [sys.executable, "-B", str(INPUT_SCRIPT_SMOKE), "--smoke", "--engine-bin", str(binary),
               "--map", manifest["start_map"], "--data-root", str(data_root), "--fixture", str(fixture),
               "--artifact-dir", str(side_dir / "run"), "--ticks", str(manifest["ticks"]),
               "--timeout", str(timeout_seconds)]
    for binding in manifest.get("bindings", []):
        command += ["--bind", binding]
    for loaded in manifest.get("expect_map_loads", []):
        command += ["--expect-map-load", loaded]
    for slot_file in manifest.get("save_slots", []):
        command += ["--expect-user-file", slot_file]
    (side_dir / "command.txt").write_text(" ".join(f"'{c}'" for c in command) + "\n")
    started = time.monotonic()
    completed = subprocess.run(command, cwd=REPOSITORY_ROOT, env=env, capture_output=True, text=True,
                               timeout=timeout_seconds + 120)
    duration = round(time.monotonic() - started, 3)
    (side_dir / "smoke-stdout.json").write_text(completed.stdout)
    (side_dir / "smoke-stderr.log").write_text(completed.stderr)
    try:
        report = json.loads(completed.stdout)
    except json.JSONDecodeError:
        report = {"status": "blocked", "reason_code": "harness.report_unparseable", "exit_reason": completed.stdout[-400:]}
    result: dict[str, Any] = {"label": label, "binary": str(binary), "exit_code": completed.returncode,
                              "duration_seconds": duration, "smoke_status": report.get("status"),
                              "smoke_reason": report.get("reason_code", ""),
                              "smoke_exit_reason": report.get("exit_reason", "")}
    log_path = next((Path(a["path"]) for a in report.get("artifacts", []) if a.get("kind") == "run_log"), None)
    if log_path is not None and not log_path.is_absolute():
        log_path = REPOSITORY_ROOT / log_path
    if report.get("status") != "pass" or log_path is None or not log_path.is_file():
        result["observation"] = None
        return result
    log_text = log_path.read_text(errors="replace")
    missing = [m for m in VERIFY_MARKERS if m not in log_text]
    result["verification_markers"] = {m: m in log_text for m in VERIFY_MARKERS}
    audio_backends = set(re.findall(r"<HP2_VERIFY>\s+audio=(\S+)", log_text))
    offline_audio = len(audio_backends) == 1 and audio_backends <= VERIFY_AUDIO_BACKENDS
    result["audio_backends"] = sorted(audio_backends)
    result["verification_markers"]["offline_audio"] = offline_audio
    if not offline_audio:
        missing.append("one recognized offline audio backend")
    if missing:
        result.update({"observation": None, "smoke_status": "blocked",
                       "smoke_reason": "harness.deterministic_verification_inactive",
                       "smoke_exit_reason": f"engine log lacks {missing}"})
        return result
    observation = parse_log(log_text)
    observation["log_path"] = str(log_path)
    files = collect_user_files(side_dir / "run")
    result.update({
        "observation": observation, "frames_dir": str(frames_dir), "rng_path": str(rng_path),
        "ledger_path": str(ledger_path), "files": files,
        "witnesses": evaluate_witnesses(manifest, observation, frames_dir, files),
        "event_counts": {kind: sum(1 for e in observation["events"] if e["type"] == kind)
                         for kind in ("state", "trigger", "call", "load_map", "map_load", "log")},
    })
    return result


def collect_user_files(run_dir: Path) -> dict[str, str]:
    """sha256 of every save-format file written under the isolated HOME, keyed by path
    relative to that HOME (the random home directory name is not part of the key)."""
    files = {}
    for home in sorted(run_dir.glob("home-*")):
        for path in sorted(home.rglob("*")):
            if path.is_file() and path.suffix.lower() in (".usa", ".usx", ".sav"):
                files[str(path.relative_to(home))] = sha256_file(path)
    return files


def _load_json(path: Path) -> Any:
    try:
        return json.loads(path.read_text())
    except (OSError, json.JSONDecodeError):
        return None


def compare_sides(manifest: dict[str, Any], a: dict[str, Any], b: dict[str, Any]) -> dict[str, Any]:
    ea, eb = a["observation"]["events"], b["observation"]["events"]
    surfaces: dict[str, dict[str, Any]] = {}
    ra, rb = _load_json(Path(a["rng_path"])), _load_json(Path(b["rng_path"]))
    surfaces["rng"] = compare_rng(ra, rb) if ra is not None and rb is not None else \
        {"verdict": "BLOCKED", "detail": "RNG trace missing on a side"}
    surfaces["actor_transitions"] = compare_sequences(canonical_events(ea, ("state", "trigger")),
                                                      canonical_events(eb, ("state", "trigger")), "HP2_STATE/HP2_TRIGGER")
    classes = tuple(manifest.get("key_state_classes", ("harry", "CutScene")))
    surfaces["key_actor_states"] = compare_sequences(key_state_events(ea, classes), key_state_events(eb, classes),
                                                     "HP2_STATE for " + "/".join(classes))
    surfaces["map_loads"] = compare_sequences(canonical_events(ea, ("load_map", "map_load")),
                                              canonical_events(eb, ("load_map", "map_load")), "LoadMap/Load time")
    la, lb = _load_json(Path(a["ledger_path"])), _load_json(Path(b["ledger_path"]))
    if la is None or lb is None:
        surfaces["actor_lifecycle_ledger"] = {"verdict": "BLOCKED", "detail": "ledger missing on a side"}
    else:
        try:
            report = actor_transition_ledger.compare_traces(la, lb)
            surfaces["actor_lifecycle_ledger"] = {"verdict": "SAME" if report["status"] == "match" else "DIFFERENT",
                                                  "report": report}
        except actor_transition_ledger.TraceError as error:
            surfaces["actor_lifecycle_ledger"] = {"verdict": "BLOCKED", "detail": str(error)}
    surfaces["saves"] = compare_files(a["files"], b["files"])
    surfaces["captures"] = compare_frames(Path(a["frames_dir"]), Path(b["frames_dir"]), manifest["capture_frames"],
                                      manifest.get("gating_capture_frames"))
    informational = {
        "vm_call_trace": compare_sequences(canonical_events(ea, ("call",)), canonical_events(eb, ("call",)), "HP2_CALL"),
    }
    informational["vm_call_trace"]["note"] = ("HP2_CALL is emitted only on the bytecode path; compiled bodies "
                                              "legitimately drop lines, so it never gates the verdict")
    gating = list(manifest.get("gating_surfaces", SURFACES))
    ungated = {name: surfaces[name]["verdict"] for name in surfaces if name not in gating}
    coverage_gaps = []
    if ungated:
        coverage_gaps.append("required surfaces ungated: " + ", ".join(sorted(ungated)))
    ungated_frames = sorted(set(manifest["capture_frames"]) - set(manifest.get("gating_capture_frames", manifest["capture_frames"])))
    if ungated_frames:
        coverage_gaps.append("required captures ungated: " + ", ".join(map(str, ungated_frames)))
    verdict = overall(surfaces, coverage_gaps)
    return {"surfaces": surfaces, "informational": informational, "gating_surfaces": gating, "ungated_verdicts": ungated,
            "surface_notes": manifest.get("surface_notes", {}), "coverage_gaps": coverage_gaps, "verdict": verdict}


# --------------------------------------------------------------------------- pair

def command_pair(args: argparse.Namespace) -> int:
    if args.pair != "vm-baseline:native":
        raise CampaignError("only --pair vm-baseline:native is defined")
    data_root = args.data_root.resolve()
    root_identity = require_retail_root(data_root)
    if "strict" in str(args.artifact_dir.resolve()).lower():
        # Observed on the frozen baseline (G10-campaign-01/exp-name-t-strict, exp-realid-*): a run directory whose
        # path contains "strict" dies at Entry.Harry0 PreBeginPlay (Accessed None: Player) while otherwise identical
        # paths without it run. Root cause is unexplained; refuse rather than report a fake campaign failure.
        raise CampaignError("BLOCKED: artifact directory path must not contain 'strict' "
                            "(unexplained startup fatal on the frozen baseline; see G10 handback)")
    manifest = load_manifest(args.manifest)
    native = require_binary(args.native_bin, "native binary")
    baseline = require_binary(args.native_bin if args.self_compare else args.vm_baseline_bin, "VM baseline binary")
    mode = "self-comparison" if baseline["sha256"] == native["sha256"] else "vm-baseline-vs-native"
    if args.self_compare and not args.perturb and mode != "self-comparison":
        raise CampaignError("self-comparison requires identical executables")
    if mode == "vm-baseline-vs-native" and args.self_compare:
        raise CampaignError("--self-compare must use one executable on both sides")
    script = (MANIFEST_DIR / manifest["input_script"]) if not Path(manifest["input_script"]).is_absolute() \
        else Path(manifest["input_script"])
    base_text = script.read_text()
    text_a = base_text
    text_b = perturb_fixture(base_text, args.perturb) if args.perturb else base_text
    artifact_dir = args.artifact_dir.resolve()
    artifact_dir.mkdir(parents=True, exist_ok=True)
    timeout = float(manifest.get("timeout_seconds", args.timeout))
    sides = {}
    for label, binary, text in (("a-vm-baseline", baseline, text_a), ("b-native", native, text_b)):
        sides[label] = run_side(label, Path(binary["path"]), manifest, text, data_root, artifact_dir / label, timeout)
    result: dict[str, Any] = {
        "schema": RESULT_SCHEMA, "manifest": manifest["id"], "mode": mode,
        "reference_kind": "Rust VM baseline (pre-port G1 executable); not an independent original/C++ oracle",
        "perturbation": args.perturb or None, "platform": "macOS arm64 retail",
        "retail_root": str(data_root), "retail_root_identity": root_identity,
        "binaries": {"a": baseline, "b": native},
        "sides": {k: {kk: vv for kk, vv in v.items() if kk != "observation"} for k, v in sides.items()},
    }
    a, b = sides["a-vm-baseline"], sides["b-native"]
    blocked = [k for k, v in sides.items() if v.get("observation") is None]
    if blocked:
        result["verdict"] = "BLOCKED"
        result["detail"] = f"side {blocked} did not complete its smoke run: " + "; ".join(
            f"{k}: {sides[k]['smoke_status']}/{sides[k]['smoke_reason']} {sides[k]['smoke_exit_reason']}" for k in blocked)
    else:
        failed = [(k, w["id"]) for k, v in sides.items() for w in v["witnesses"] if not w["passed"]]
        if any(k == "a-vm-baseline" for k, _ in failed):
            result["verdict"] = "BLOCKED"
            result["detail"] = f"baseline witnesses failed (blocked evidence, not a golden): {failed}"
        else:
            comparison = compare_sides(manifest, a, b)
            result.update(comparison)
            if failed:
                result["verdict"] = "BLOCKED" if not args.perturb else result["verdict"]
                result["witness_failures"] = failed
    (artifact_dir / "pair-result.json").write_text(json.dumps(result, indent=2, sort_keys=True) + "\n")
    print(json.dumps({"verdict": result["verdict"], "mode": mode, "perturbation": result["perturbation"],
                      "surfaces": {k: v["verdict"] for k, v in result.get("surfaces", {}).items()},
                      "result": str(artifact_dir / "pair-result.json")}, indent=2))
    expected = args.expect.upper()
    if result["verdict"] == "BLOCKED":
        return BLOCKED_EXIT_CODE
    return 0 if result["verdict"] == expected else 1


# ------------------------------------------------------------------------- ledger

def build_ledger(data_root: Path, smoke_maps: dict[str, Any] | None, pair_results: list[dict[str, Any]],
                 manifests: dict[str, dict[str, Any]]) -> dict[str, Any]:
    """Four independent statuses per map.  Only a passing campaign pair run (no direct
    travel binding, baseline witnesses passed on that same route) can set campaign-visited;
    objective-complete additionally needs the manifest to name the map as an objective map
    *and* the corresponding witnesses to pass."""
    names = sorted(p.stem for p in (data_root / "Maps").glob("*.unr"))
    smoke = {}
    if smoke_maps:
        for record in smoke_maps.get("maps", []):
            smoke[Path(str(record.get("map_relative_to_data_root") or record.get("map", ""))).stem] = record
    maps = {}
    for name in names:
        record = smoke.get(name)
        entry: dict[str, Any] = {
            "launched": {"status": False, "evidence": None},
            "structurally-inspected": {"status": False, "evidence": None},
            "campaign-visited": {"status": False, "evidence": None},
            "objective-complete": {"status": False, "evidence": None},
        }
        if record is not None:
            entry["classification"] = record.get("classification")
            mode = record.get("verification_mode")
            passed = bool(record.get("passed"))
            if mode == "game_launch":
                entry["launched"] = {"status": passed, "evidence": "smoke_maps game_launch", "log": record.get("log"),
                                     "failure_markers": record.get("failure_markers", [])}
            if mode == "package_structure":
                entry["structurally-inspected"] = {"status": passed, "evidence": "smoke_maps package_structure",
                                                   "log": record.get("log")}
        maps[name] = entry
    for result in pair_results:
        manifest = manifests.get(result["manifest"])
        if manifest is None or manifest["route"] != "campaign" or result.get("verdict") not in ("SAME", "DIFFERENT"):
            continue
        if result.get("perturbation"):
            continue
        witnesses = {w["id"]: w["passed"] for w in result["sides"]["a-vm-baseline"].get("witnesses", [])}
        if not witnesses or not all(witnesses.values()):
            continue
        for name in manifest.get("campaign_maps", []):
            if name in maps:
                maps[name]["campaign-visited"] = {"status": True, "evidence": result["manifest"],
                                                  "binary_roles": ["vm-baseline"]}
        for name in manifest.get("objective_maps", []):
            if name in maps:
                maps[name]["objective-complete"] = {"status": True, "evidence": result["manifest"]}
    unknown = sorted(set(smoke) - set(names))
    summary = {status: sum(1 for m in maps.values() if m[status]["status"]) for status in MAP_STATUSES}
    summary["total_maps"] = len(names)
    return {"schema": LEDGER_SCHEMA, "total_maps": len(names), "expected_total_maps": RETAIL_MAP_COUNT,
            "summary": summary, "maps": maps, "smoke_maps_unknown_names": unknown,
            "rule": "launch/structure statuses are smoke_maps evidence; campaign-visited and objective-complete come only "
                    "from campaign-route manifests with no direct travel binding; a map open never counts"}


def command_ledger(args: argparse.Namespace) -> int:
    data_root = args.data_root.resolve()
    require_retail_root(data_root)
    smoke = _load_json(args.smoke_maps) if args.smoke_maps else None
    manifests, results = {}, []
    for manifest_path in sorted(MANIFEST_DIR.glob("*.json")):
        manifest = load_manifest(manifest_path)
        manifests[manifest["id"]] = manifest
    for result_path in args.pair_result:
        results.append(json.loads(Path(result_path).read_text()))
    ledger = build_ledger(data_root, smoke, results, manifests)
    ledger["inputs"] = {"smoke_maps": str(args.smoke_maps) if args.smoke_maps else None,
                        "pair_results": [str(p) for p in args.pair_result]}
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(ledger, indent=2, sort_keys=True) + "\n")
    print(json.dumps(ledger["summary"], indent=2))
    return 0 if ledger["total_maps"] == RETAIL_MAP_COUNT else 1


# ----------------------------------------------------------------------- contracts

class CampaignContracts(unittest.TestCase):
    """Engine-free contracts for the harness itself (run first by ctest)."""

    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)

    def manifest(self, **extra: Any) -> dict[str, Any]:
        base = {"schema": MANIFEST_SCHEMA, "id": "unit-route", "route": "campaign", "start_map": "Startup",
                "input_script": "x.txt", "ticks": 100, "capture_frames": [10, 20], "campaign_maps": ["MapA"],
                "witnesses": [{"id": "w", "kind": "sequence", "steps": [{"type": "state", "class": "harry", "new": "Walk"}]}]}
        base.update(extra)
        return base

    def test_manifest_rejects_direct_travel_in_campaign_routes(self) -> None:
        validate_manifest(self.manifest())
        for binding in ("F8=open Adv1Willow", "F8=Jump | open X", "F8=SERVERTRAVEL x", "F9=LOADGAME 1"):
            with self.assertRaisesRegex(CampaignError, "direct travel"):
                validate_manifest(self.manifest(bindings=[binding]))
        validate_manifest(self.manifest(bindings=["F5=SAVEGAME 1"]))

    def test_manifest_requires_objective_witness_and_frozen_start(self) -> None:
        with self.assertRaisesRegex(CampaignError, "witness"):
            validate_manifest(self.manifest(witnesses=[]))
        with self.assertRaisesRegex(CampaignError, "Startup"):
            validate_manifest(self.manifest(start_map="PrivetDr"))
        with self.assertRaisesRegex(CampaignError, "capture_frames"):
            validate_manifest(self.manifest(capture_frames=[20, 10]))
        with self.assertRaisesRegex(CampaignError, "unknown manifest keys"):
            validate_manifest(self.manifest(extra=1))

    def test_encounter_fixtures_cannot_claim_campaign_statuses(self) -> None:
        with self.assertRaisesRegex(CampaignError, "encounter"):
            validate_manifest(self.manifest(route="encounter", start_map="Adv1Willow"))
        manifest = self.manifest(route="encounter", start_map="Adv1Willow")
        manifest.pop("campaign_maps")
        validate_manifest(manifest)

    def events(self) -> list[dict[str, Any]]:
        text = "\n".join([
            "HP2_STATE harry PrivetDr.Harry1 InvalidState -> PlayerWalking",
            "*****STARING FASTFORWARD****************************",
            "HP2_STATE CutScene PrivetDr.CutScene3 Running -> FastForwarding",
            "HP2_STATE harry PrivetDr.Harry1 stateCutIdle -> PlayerWalking",
            "LoadMap: FlyingFordCutScene?Name=Player?Class=HGame.harry?team=255",
            "Load time FlyingFordCutScene: 0.1 seconds total, 0.1 app"])
        return parse_log(text)["events"]

    def test_map_loads_preserve_saved_paths_with_spaces(self) -> None:
        for path in (
            "/tmp/hp2 private/Library/Application Support/Harry Potter 2/User/Save/Slot0/Save1.usa",
            r"C:\Users\Game Player\AppData\Harry Potter 2\Save1.usa",
            "Adv1Willow.unr",
        ):
            with self.subTest(path=path):
                events = parse_log(
                    "Loading game slot 1\n"
                    f"LoadMap: {path}?load?Name=Game Player\n"
                    f"Load time {path}: 0.5 seconds total, 0.4 app\n"
                )["events"]
                self.assertEqual(events, [
                    {"line": 1, "type": "log", "text": "Loading game slot 1"},
                    {"line": 2, "type": "load_map", "map": f"{path}?load?Name=Game Player"},
                    {"line": 3, "type": "map_load", "map": path},
                ])
                map_pattern = re.escape(path.removesuffix(".unr"))
                self.assertTrue(evaluate_sequence({"id": "saved-slot-reload", "steps": [
                    {"type": "log", "regex": "^Loading game slot 1$"},
                    {"type": "load_map", "map": map_pattern},
                    {"type": "map_load", "map": map_pattern},
                ]}, events)["passed"])

    def test_sequence_witness_needs_strict_order(self) -> None:
        events = self.events()
        good = {"id": "w", "steps": [
            {"type": "log", "regex": "STARING FASTFORWARD"},
            {"type": "state", "class": "harry", "old": "stateCutIdle", "new": "PlayerWalking"},
            {"type": "load_map", "map": "FlyingFordCutScene"}, {"type": "map_load", "map": "FlyingFordCutScene"}]}
        self.assertTrue(evaluate_sequence(good, events)["passed"])
        # The PlayerWalking that precedes the skip must not satisfy a later step.
        bad = {"id": "w", "steps": [{"type": "log", "regex": "STARING FASTFORWARD"},
                                    {"type": "state", "old": "InvalidState", "new": "PlayerWalking"}]}
        outcome = evaluate_sequence(bad, events)
        self.assertFalse(outcome["passed"])
        self.assertEqual(outcome["failed_step"], 1)

    def test_rng_comparison_names_the_first_difference(self) -> None:
        def sample(ordinal: int, raw: int, function: str = "f") -> dict[str, Any]:
            return {"ordinal": ordinal, "raw": raw, "tick": {"index": 0, "phase": "engine_tick"},
                    "consumer": {"kind": "native", "actor": "a", "class": "c", "function": function,
                                 "native": "Core.Object.Rand", "native_slot": 1, "callsite_offset": 2},
                    "outer_consumer": None}

        def document(raws: list[int], function: str = "f") -> dict[str, Any]:
            return {"version": 2, "enabled": True, "rand_max": 2147483647, "count": len(raws), "call_count": len(raws),
                    "limit": 10, "capture_available": True, "truncated": False, "seed": 1, "start_reason": "replay",
                    "outputs": [{"ordinal": i, "raw": r} for i, r in enumerate(raws)], "samples": [sample(i, r, function) for i, r in enumerate(raws)],
                    "tick_boundaries": [{"index": 0, "phase": "engine_tick"}]}

        self.assertEqual(compare_rng(document([5, 6, 7]), document([5, 6, 7]))["verdict"], "SAME")
        moved = compare_rng(document([5, 6, 7]), document([5, 9, 7]))
        self.assertEqual((moved["verdict"], moved["first_difference"]["ordinal"], moved["first_difference"]["field"]),
                         ("DIFFERENT", 1, "raw"))
        consumer = compare_rng(document([5, 6]), document([5, 6], function="g"))
        self.assertEqual(consumer["first_difference"]["field"], "consumer")
        self.assertEqual(compare_rng(document([5]), {"version": 2})["verdict"], "BLOCKED")
        truncated = document([5])
        truncated.update(limit=1, call_count=2, truncated=True)
        self.assertEqual(compare_rng(truncated, truncated)["verdict"], "BLOCKED")
        unavailable = document([5])
        unavailable["capture_available"] = False
        self.assertEqual(compare_rng(unavailable, unavailable)["verdict"], "BLOCKED")
        incomplete = document([5])
        incomplete["call_count"] = 2
        self.assertEqual(compare_rng(incomplete, incomplete)["verdict"], "BLOCKED")

    def test_gating_surfaces_need_written_justification_and_keep_pictures(self) -> None:
        validate_manifest(self.manifest(gating_surfaces=["captures", "map_loads"],
                                        surface_notes={n: "unstable on baseline" for n in SURFACES if n not in ("captures", "map_loads")}))
        with self.assertRaisesRegex(CampaignError, "surface_notes"):
            validate_manifest(self.manifest(gating_surfaces=["captures", "map_loads"]))
        with self.assertRaisesRegex(CampaignError, "include"):
            validate_manifest(self.manifest(gating_surfaces=["map_loads"],
                                            surface_notes={n: "x" for n in SURFACES}))
        self.assertEqual(overall({"rng": {"verdict": "DIFFERENT"}, "captures": {"verdict": "SAME"}}, ["rng ungated"]), "DIFFERENT")
        self.assertEqual(overall({"captures": {"verdict": "SAME"}}, ["rng ungated"]), "BLOCKED")
        self.assertEqual(overall({"captures": {"verdict": "SAME"}}), "SAME")

    def test_ungated_capture_frames_are_reported_and_cannot_hide_differences(self) -> None:
        for name, color in (("a", 1), ("b", 1)):
            (self.root / name).mkdir(exist_ok=True)
        # frame 10 identical, frame 11 different: build tiny PNGs with the harness' own reader contract.
        import struct, zlib
        def png(path: Path, value: int) -> None:
            raw = b"\x00" + bytes([value, 0, 0, 255]) * 2
            def chunk(tag: bytes, data: bytes) -> bytes:
                return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))
            path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 1, 8, 6, 0, 0, 0))
                             + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))
        png(self.root / "a" / "frame_000010.png", 1); png(self.root / "b" / "frame_000010.png", 1)
        png(self.root / "a" / "frame_000011.png", 1); png(self.root / "b" / "frame_000011.png", 2)
        outcome = compare_frames(self.root / "a", self.root / "b", [10, 11], [10])
        self.assertEqual(outcome["verdict"], "DIFFERENT")
        self.assertEqual([(f["frame"], f["verdict"], f["gated"]) for f in outcome["frames"]],
                         [(10, "SAME", True), (11, "DIFFERENT", False)])
        self.assertEqual(compare_frames(self.root / "a", self.root / "b", [10, 11])["verdict"], "DIFFERENT")

    def test_key_actor_states_exclude_ambient_actors(self) -> None:
        a = parse_log("HP2_STATE harry P.H0 a -> b\nHP2_STATE GFemGry3 P.G2 x -> Auto\nHP2_STATE CutScene P.C1 Running -> Done\n")["events"]
        b = parse_log("HP2_STATE GOld P.G9 x -> Auto\nHP2_STATE harry P.H0 a -> b\nHP2_STATE CutScene P.C1 Running -> Done\n")["events"]
        classes = ("harry", "CutScene")
        self.assertEqual(compare_sequences(key_state_events(a, classes), key_state_events(b, classes), "k")["verdict"], "SAME")
        self.assertEqual(compare_sequences(canonical_events(a, ("state",)), canonical_events(b, ("state",)), "k")["verdict"], "DIFFERENT")

    def test_rng_call_count_divergence_beyond_window_is_reported(self) -> None:
        base = {"version": 2, "enabled": True, "rand_max": 2147483647, "count": 0, "call_count": 5, "limit": 0,
                "capture_available": True, "truncated": True, "seed": 1, "start_reason": "replay", "outputs": [],
                "samples": [], "tick_boundaries": []}
        other = dict(base, call_count=9)
        outcome = compare_rng(base, other)
        self.assertEqual((outcome["verdict"], outcome["first_difference"]["field"]), ("DIFFERENT", "call_count"))

    def test_transition_stream_comparison_ignores_log_line_numbers_only(self) -> None:
        a = parse_log("noise\nHP2_STATE x A.x0 s -> t\nHP2_STATE y A.y0 t -> u\n")["events"]
        b = parse_log("HP2_STATE x A.x0 s -> t\nHP2_STATE y A.y0 t -> u\n")["events"]
        self.assertEqual(compare_sequences(canonical_events(a, ("state",)), canonical_events(b, ("state",)), "s")["verdict"], "SAME")
        c = parse_log("HP2_STATE x A.x0 s -> t\nHP2_STATE y A.y0 t -> w\n")["events"]
        outcome = compare_sequences(canonical_events(a, ("state",)), canonical_events(c, ("state",)), "s")
        self.assertEqual((outcome["verdict"], outcome["first_difference"]["index"]), ("DIFFERENT", 1))
        short = compare_sequences(canonical_events(a, ("state",)), canonical_events(a, ("state",))[:1], "s")
        self.assertEqual(short["verdict"], "DIFFERENT")

    def write_png(self, name: str, color: tuple[int, int, int, int], dot: tuple[int, int] | None = None) -> None:
        from PIL import Image
        image = Image.new("RGBA", (8, 8), color)
        if dot:
            image.putpixel(dot, (1, 2, 3, 255))
        directory = self.root / name
        directory.mkdir(exist_ok=True)
        image.save(directory / "frame_000010.png")

    def test_capture_comparison_is_full_rgba_without_tolerance(self) -> None:
        self.write_png("a", (9, 9, 9, 255))
        self.write_png("b", (9, 9, 9, 255))
        self.write_png("c", (9, 9, 9, 255), dot=(3, 4))
        self.assertEqual(compare_frames(self.root / "a", self.root / "b", [10])["verdict"], "SAME")
        outcome = compare_frames(self.root / "a", self.root / "c", [10])
        record = outcome["frames"][0]
        self.assertEqual((outcome["verdict"], record["differing_pixels"], record["first_pixel"]["x"], record["first_pixel"]["y"]),
                         ("DIFFERENT", 1, 3, 4))
        self.assertEqual(compare_frames(self.root / "a", self.root / "missing", [10])["verdict"], "BLOCKED")

    def test_perturbation_changes_only_the_targeted_press(self) -> None:
        text = "tick 0.1\nidle 2\npress Enter\nidle 2\npress Enter\n"
        changed = perturb_fixture(text, "press-delay:Enter:1:3")
        self.assertEqual(changed, "tick 0.1\nidle 2\npress Enter\nidle 2\nidle 3\npress Enter\n")
        with self.assertRaises(CampaignError):
            perturb_fixture(text, "press-delay:Enter:2:1")
        with self.assertRaises(CampaignError):
            perturb_fixture(text, "swap:Enter")

    def test_retail_root_identity_is_enforced(self) -> None:
        system = self.root / "System"
        system.mkdir()
        (system / "Core.u").write_bytes(b"x")
        (system / "Engine.u").write_bytes(b"y")
        with self.assertRaisesRegex(CampaignError, "frozen retail identity"):
            require_retail_root(self.root)
        with self.assertRaisesRegex(CampaignError, "prototype"):
            require_retail_root(self.root / "HarryPotter2" / "Unreal")

    def test_ledger_never_credits_direct_opens_or_unwitnessed_routes(self) -> None:
        maps_dir = self.root / "Maps"
        maps_dir.mkdir()
        for name in ("MapA", "MapB"):
            (maps_dir / f"{name}.unr").write_bytes(b"")
        smoke = {"maps": [{"map_relative_to_data_root": "Maps/MapA.unr", "classification": "playable_level", "verification_mode": "game_launch", "passed": True},
                          {"map_relative_to_data_root": "Maps/MapB.unr", "classification": "malformed", "verification_mode": "package_structure", "passed": True}]}
        manifest = self.manifest(objective_maps=["MapA"])
        result = {"manifest": "unit-route", "verdict": "SAME", "mode": "self-comparison", "perturbation": None,
                  "sides": {"a-vm-baseline": {"witnesses": [{"id": "w", "passed": True}]}}}
        ledger = build_ledger(self.root, smoke, [result], {"unit-route": manifest})
        a, b = ledger["maps"]["MapA"], ledger["maps"]["MapB"]
        self.assertTrue(a["launched"]["status"] and a["campaign-visited"]["status"] and a["objective-complete"]["status"])
        self.assertTrue(b["structurally-inspected"]["status"])
        self.assertFalse(b["launched"]["status"] or b["campaign-visited"]["status"])
        failed = dict(result, sides={"a-vm-baseline": {"witnesses": [{"id": "w", "passed": False}]}})
        ledger = build_ledger(self.root, smoke, [failed], {"unit-route": manifest})
        self.assertFalse(ledger["maps"]["MapA"]["campaign-visited"]["status"])
        encounter = dict(manifest, route="encounter")
        ledger = build_ledger(self.root, smoke, [result], {"unit-route": encounter})
        self.assertFalse(ledger["maps"]["MapA"]["campaign-visited"]["status"])

    def test_binaries_must_not_be_oracle_or_packaged(self) -> None:
        stub = self.root / "bin"
        stub.write_text("#!/bin/sh\n")
        stub.chmod(0o755)
        self.assertEqual(require_binary(stub, "x")["sha256"], sha256_file(stub))
        packaged = self.root / "HarryPotter2.app"
        packaged.mkdir()
        (packaged / "bin").write_text("#!/bin/sh\n")
        (packaged / "bin").chmod(0o755)
        with self.assertRaisesRegex(CampaignError, "installed or packaged"):
            require_binary(packaged / "bin", "x")


# ---------------------------------------------------------------------------- CLI

def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("self-test", help="engine-free harness contracts")
    pair = sub.add_parser("pair", help="run one manifest on both sides and compare")
    pair.add_argument("--pair", required=True, help="vm-baseline:native")
    pair.add_argument("--manifest", type=Path, required=True)
    pair.add_argument("--vm-baseline-bin", type=Path, help="frozen pre-port Rust VM executable (HP2_SCRIPT_BASELINE_BIN)")
    pair.add_argument("--native-bin", type=Path, required=True)
    pair.add_argument("--self-compare", action="store_true", help="native binary on both sides (determinism proof)")
    pair.add_argument("--perturb", help="negative control, e.g. press-delay:Enter:1:3 applied to side B only")
    pair.add_argument("--expect", default="same", choices=("same", "different"))
    pair.add_argument("--data-root", type=Path, required=True)
    pair.add_argument("--artifact-dir", type=Path, required=True)
    pair.add_argument("--timeout", type=float, default=300.0)
    pair.add_argument("--skip-contracts", action="store_true", help="skip the engine-free harness contracts")
    ledger = sub.add_parser("ledger", help="build the 42-map status ledger")
    ledger.add_argument("--data-root", type=Path, required=True)
    ledger.add_argument("--smoke-maps", type=Path)
    ledger.add_argument("--pair-result", type=Path, action="append", default=[])
    ledger.add_argument("--output", type=Path, required=True)
    return parser


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    try:
        if args.command == "self-test" or (args.command == "pair" and not args.skip_contracts):
            suite = unittest.defaultTestLoader.loadTestsFromTestCase(CampaignContracts)
            ok = unittest.TextTestRunner(verbosity=2, stream=sys.stderr).run(suite).wasSuccessful()
            if args.command == "self-test" or not ok:
                return 0 if ok else 1
        if args.command == "pair":
            if not args.self_compare and args.vm_baseline_bin is None:
                raise CampaignError("--vm-baseline-bin is required unless --self-compare")
            return command_pair(args)
        return command_ledger(args)
    except (CampaignError, game_test.GameTestError, OSError) as error:
        print(f"blocked: {error}", file=sys.stderr)
        return BLOCKED_EXIT_CODE


if __name__ == "__main__":
    sys.exit(main())
