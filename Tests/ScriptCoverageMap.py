#!/usr/bin/env python3
"""Emits the root-statement / branch-arm map the coverage differential measures against.

Usage: ScriptCoverageMap.py --audit source-operand-audit.json --ownership class-ownership.json --output statement-map.tsv

Offsets are the memory `position` of the token audit (what the VM's code pointer minus the
script base gives), and statements are exactly `statement_entry_offsets` of
`Build/script_semantic_graph.py`: root tokens (parent None) other than the label table. One
section per non-native function unit:

  U <identity> <wave>
  S <offset,...>                   every root statement
  D <offset,...>                   root statements with no static incoming edge (dead code)
  J <offset> <end> <target> <focus>  JumpIfNot: arm "fall" (next == end), arm "jump" (next == target)
  C <offset> <end> <target> <focus>  Case: one arm (matched, next == end); target 65535 is `default`
  I <offset> <end> <target> <focus>  foreach: arm "body" (the first body statement `end` ran) and arm
                                     "skip" (zero iterations: IteratorPop at `target` reached directly)
  A <offset,...>                   non-root offsets the VM reports as statements (the iterator
                                     expression the loop runs inside)

`focus` lists the names feeding the condition (the token subtree of the statement, the switch
selector for a Case, plus one-hop-closed assignments to locals it reads): `f:<field>` for
instance/default variables and `l:<local-or-parameter>`. Read-only on the audit; deterministic.
"""
import argparse
import hashlib
import json
import sys

DEFAULT = 65535
TERMINAL = {"ReturnToken", "StopToken"}
FIELD_KINDS = {"InstanceVariableToken", "DefaultVariableToken"}


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def unit_section(unit, wave):
    tokens = unit["tokens"]
    roots = [i for i, t in enumerate(tokens) if t["parent"] is None and t["kind"] != "LabelTableToken"]
    roots.sort(key=lambda i: tokens[i]["position"])
    index_of = {tokens[i]["position"]: n for n, i in enumerate(roots)}
    children = {}
    for i, t in enumerate(tokens):
        children.setdefault(t["parent"], []).append(i)

    def subtree(i):
        end = tokens[i]["end"]
        return [j for j, t in enumerate(tokens) if tokens[i]["position"] <= t["position"] < end]

    def names(indices):
        out = set()
        for j in indices:
            t = tokens[j]
            ref = t.get("object_reference")
            if ref and ref.get("identity"):
                last = ref["identity"].rsplit(".", 1)[-1]
                if t["kind"] in FIELD_KINDS:
                    out.add("f:" + last)
                elif t["kind"] == "LocalVariableToken":
                    out.add("l:" + last)
        return out

    # One-hop closure over `Local = <expr>` root statements.
    assigned = {}
    for i in roots:
        t = tokens[i]
        if t["kind"] in ("LetToken", "LetBoolToken"):
            kids = children.get(i, [])
            if kids and tokens[kids[0]]["kind"] == "LocalVariableToken":
                local = tokens[kids[0]].get("object_reference", {}).get("identity", "").rsplit(".", 1)[-1]
                assigned.setdefault("l:" + local, set()).update(names(subtree(i)))

    def focus(indices):
        seen = set(names(indices))
        work = [n for n in seen if n.startswith("l:")]
        while work:
            name = work.pop()
            for extra in assigned.get(name, ()):
                if extra not in seen:
                    seen.add(extra)
                    if extra.startswith("l:"):
                        work.append(extra)
        return ",".join(sorted(seen))

    edges = {n: [] for n in range(len(roots))}
    incoming = {n: 0 for n in range(len(roots))}
    last_switch = None
    arms = []
    aliases = []
    for n, i in enumerate(roots):
        t = tokens[i]
        kind = t["kind"]
        nxt = n + 1 if n + 1 < len(roots) else None
        target = index_of.get(t.get("control_target")) if "control_target" in t else None
        if kind in TERMINAL:
            succ = []
        elif kind == "JumpToken":
            succ = [target] if target is not None else []
        elif kind in ("JumpIfNotToken", "IteratorToken"):
            succ = [x for x in (nxt, target) if x is not None]
        elif kind == "CaseToken":
            succ = [x for x in (nxt, target if t["control_target"] != DEFAULT else None) if x is not None]
        else:
            succ = [nxt] if nxt is not None else []
        edges[n] = succ
        for s in succ:
            incoming[s] += 1
        if kind == "SwitchToken":
            last_switch = i
        if kind == "IteratorToken":
            arms.append(("I", t, focus(subtree(i))))
            kids = children.get(i, [])
            if kids:
                aliases.append(tokens[kids[0]]["position"])
        if kind == "JumpIfNotToken":
            arms.append(("J", t, focus(subtree(i))))
        elif kind == "CaseToken":
            selector = subtree(last_switch) if last_switch is not None else []
            arms.append(("C", t, focus(subtree(i) + selector)))
    reach = set()
    if roots:
        work = [0]
        while work:
            n = work.pop()
            if n in reach:
                continue
            reach.add(n)
            work.extend(edges[n])
    dead = [tokens[roots[n]]["position"] for n in range(len(roots)) if n not in reach]
    lines = [f"U\t{unit['identity']}\t{wave}",
             "S\t" + ",".join(str(tokens[i]["position"]) for i in roots),
             "D\t" + ",".join(map(str, dead)),
             "A\t" + ",".join(map(str, aliases))]
    for letter, t, names_text in arms:
        lines.append(f"{letter}\t{t['position']}\t{t['end']}\t{t['control_target']}\t{names_text}")
    return lines


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--audit", required=True)
    parser.add_argument("--ownership", required=True)
    parser.add_argument("--output", required=True)
    args = parser.parse_args()
    with open(args.audit, encoding="utf-8") as handle:
        audit = json.load(handle)
    with open(args.ownership, encoding="utf-8") as handle:
        ownership = json.load(handle)
    wave_of = {c["identity"]: c["wave"] for c in ownership["classes"]}
    out = [f"#audit_sha256\t{sha256(args.audit)}", f"#ownership_sha256\t{sha256(args.ownership)}"]
    units = 0
    for unit in sorted(audit["units"], key=lambda u: u["identity"]):
        if unit["kind"] != "function" or not unit["tokens"]:
            continue
        class_identity = ".".join(unit["identity"].split(".")[:2])
        out.extend(unit_section(unit, wave_of.get(class_identity, "unassigned")))
        units += 1
    with open(args.output, "w", encoding="utf-8") as handle:
        handle.write("\n".join(out) + "\n")
    print(f"{units} function units with bodies -> {args.output}", file=sys.stderr)


if __name__ == "__main__":
    main()
