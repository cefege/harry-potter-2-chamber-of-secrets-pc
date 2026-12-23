#!/usr/bin/env python3
"""Qualify frozen conversion-ledger integrity, not completed gameplay conversion."""
import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys


def require(condition, message):
    if not condition:
        raise ValueError(message)


def file_sha(path):
    result = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            result.update(chunk)
    return result.hexdigest()


def unique_rows(rows, label):
    result = {row["identity"]: row for row in rows}
    require(len(result) == len(rows), f"duplicate {label} identity")
    return result


def validate_ownership(ledger, classes, units):
    definitions = unique_rows(ledger["definitions"], "ledger")
    owners = unique_rows(classes["classes"], "class ownership")
    plans = unique_rows(units["definitions"], "unit ownership")
    require(set(definitions) == set(plans), "ownership identity set differs from frozen ledger")
    class_ids = {key for key, row in definitions.items() if row["kind"] == "class"}
    require(set(owners) == class_ids, "declaring class ownership set differs")
    require(classes["layouts_sha256"] == ledger["layouts_sha256"], "class ownership layout identity differs")
    analysis = ledger["analysis"]
    require(classes["frozen_manifest_sha256"] == analysis["frozen_manifest_sha256"],
            "class ownership frozen manifest differs")
    require(analysis["graph_unknowns"] == 0, "unexplained original operand gaps remain")
    for field in ("frozen_candidate_universe_accounting", "frozen_label_decoding_complete",
                  "name_evidence_traversal_complete", "map_property_traversal_complete"):
        require(analysis[field] is True, f"incomplete frozen accounting: {field}")
    resources = analysis["external_resource_accounting"]
    require(resources["accounted"] is True and resources["unaccounted_errors"] == 0,
            "unaccounted authored external-resource failures")
    counts = Counter()
    per_class = {identity: Counter() for identity in class_ids}
    per_wave = {wave: Counter() for wave in classes["wave_counts"]}
    for identity, definition in definitions.items():
        plan = plans[identity]
        owner_id = ".".join(identity.split(".")[:2])
        owner = owners[owner_id]
        review = definition["review"]
        original = definition["original_script"]
        kind = definition["kind"]
        require(plan["kind"] == kind and plan["declaring_class"] == owner_id,
                f"{identity}: declaring ownership differs")
        require(plan["owner_crate"] == owner["owner_crate"] and plan["family_wave"] == owner["wave"],
                f"{identity}: crate/wave ownership differs")
        require(plan["export_index"] == definition["export_index"] and
                plan["original_body_sha256"] == original["sha256"], f"{identity}: original identity differs")
        obligations = review["resume_obligations"]
        require(plan["legacy_resume_obligations"] == obligations, f"{identity}: resume obligations differ")
        require(obligations["original_node"]["identity"] == identity and
                obligations["original_node"]["export_index"] == definition["export_index"] and
                obligations["original_node"]["script_sha256"] == original["sha256"],
                f"{identity}: resume source identity differs")
        require(plan["accepted_resume_mappings"] == review["resume_mappings"],
                f"{identity}: resume mappings differ")
        scenario = plan["behavioral_scenario"]
        require(bool(scenario["id"]) and bool(scenario["area"]), f"{identity}: missing behavior scenario")
        module = plan["rust_module"]
        require(bool(module) and all(re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", part)
                                    for part in module.split("::")), f"{identity}: invalid Rust module")
        if kind != "class" or original["memory_size"]:
            require(bool(plan["entry_point"]), f"{identity}: missing executable entrypoint")
        else:
            require(plan["entry_point"] is None, f"{identity}: invented metadata-only script entrypoint")
        if review["status"] in ("compiled-body", "authored-empty"):
            require(plan["entry_point"] == review["entry_point"].removeprefix("crate::") and
                    module == review["rust_module"], f"{identity}: actual compiled symbol differs")
        counts[kind + "_nodes"] += 1
        counts["definitions_accounted"] += 1
        counts["label_entries"] += len(obligations["label_entries"])
        counts["latent_return_sites"] += obligations["latent_return_site_count"]
        counts["iterator_control_sites"] += len(obligations["iterator_control_sites"])
        if kind == "function":
            category = "native_functions" if definition["layout"]["function_flags"] & 0x400 else "nonnative_functions"
            per_class[owner_id][category] += 1
            per_wave[owner["wave"]][category] += 1
        elif kind == "state":
            per_class[owner_id]["states"] += 1
            per_wave[owner["wave"]]["states"] += 1
        else:
            require(owner["package_sha256"] == definition["package_sha256"] and
                    owner["export_index"] == definition["export_index"] and
                    owner["super"] == definition["super"], f"{identity}: class provenance differs")
    for identity, observed in per_class.items():
        for category in ("nonnative_functions", "native_functions", "states"):
            require(observed[category] == owners[identity][category], f"{identity}: declaring count differs")
    for wave, observed in per_wave.items():
        expected = classes["wave_counts"][wave]
        for category in ("nonnative_functions", "states"):
            require(observed[category] == expected[category], f"{wave}: denominator differs")
        require(observed["native_functions"] == expected["native_functions_assigned_to_G8"],
                f"{wave}: native adapter denominator differs")
    expected_resume = ledger["analysis"]["resume_obligation_counts"]
    for category in ("definitions_accounted", "class_nodes", "function_nodes", "state_nodes",
                     "label_entries", "latent_return_sites", "iterator_control_sites"):
        require(counts[category] == expected_resume[category], f"{category}: resume accounting differs")
    return dict(counts)


def rejection_witnesses(ledger, classes, units):
    missing = dict(units, definitions=units["definitions"][:-1])
    state_index = next(index for index, row in enumerate(units["definitions"]) if row["kind"] == "state")
    altered_rows = list(units["definitions"])
    altered = dict(altered_rows[state_index])
    obligations = dict(altered["legacy_resume_obligations"])
    obligations["original_node"] = dict(obligations["original_node"], script_sha256="0" * 64)
    altered["legacy_resume_obligations"] = obligations
    altered_rows[state_index] = altered
    forged_resume = dict(units, definitions=altered_rows)
    compiled_ids = {row["identity"] for row in ledger["definitions"]
                    if row["review"]["status"] in ("compiled-body", "authored-empty")}
    require(bool(compiled_ids), "no reviewed production body available for symbol tamper witness")
    compiled_index = next(index for index, row in enumerate(units["definitions"])
                          if row["identity"] in compiled_ids)
    wrong_symbol_rows = list(units["definitions"])
    wrong_symbol_rows[compiled_index] = dict(wrong_symbol_rows[compiled_index], entry_point="compiled_script::wrong_body")
    wrong_symbol = dict(units, definitions=wrong_symbol_rows)
    rejected = []
    for label, malformed in (("missing-declaration", missing), ("forged-original-resume-node", forged_resume),
                             ("wrong-production-body-symbol", wrong_symbol)):
        try:
            validate_ownership(ledger, classes, malformed)
        except ValueError as error:
            rejected.append({"case": label, "diagnostic": str(error)})
        else:
            raise ValueError(f"tampered ownership admitted: {label}")
    return rejected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("ledger", "unit-plan", "class-plan", "data-root", "source-root"):
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("--final", action="store_true", help="also reject every pending definition for final cutover")
    args = parser.parse_args()
    out = Path(os.environ["HP2_ARTIFACT_DIR"]) / f"inventory-{os.getpid()}"
    out.mkdir(parents=True, exist_ok=False)
    report = {"status": "FAIL", "final_requested": args.final,
              "qualification": "frozen declaration, reviewed binding and planned ownership/resume integrity; not campaign or no-VM acceptance"}
    try:
        ledger = json.loads(args.ledger.read_text())
        classes = json.loads(args.class_plan.read_text())
        units = json.loads(args.unit_plan.read_text())
        require(Path(ledger["data_root"]).resolve() == args.data_root.resolve(), "frozen data root differs")
        require(Path(classes["data_root"]).resolve() == args.data_root.resolve(), "class plan data root differs")
        require(Path(units["source_ledger"]).resolve() == args.ledger.resolve(), "unit plan points at another ledger")
        counts = validate_ownership(ledger, classes, units)
        rejected = rejection_witnesses(ledger, classes, units)
        sidecars = {}
        for name, expected in ledger["analysis"]["sidecars"].items():
            actual = file_sha(args.ledger.parent / name)
            require(actual == expected, f"analysis sidecar hash differs: {name}")
            sidecars[name] = actual
        command = [sys.executable, "-B", str(args.source_root / "Build/script_port.py"), "verify",
                   "--inventory", str(args.ledger), "--data-root", str(args.data_root),
                   "--layouts", ledger["layouts_path"], "--source-root", str(args.source_root),
                   "--output", str(out / "verified-ledger.json")]
        if args.final:
            command.append("--final")
        (out / "commands.txt").write_text(shlex.join(command) + "\n")
        # Release the large parsed ledger before the independent fresh package census.
        pending = Counter(row["review"]["status"] for row in ledger["definitions"])
        del ledger, classes, units
        with (out / "verify.log").open("w") as log:
            subprocess.run(command, cwd=args.source_root, stdout=log, stderr=subprocess.STDOUT, check=True)
        report.update(status="PASS", counts=counts, tamper_rejections=rejected, sidecars=sidecars,
                      review_status_counts=dict(pending),
                      input_sha256={str(path): file_sha(path) for path in (args.ledger, args.unit_plan, args.class_plan)})
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        report["error"] = str(error)
        raise
    finally:
        (out / "result.json").write_text(json.dumps(report, indent=2) + "\n")
        print(json.dumps({"status": report["status"], "artifact": str(out), "final_requested": args.final}))


if __name__ == "__main__":
    main()
