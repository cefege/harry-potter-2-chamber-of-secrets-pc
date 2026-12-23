#!/usr/bin/env python3
"""Aggregates the V5 path-coverage fields of the bulk differential.

Usage:
  ScriptCoverageReport.py REPORT.json [REPORT.json ...] [--search coverage-search.json ...]
                          [--backlog backlog.tsv] [--markdown table.md]

`REPORT.json` are `script-binding-differential/report.json` files written with HP2_COVERAGE_MAP set
(their per-binding `coverage` is the reference-run union over every seed that run). `--search` files
are `coverage-search.json` (coverage-guided search) whose `before`/`after` bindings give the
base-seed versus searched coverage. Per wave (G2 class ownership) the table lists bindings,
statements covered/total (statically unreachable), arms covered/total (unreachable) and fully
covered bindings. The backlog lists every reachable uncovered arm with the receiver fields and
parameters/locals feeding its condition: the targeted-scenario list for the waves.
"""
import argparse
import collections
import json
import sys


def blank():
    return collections.Counter()


def add(total, coverage):
    total["bindings"] += 1
    for key in ("statements_covered", "statements_total", "statements_unreachable", "arms_covered", "arms_total", "arms_unreachable"):
        total[key] += coverage[key]
    full = coverage["statements_covered"] + coverage["statements_unreachable"] >= coverage["statements_total"] \
        and coverage["arms_covered"] + coverage["arms_unreachable"] >= coverage["arms_total"]
    total["full"] += int(full)


def row(name, t):
    return (f"| {name} | {t['bindings']} | {t['statements_covered']}/{t['statements_total']} ({t['statements_unreachable']}) "
            f"| {t['arms_covered']}/{t['arms_total']} ({t['arms_unreachable']}) | {t['full']}/{t['bindings']} |")


def table(title, per_wave):
    lines = [f"### {title}", "", "| wave | bindings | statements covered/total (unreachable) | arms covered/total (unreachable) | fully covered |", "|---|---:|---:|---:|---:|"]
    grand = blank()
    for wave in sorted(per_wave):
        lines.append(row(wave, per_wave[wave]))
        grand.update(per_wave[wave])
    lines.append(row("**all**", grand))
    return "\n".join(lines), grand


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("reports", nargs="*")
    parser.add_argument("--search", action="append", default=[])
    parser.add_argument("--backlog")
    parser.add_argument("--markdown")
    args = parser.parse_args()
    out = []
    backlog = []
    if args.reports:
        per_wave = collections.defaultdict(blank)
        seen = {}
        for path in args.reports:
            with open(path, encoding="utf-8") as handle:
                report = json.load(handle)
            for binding in report["bindings"]:
                if "coverage" in binding:
                    seen[binding["binding"]] = binding
        for identity, binding in sorted(seen.items()):
            add(per_wave[binding["wave"]], binding["coverage"])
            for arm in binding["coverage"]["uncovered_arms"]:
                if not arm["statically_unreachable"]:
                    backlog.append((identity, binding["wave"], arm["offset"], arm["arm"], ",".join(arm["feeding"])))
        text, _ = table("Differential run coverage (reference run, all seeds of that run)", per_wave)
        out.append(text)
    for path in args.search:
        with open(path, encoding="utf-8") as handle:
            search = json.load(handle)
        for phase in ("before", "after"):
            per_wave = collections.defaultdict(blank)
            for binding in search["bindings"]:
                add(per_wave[binding["wave"]], binding[phase])
            text, _ = table(f"Search {phase} ({'base seeds' if phase == 'before' else 'base + accepted search seeds'}) - {path}", per_wave)
            out.append(text)
    print("\n\n".join(out))
    if args.markdown:
        with open(args.markdown, "w", encoding="utf-8") as handle:
            handle.write("\n\n".join(out) + "\n")
    if args.backlog:
        with open(args.backlog, "w", encoding="utf-8") as handle:
            handle.write("# binding\twave\toffset\tarm\tfeeding (f:field / l:local-or-parameter)\n")
            for entry in backlog:
                handle.write("\t".join(map(str, entry)) + "\n")
        print(f"{len(backlog)} reachable uncovered arms -> {args.backlog}", file=sys.stderr)


if __name__ == "__main__":
    main()
