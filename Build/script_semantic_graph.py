#!/usr/bin/env python3
"""Offline, conservative graph evidence for the retail script migration.

The graph is not a program and does not decide dispatch or accept recovered semantics.
"""
from __future__ import annotations

from collections import defaultdict
import hashlib
from pathlib import Path
import re

import package79_reference as package
import script_source_audit as source_audit
from script_port import engine_name_key


class SemanticGraphError(ValueError):
    pass


def _fail(context, message):
    raise SemanticGraphError(f"{context}: {message}")


def _index(items, description):
    result = {}
    for item in items:
        identity = item.get("identity")
        if not isinstance(identity, str) or not identity:
            _fail(description, "missing identity")
        key = engine_name_key(identity)
        if key in result:
            _fail(description, f"duplicate or conflicting identity {identity}")
        result[key] = item
    return result


def _rust_component(text):
    text = re.sub(r"([A-Z]+)([A-Z][a-z])", r"\1_\2", text)
    return re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", text).lower()


def _site(token):
    return {"kind": token["kind"], "offset": token["position"],
            "end_offset": token["position"] + token["size"],
            "serialized_offset": token["storage_position"],
            "serialized_size": token["storage_size"]}


def analyze(census: dict, data_root: Path, unit_audit: dict) -> dict:
    if census.get("schema_version") != 1 or unit_audit.get("schema_version") != 1:
        _fail("input", "unsupported census or token audit schema")
    if unit_audit.get("failed_units") != 0:
        _fail("input", "source token audit contains failed units")
    root = Path(data_root).resolve(strict=True)
    if root != Path(census["data_root"]).resolve(strict=True):
        _fail("input", "data root differs from census")
    definitions = _index(census["definitions"], "definitions")
    units = _index(unit_audit["units"], "token units")
    if definitions.keys() != units.keys():
        _fail("input", f"definition/token identity mismatch: missing {sorted(definitions.keys() - units.keys())[:8]}, extra {sorted(units.keys() - definitions.keys())[:8]}")
    containers = {}
    for container in census["containers"]:
        path = container["path"]
        if path in containers:
            _fail(path, "duplicate container path")
        containers[path] = container

    by_name = defaultdict(list)
    natives = defaultdict(list)
    function_replication = defaultdict(lambda: defaultdict(list))
    for definition in definitions.values():
        if definition["kind"] == "function":
            by_name[engine_name_key(definition["identity"].rsplit(".", 1)[-1])].append(definition["identity"])
            terminal = definition["function_terminal"]
            if "rep_offset" in terminal:
                function_replication[engine_name_key(definition["outer"])][terminal["rep_offset"]].append(definition["identity"])
            if terminal["native_index"]:
                if not terminal["function_flags"] & 0x400:
                    _fail(definition["identity"], "indexed function lacks native flag")
                natives[terminal["native_index"]].append({"identity": definition["identity"],
                    "friendly_name": definition["original_script"]["header"]["friendly_name"],
                    "function_terminal": terminal, "layout": definition["layout"]})
    for values in by_name.values():
        values.sort(key=engine_name_key)
    for values in natives.values():
        values.sort(key=lambda x: engine_name_key(x["identity"]))

    parsed_packages = {}
    unknowns = []
    inheritance = []
    output = []
    resume_counts = defaultdict(int)
    dynamic_names = {engine_name_key(n) for n in ("DynamicLoadObject", "GotoState", "GotoLabel", "ConsoleCommand", "Console", "Exec", "Command")}
    for key, definition in definitions.items():
        identity = definition["identity"]
        unit = units[key]
        kind = definition["kind"]
        if kind not in ("class", "state", "function"):
            _fail(identity, f"unsupported definition kind {kind}")
        if unit.get("kind") != kind or unit.get("export_index") != definition["export_index"]:
            _fail(identity, "token unit does not match export")
        if "error" in unit:
            _fail(identity, f"token extraction failed: {unit['error']}")
        relative = definition["package_path"]
        if engine_name_key(unit.get("package")) != engine_name_key(containers.get(relative, {}).get("package")):
            _fail(identity, "token unit package differs from census")
        if relative not in parsed_packages:
            if relative not in containers:
                _fail(identity, "package absent from census containers")
            file_path = (root / relative).resolve(strict=True)
            if not file_path.is_relative_to(root):
                _fail(identity, "package path escapes data root")
            data = file_path.read_bytes()
            digest = hashlib.sha256(data).hexdigest()
            if digest != containers[relative]["sha256"]:
                _fail(identity, "package hash differs from census")
            parsed_packages[relative] = (data, package.PackageReader(relative, data).parse(), digest)
        data, parsed, digest = parsed_packages[relative]
        if digest != definition["package_sha256"]:
            _fail(identity, "definition package hash differs from census")
        original = definition["original_script"]
        span = original["span"]
        if span is None:
            _fail(identity, "original script span is unresolved")
        code = memoryview(data)[span["offset"]:span["offset"] + span["size"]]
        if len(code) != span["size"] or hashlib.sha256(code).hexdigest() != original["sha256"]:
            _fail(identity, "original script span/hash mismatch")
        if unit["script_size"] != len(code) or unit["memory_size"] != original["memory_size"]:
            _fail(identity, "token unit script dimensions mismatch")
        if unit["script_offset"] != span["offset"] - definition["serialized_export"]["offset"]:
            _fail(identity, "token unit script offset mismatch")
        tokens = unit["tokens"]
        if bool(tokens) != bool(code):
            _fail(identity, "token/body presence mismatch")
        rows, children, stack = [], defaultdict(list), []
        seen_positions = set()
        for index, token in enumerate(tokens):
            position, size = token["position"], token["size"]
            start, stored = token["storage_position"], token["storage_size"]
            context = f"{identity}@{position}"
            if position in seen_positions or (rows and position <= rows[-1]["end_start"]):
                _fail(context, "duplicate or nonmonotonic token position")
            seen_positions.add(position)
            if size <= 0 or position < 0 or position + size > original["memory_size"]:
                _fail(context, "invalid token memory extent")
            tk = token["kind"]
            # UELib points at the second byte of an extended native prefix.
            if tk == "NativeFunctionToken":
                if index + 1 >= len(tokens):
                    _fail(context, "native call missing terminator")
                width = tokens[index + 1]["position"] - position
                native = token["native_index"]
                if width == 1 and 0x70 <= native <= 0xff:
                    expected = bytes([native])
                elif width == 2 and 0 <= native < 4096:
                    expected = bytes([0x60 + (native >> 8), native & 255])
                else:
                    _fail(context, "invalid native prefix")
                start -= width - 1
                stored += width - 1
                if bytes(code[start:start + width]) != expected:
                    _fail(context, "native prefix differs from original bytes")
            elif start < 0 or start >= len(code) or code[start] != token["opcode"]:
                _fail(context, "opcode differs from original bytes")
            if start < 0 or stored <= 0 or start + stored > len(code):
                _fail(context, "invalid serialized token extent")
            expected_kind = source_audit.RETAIL_OPCODES.get(token["opcode"]) if tk != "NativeFunctionToken" else tk
            if expected_kind != tk:
                unknowns.append({"unit": identity, "offset": position, "kind": "unknown_token_class", "observed": tk, "opcode": token["opcode"], "profile_kind": expected_kind})
            while stack and position >= rows[stack[-1]]["end"]:
                stack.pop()
            parent = stack[-1] if stack else None
            if parent is not None:
                if position + size > rows[parent]["end"]:
                    _fail(context, "crossing token expression extents")
                children[parent].append(index)
            row = {**_site(token), "serialized_offset": start, "serialized_size": stored,
                   "end": position + size, "end_start": position, "parent": parent}
            cursor = package.Cursor(code, identity, start + 1, "graph operand")
            if tk in source_audit.OBJECT_OPERANDS:
                ref = cursor.compact_index()
                if not -len(parsed.imports) <= ref <= len(parsed.exports):
                    _fail(context, "object operand outside package tables")
                row["object_reference"] = {"ref": ref, "identity": parsed.resolver.ref_path(ref)}
            if tk in source_audit.NAME_OPERANDS:
                ref = cursor.compact_index()
                if not 0 <= ref < len(parsed.names):
                    _fail(context, "name operand outside package table")
                text = parsed.names[ref].text
                observed = token["name"] if tk == "NameConstToken" else token["function_name"]
                if engine_name_key(text) != engine_name_key(observed):
                    _fail(context, "name operand differs from original package")
                row["name_reference"] = {"index": ref, "text": text}
            # Retain raw exporter operands, including literal bit patterns and string units.
            row["raw_operands"] = {k: v for k, v in token.items() if k not in ("kind", "position", "size", "storage_position", "storage_size")}
            rows.append(row)
            stack.append(index)
        if rows and max(r["end"] for r in rows) != original["memory_size"]:
            _fail(identity, "token extent differs from original memory size")

        def evidence(index):
            r = rows[index]
            return {k: v for k, v in r.items() if k not in ("parent", "end", "end_start")}

        def subtree(index):
            end = rows[index]["end"]
            result = []
            for j in range(index, len(rows)):
                if rows[j]["offset"] >= end:
                    break
                result.append(evidence(j))
            return result

        calls, references, dynamics, latent = [], [], [], []
        for index, row in enumerate(rows):
            tk = row["kind"]
            if "object_reference" in row or "name_reference" in row:
                references.append(evidence(index))
            if tk == "GotoLabelToken":
                dynamics.append({"site": evidence(index), "operation": "GotoLabelToken", "operand_evidence": [subtree(i) for i in children[index]], "target_domain": "unresolved"})
            if tk not in source_audit.CALL_TOKENS:
                if "FunctionToken" in tk:
                    unknowns.append({"unit": identity, "offset": row["offset"], "kind": "unknown_call_class", "token_kind": tk})
                continue
            direct = children[index]
            if not direct or rows[direct[-1]]["kind"] != "EndFunctionParmsToken":
                _fail(f"{identity}@{row['offset']}", "call lacks direct parameter terminator")
            arguments = [subtree(i) for i in direct[:-1]]
            receiver = []
            ancestor = row["parent"]
            while ancestor is not None:
                enclosing = rows[ancestor]
                if enclosing["kind"] in ("ContextToken", "ClassContextToken"):
                    operands = children[ancestor]
                    if len(operands) != 2:
                        _fail(identity, "context does not contain receiver and expression")
                    receiver.append({"context": evidence(ancestor), "receiver": subtree(operands[0]),
                                     "call_in_context_expression": rows[operands[1]]["offset"] <= row["offset"] < rows[operands[1]]["end"]})
                ancestor = enclosing["parent"]
            target_names = []
            if tk == "FinalFunctionToken":
                dispatch = "exact-final"
                ref = row["object_reference"]
                target = definitions.get(engine_name_key(ref["identity"])) if ref["identity"] else None
                if target is None or target["kind"] != "function":
                    unknowns.append({"unit": identity, "offset": row["offset"], "kind": "missing_exact_identity", "operand": ref})
                else:
                    target_names = [target["identity"]]
                operand = ref
            elif tk == "NativeFunctionToken":
                dispatch = "indexed-native"
                native_index = row["raw_operands"]["native_index"]
                declarations = natives.get(native_index, [])
                target_names = [d["identity"] for d in declarations]
                operand = {"native_index": native_index, "observed_name": row["raw_operands"].get("native_name"), "observed_type": row["raw_operands"].get("native_type"), "observed_precedence": row["raw_operands"].get("native_precedence")}
                if not declarations:
                    unknowns.append({"unit": identity, "offset": row["offset"], "kind": "missing_native_declaration", "native_index": native_index})
                observed_name = operand["observed_name"]
                for declaration in declarations:
                    terminal = declaration["function_terminal"]
                    flags = terminal["function_flags"]
                    declared_type = ("Function" if not flags & 0x1000 else
                                     "PreOperator" if flags & 0x10 else
                                     "PostOperator" if terminal["operator_precedence"] == 0 else "Operator")
                    if (engine_name_key(declaration["friendly_name"]) != engine_name_key(observed_name)
                            or declared_type != operand["observed_type"]
                            or terminal["operator_precedence"] != operand["observed_precedence"]):
                        unknowns.append({"unit": identity, "offset": row["offset"],
                                         "kind": "conflicting_native_metadata",
                                         "native_index": native_index,
                                         "declaration": declaration["identity"], "observed": operand})
            else:
                dispatch = "global-name" if tk == "GlobalFunctionToken" else "virtual-name"
                operand = row["name_reference"]
                target_names = by_name.get(engine_name_key(operand["text"]), [])
                if not target_names:
                    unknowns.append({"unit": identity, "offset": row["offset"], "kind": "missing_named_candidates", "operand": operand})
            candidate_defs = [definitions[engine_name_key(t)] for t in target_names]
            call = {"site": evidence(index), "dispatch": dispatch, "operand": operand,
                    "candidate_target_identities": target_names,
                    "candidate_policy": "exact operand" if dispatch == "exact-final" else "all declarations for index; runtime binding unverified" if dispatch == "indexed-native" else "all same-name declarations across corpus; receiver and state not narrowed",
                    "receiver_context": receiver, "argument_evidence": arguments,
                    "scope_outer": definition["outer"], "legacy_after_call": row["end"],
                    "resolution_reviewed": False}
            calls.append(call)
            if any(d["function_terminal"]["function_flags"] & 8 for d in candidate_defs):
                latent.append({"call_offset": row["offset"], "possible_resume_offset": row["end"], "candidate_identities": target_names, "resume_verified": False})
            names = [d["identity"].rsplit(".", 1)[-1] for d in candidate_defs]
            if tk in ("VirtualFunctionToken", "GlobalFunctionToken"):
                names.append(operand["text"])
            if any(engine_name_key(n) in dynamic_names for n in names) or any(d["function_terminal"]["function_flags"] & 0x200 for d in candidate_defs):
                dynamics.append({"site": evidence(index), "operation_names": sorted(set(names)), "dispatch": dispatch,
                                 "operand_evidence": arguments, "candidate_target_identities": target_names,
                                 "target_domain": "unresolved; literal operands do not establish the complete domain"})

        layout = definition["layout"]
        if definition["super"] is not None:
            parent = definition["super"]
            resolved = definitions.get(engine_name_key(parent))
            inheritance.append({"kind": kind, "identity": identity, "super_operand": parent,
                                "canonical_super": resolved["identity"] if resolved and resolved["kind"] == kind else None})
            if not resolved or resolved["kind"] != kind:
                unknowns.append({"unit": identity, "kind": "unresolved_inheritance", "super": parent})
        regions = defaultdict(lambda: {"property_identities": [], "function_identities": []})
        if kind == "class":
            for field in layout["fields"]:
                if field.get("rep_offset") is not None:
                    regions[field["rep_offset"]]["property_identities"].append(field["identity"])
            for offset, functions in function_replication.get(key, {}).items():
                regions[offset]["function_identities"] = functions
        by_offset = {row["offset"]: row for row in rows}
        replication = [{"offset": offset, **members,
                        "token_boundary_observed": offset in seen_positions,
                        "root_token_end": by_offset[offset]["end"] if offset in by_offset else None,
                        "semantic_review_accepted": False}
                       for offset, members in sorted(regions.items())]
        scope = definition["outer"]
        outer_definition = definitions.get(engine_name_key(scope))
        state_scope = outer_definition["identity"] if outer_definition and outer_definition["kind"] == "state" else (identity if kind == "state" else None)
        components = identity.split(".")
        modules = ["compiled_script", components[0].lower()]
        modules.extend("class_" + _rust_component(x) for x in components[1:2])
        modules.extend("state_" + _rust_component(x) for x in components[2:-1])
        rust = {"crate": "hp2-core" if components[0] == "Core" else "hp2-engine",
                "module": "::".join(modules),
                "entrypoint": ("function_" if kind == "function" else "state_") + _rust_component(components[-1]) if kind != "class" else None,
                "status": "readable naming proposal; no implementation or semantic acceptance"}
        labels = layout.get("labels", [])
        label_bindings = []
        for label in labels:
            target = by_offset.get(label["offset"])
            label_bindings.append({**label, "token_boundary_observed": target is not None,
                "serialized_offset": target["serialized_offset"] if target is not None else None,
                "root_statement": target is not None and target["parent"] is None})
        resume = {
            "owner_kind": kind, "state_scope": state_scope,
            "original_node": {"identity": identity, "export_index": definition["export_index"],
                              "script_sha256": original["sha256"]},
            "label_entries": label_bindings,
            "statement_entry_offsets": [r["offset"] for r in rows
                                        if r["parent"] is None and r["kind"] != "LabelTableToken"],
            "iterator_control_sites": [evidence(i) for i, r in enumerate(rows)
                if r["kind"] in ("IteratorToken", "IteratorNextToken", "IteratorPopToken")],
            "latent_return_evidence_field": "latent_call_evidence",
            "latent_return_site_count": len(latent),
            "dynamic_transition_evidence_field": "dynamic_target_sites",
            "stopped_or_null_code": "must preserve canonical node/state metadata without an active code pointer",
            "candidate_boundary_evidence_field": "possible_resume_offsets" if kind == "state" else None,
            "native_mapping_accepted": False,
            "scope": "Offline original-node obligations only. Function saved-state eligibility and legal suspension points require lifecycle review; token boundaries are not native continuation IDs or accepted legacy save mappings.",
        }
        resume_counts["definitions_accounted"] += 1
        resume_counts[kind + "_nodes"] += 1
        resume_counts["label_entries"] += len(label_bindings)
        resume_counts["labels_without_token_boundary"] += sum(not x["token_boundary_observed"] for x in label_bindings)
        resume_counts["latent_return_sites"] += len(latent)
        resume_counts["iterator_control_sites"] += len(resume["iterator_control_sites"])
        output.append({"identity": identity, "kind": kind, "package_path": relative,
            "package_sha256": digest, "export_index": definition["export_index"], "outer": scope,
            "super": definition["super"], "object_flags": definition["object_flags"],
            "function_terminal": definition["function_terminal"], "original_script": original,
            "layout": {k: v for k, v in layout.items() if k not in ("functions", "states", "inherited_defaults")},
            "state_scope": state_scope, "callsites": calls, "references": references,
            "dynamic_target_sites": dynamics, "latent_call_evidence": latent,
            "labels": layout.get("labels", []), "replication_regions": replication,
            "label_table_tokens": [evidence(i) for i, row in enumerate(rows) if row["kind"] == "LabelTableToken"],
            "class_label_status": "class label table entries not resolved by layout" if kind == "class" and any(r["kind"] == "LabelTableToken" for r in rows) else None,
            "possible_resume_offsets": sorted({r["offset"] for r in rows} | {r["end"] for r in rows}) if kind == "state" else [],
            "resume_offsets_status": "unverified token boundaries, not a complete save-position map",
            "resume_obligations": resume,
            "rust_proposal": rust, "implementation_owner": None, "behavioral_scenario": None,
            "recovery_diagnostics": {"status": "pending", "source": unit.get("source"), "source_sha256": unit.get("source_sha256")},
            "state_save_resume_scenario": None, "semantic_review_accepted": False})
    return {"schema_version": 1, "provenance": {"data_root": str(root), "layouts_path": census.get("layouts_path"),
            "layouts_sha256": census.get("layouts_sha256"), "token_source": "original-token unit audit and frozen package operands",
            "package_hashes_verified": True}, "definitions": output, "inheritance_edges": inheritance,
            "native_index_declarations": {str(k): v for k, v in sorted(natives.items())},
            "unknowns": unknowns, "completion": {"definition_count": len(output), "unknown_count": len(unknowns),
            "graph_resolution": "conservative and pending review", "dynamic_domains": "incomplete",
            "replication_regions": "property and function offsets with token root extents; condition semantics require review",
            "resume_obligation_counts": dict(sorted(resume_counts.items())),
            "save_resume_mappings": "unverified", "semantic_review_accepted": False},
            "semantic_review_accepted": False}
