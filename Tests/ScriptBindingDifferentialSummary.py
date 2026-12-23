#!/usr/bin/env python3
"""Summarises native_script_binding_differential report.json files (one per shard).

Usage: ScriptBindingDifferentialSummary.py <report.json> [<report.json> ...] [--extrapolate-to N]

Prints coverage, the mismatch list (binding, seed, first differing field), unavailable
bindings with reasons, bindings that never entered their target, the merged-catalog counts,
the per-kind input coverage (instances of each property kind across every parameter, return
and receiver field, with whether synthesis fills it before/after dynamic-array support) and
the measured wall cost extrapolated to a larger catalog. With several reports it verifies
that the shards are the complete set i/n and that together they select exactly the universe.
Reads only; never changes a report. Exit status 1 on any mismatch, never-entered binding or
incomplete shard set.
"""
import argparse
import collections
import json
import re
import sys

# Kinds the original synthesis (before dynamic-array support) left at their constructed value.
UNFILLED_BEFORE = re.compile(r"^(Dyn<.*>|Opaque:.*)$")
UNFILLED_AFTER = re.compile(r"^Opaque:.*$")


def kinds_of(binding):
    for note in binding.get("notes", []):
        if note.startswith("kinds: "):
            for item in note[len("kinds: "):].split():
                name, _, count = item.rpartition("=")
                yield name, int(count)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("reports", nargs="+")
    parser.add_argument("--extrapolate-to", type=int, default=5500)
    args = parser.parse_args()
    reports = []
    for path in args.reports:
        with open(path, encoding="utf-8") as handle:
            reports.append(json.load(handle))
    failed = False

    shards = [r.get("shard", "0/1") for r in reports]
    counts = {s.split("/")[1] for s in shards}
    if len(counts) != 1:
        print(f"INCOMPLETE: mixed shard counts {shards}")
        failed = True
    else:
        total = int(counts.pop())
        have = sorted(int(s.split("/")[0]) for s in shards)
        if have != list(range(total)):
            print(f"INCOMPLETE: shards present {have} of {total}")
            failed = True
    catalog = reports[0].get("catalog", {})
    selected = sum(r["bindings_selected"] for r in reports)
    if catalog:
        print(f"catalog: universe {catalog['universe']} (core {catalog['core']}, aot {catalog['aot']}, "
              f"handwritten {catalog['handwritten']}); production_script_bindings() {catalog['production_merged']}; "
              f"selected across {len(reports)} report(s) = {selected}")
        if len(reports) > 1 and selected != catalog["universe"]:
            print("INCOMPLETE: selected bindings differ from the merged-catalog universe")
            failed = True

    bindings = [b for r in reports for b in r["bindings"]]
    covered = [b for b in bindings if b["status"] == "covered"]
    unavailable = [b for b in bindings if b["status"] == "unavailable"]
    mismatches = [m for r in reports for m in r["mismatches"]]
    never = [n for r in reports for n in r["bindings_never_entered"]]
    print(f"labels={','.join(r['label'] for r in reports)} shards={','.join(shards)} seeds={reports[0]['seeds']} "
          f"selected={selected} covered={len(covered)} unavailable={len(unavailable)} "
          f"cases={sum(r['cases_run'] for r in reports)} entering_target={sum(r['cases_entering_target'] for r in reports)} "
          f"mismatches={len(mismatches)}")
    for m in mismatches:
        print(f"MISMATCH {m['kind']}: {m['binding']} seed={m['seed']}: {m['first_differing_field']}")
    for b in unavailable:
        print(f"UNAVAILABLE {b['binding']}: {b['reason']}")
    for name in never:
        print(f"NEVER-ENTERED {name}")
    errors = sum(b["error_returns"] for b in covered)
    fields = sum(b["fields_compared"] for b in covered)
    print(f"error-returning cases (both modes equal)={errors} fields compared (production side)={fields}")

    instances = collections.Counter()
    bound = collections.Counter()
    for b in covered:
        for name, count in kinds_of(b):
            instances[name] += count
            bound[name] += 1
    if instances:
        print("input kinds (instances / bindings / filled before -> after dynamic-array synthesis):")
        for name in sorted(instances):
            before = "unfilled" if UNFILLED_BEFORE.match(name) else "filled"
            after = "unfilled" if UNFILLED_AFTER.match(name) else "filled"
            print(f"  {name:32} {instances[name]:6} {bound[name]:5}  {before} -> {after}")
        total = sum(instances.values())
        unfilled_before = sum(c for n, c in instances.items() if UNFILLED_BEFORE.match(n))
        unfilled_after = sum(c for n, c in instances.items() if UNFILLED_AFTER.match(n))
        print(f"  unfilled input leaves: before {unfilled_before}/{total}, after {unfilled_after}/{total}")

    wall_s = max(r["wall_ms"] for r in reports) / 1000.0
    work_s = sum(r["wall_ms"] for r in reports) / 1000.0
    startup_s = sum(r["owner_startup_ms_total_both_modes"] for r in reports) / 1000.0
    chunks = sum(max(r["chunks"], 1) for r in reports)
    per_binding = work_s / max(len(covered), 1)
    print(f"wall: slowest report {wall_s:.1f}s, sum {work_s:.1f}s; owner startup (both modes, summed) {startup_s:.1f}s "
          f"over {chunks} chunk pairs -> {startup_s / chunks / 2:.2f}s per owner")
    n = args.extrapolate_to
    total_s = per_binding * n
    print(f"measured wall per binding {per_binding * 1000:.0f} ms (both modes in parallel, startup included) -> "
          f"{n} bindings: {total_s / 60:.1f} min serial; per shard of k: {total_s / 60 / 2:.1f} min (k=2), "
          f"{total_s / 60 / 3:.1f} min (k=3), {total_s / 60 / 4:.1f} min (k=4)")
    return 1 if (mismatches or never or failed) else 0


if __name__ == "__main__":
    sys.exit(main())
