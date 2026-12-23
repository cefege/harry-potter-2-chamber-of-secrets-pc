#!/usr/bin/env python3
"""Offline operand evidence for the retail migration; never emits executable code."""
from __future__ import annotations

import collections
import hashlib
import json
from pathlib import Path
import re
import struct

import package79_reference as package


class AuditError(ValueError):
    pass


def name_key(text):
    return text.translate(str.maketrans("abcdefghijklmnopqrstuvwxyz", "ABCDEFGHIJKLMNOPQRSTUVWXYZ"))


def require(condition, context, message):
    if not condition:
        raise AuditError(f"{context}: {message}")


OBJECT_OPERANDS = {
    "LocalVariableToken", "InstanceVariableToken", "DefaultVariableToken",
    "NativeParameterToken", "StructMemberToken", "FinalFunctionToken",
    "ObjectConstToken", "DynamicCastToken", "MetaClassCastToken", "StructCmpEqToken", "StructCmpNeToken",
}
NAME_OPERANDS = {"NameConstToken", "VirtualFunctionToken", "GlobalFunctionToken"}
CONTROL_OPERANDS = {"JumpToken", "JumpIfNotToken", "CaseToken", "IteratorToken"}
CALL_TOKENS = {"NativeFunctionToken", "FinalFunctionToken", "VirtualFunctionToken", "GlobalFunctionToken"}

# Independent retail-profile check on the pinned exporter's token classification.
# These are audit metadata only: no evaluator or runtime consumer exists here.
RETAIL_OPCODES = {
    0x00: "LocalVariableToken", 0x01: "InstanceVariableToken", 0x02: "DefaultVariableToken",
    0x04: "ReturnToken", 0x05: "SwitchToken", 0x06: "JumpToken", 0x07: "JumpIfNotToken",
    0x08: "StopToken", 0x09: "AssertToken", 0x0A: "CaseToken", 0x0B: "NothingToken",
    0x0C: "LabelTableToken", 0x0D: "GotoLabelToken", 0x0E: "EatStringToken", 0x0F: "LetToken",
    0x10: "DynamicArrayElementToken", 0x11: "NewToken", 0x12: "ClassContextToken",
    0x13: "MetaClassCastToken", 0x14: "LetBoolToken", 0x16: "EndFunctionParmsToken",
    0x17: "SelfToken", 0x18: "SkipToken", 0x19: "ContextToken", 0x1A: "ArrayElementToken",
    0x1B: "VirtualFunctionToken", 0x1C: "FinalFunctionToken", 0x1D: "IntConstToken",
    0x1E: "FloatConstToken", 0x1F: "StringConstToken", 0x20: "ObjectConstToken",
    0x21: "NameConstToken", 0x22: "RotationConstToken", 0x23: "VectorConstToken",
    0x24: "ByteConstToken", 0x25: "IntZeroToken", 0x26: "IntOneToken", 0x27: "TrueToken",
    0x28: "FalseToken", 0x29: "NativeParameterToken", 0x2A: "NoObjectToken",
    0x2C: "IntConstByteToken", 0x2D: "BoolVariableToken", 0x2E: "DynamicCastToken",
    0x2F: "IteratorToken", 0x30: "IteratorPopToken", 0x31: "IteratorNextToken",
    0x32: "StructCmpEqToken", 0x33: "StructCmpNeToken", 0x34: "UnicodeStringConstToken",
    0x36: "StructMemberToken", 0x37: "DynamicArrayLengthToken", 0x39: "GlobalFunctionToken",
}
RETAIL_OPCODES.update(dict.fromkeys(range(0x3A, 0x47), "Hp2InlineCast"))
RETAIL_OPCODES.update(dict.fromkeys(range(0x47, 0x5A), "PrimitiveInlineCastToken"))
RETAIL_OPCODES[0x5A] = "Hp2InlineCast"


def native_declarations(definitions):
    result = collections.defaultdict(list)
    for definition in definitions:
        if definition["kind"] != "function":
            continue
        terminal = definition["function_terminal"]
        if terminal["native_index"]:
            flags = terminal["function_flags"]
            require(flags & 0x400, definition["identity"], "indexed declaration lacks Native flag")
            kind = "Function" if not flags & 0x1000 else "PreOperator" if flags & 0x10 else "PostOperator" if terminal["operator_precedence"] == 0 else "Operator"
            result[terminal["native_index"]].append({
                "identity": definition["identity"],
                "name": definition["original_script"]["header"]["friendly_name"],
                "type": kind, "precedence": terminal["operator_precedence"], "flags": flags,
            })
    return result


def audit_unit(unit, definition, code, parsed, natives, source_root):
    identity = definition["identity"]
    require(unit["kind"] == definition["kind"] and unit["export_index"] == definition["export_index"], identity, "unit/export mismatch")
    require(unit["script_size"] == len(code) and unit["memory_size"] == definition["original_script"]["memory_size"], identity, "script size mismatch")
    require(unit["script_offset"] == definition["original_script"]["span"]["offset"] - definition["serialized_export"]["offset"], identity, "export-relative script offset mismatch")
    require("error" not in unit, identity, "exporter recorded a unit failure")
    source = (source_root / unit["source"]).resolve(strict=True)
    require(source.is_relative_to(source_root), identity, "source path leaves recovery directory")
    content = source.read_bytes()
    require(hashlib.sha256(content).hexdigest() == unit["source_sha256"], identity, "source hash mismatch")
    require(not re.search(rb"__NFUN_\d+__", content), identity, "unresolved native placeholder in source")
    diagnostics = [{"line": n, "text": line} for n, line in enumerate(content.decode("utf-8").splitlines(), 1)
                   if "MISMATCHING" in line or re.search(r"invalid\s+token|malformed\s+operator", line, re.I)]
    tokens = unit["tokens"]
    positions = {token["position"] for token in tokens}
    require(len(positions) == len(tokens), identity, "duplicate decoded token position")
    require(bool(tokens) == bool(code), identity, "empty/nonempty token/body mismatch")
    if tokens:
        require(max(t["position"] + t["size"] for t in tokens) == unit["memory_size"], identity, "decoded extent mismatch")
    rows, roots, stack, children = [], [], [], collections.defaultdict(list)
    for index, token in enumerate(tokens):
        context = f"{identity}@{token['position']}"
        pc, size = token["position"], token["size"]
        start, stored = token["storage_position"], token["storage_size"]
        kind = token["kind"]
        if kind == "NativeFunctionToken":
            require(index + 1 < len(tokens), context, "native lacks parameter terminator")
            width = tokens[index + 1]["position"] - pc
            require(width in (1, 2), context, "invalid native header width")
            # Pinned UELib reports an extended native's last opcode byte as its
            # StoragePosition. Preserve its observation and normalize only here.
            start -= width - 1
            stored += width - 1
            native = token["native_index"]
            require((width == 1 and 0x70 <= native <= 0xFF) or (width == 2 and 0 <= native < 4096), context, "invalid native encoding")
            expected = bytes([native]) if width == 1 else bytes([0x60 + (native >> 8), native & 255])
            require(code[start:start + width] == expected, context, "native prefix differs from frozen bytes")
            candidates = natives.get(native, [])
            require(bool(candidates), context, "native index has no actual declaration")
            require(all(name_key(c["name"]) == name_key(token["native_name"]) and c["type"] == token["native_type"] and c["precedence"] == token["native_precedence"] for c in candidates), context, "native name/type/precedence mismatch")
        else:
            require(0 <= start < len(code) and code[start] == token["opcode"], context, "opcode differs from frozen bytes")
            require(RETAIL_OPCODES.get(code[start]) == kind, context, "token classification differs from retail opcode profile")
        require(0 <= pc and size > 0 and pc + size <= unit["memory_size"], context, "decoded span outside script")
        require(0 <= start and stored > 0 and start + stored <= len(code), context, "serialized span outside script")
        if rows:
            require(pc > rows[-1]["position"], context, "nonmonotonic token order")
        while stack and pc >= rows[stack[-1]]["end"]:
            stack.pop()
        parent = stack[-1] if stack else None
        if parent is not None:
            require(pc + size <= rows[parent]["end"], context, "crossing expression extents")
            children[parent].append(index)
        else:
            roots.append(index)
        row = {"kind": kind, "opcode": code[start], "position": pc, "end": pc + size,
               "serialized_offset": start, "serialized_size": stored, "parent": parent}
        cursor = package.Cursor(code, identity, start + 1, "script operand")
        if kind in OBJECT_OPERANDS:
            ref = cursor.compact_index()
            require(-len(parsed.imports) <= ref <= len(parsed.exports), context, "object reference outside tables")
            path = parsed.resolver.ref_path(ref)
            row["object_reference"] = {"ref": ref, "identity": path}
            if kind == "FinalFunctionToken":
                require(path is not None, context, "null final function reference")
        elif kind in NAME_OPERANDS:
            ref = cursor.compact_index()
            require(0 <= ref < len(parsed.names), context, "name reference outside table")
            text = parsed.names[ref].text
            observed = token["name"] if kind == "NameConstToken" else token["function_name"]
            require(name_key(text) == name_key(observed), context, "name operand mismatch")
            row["name_reference"] = {"index": ref, "text": text}
        elif kind == "FloatConstToken":
            value = cursor.u32()
            require(value == token["f32_bits"], context, "f32 bits mismatch")
            row["f32_bits"] = value
        elif kind == "IntConstToken":
            value = cursor.i32()
            require(value == token["value"], context, "int constant mismatch")
            row["value"] = value
        elif kind in ("ByteConstToken", "IntConstByteToken"):
            value = cursor.u8()
            if "value" in token:
                require(value == token["value"], context, "byte constant mismatch")
            row["value"] = value
        elif kind in ("VectorConstToken", "RotationConstToken"):
            row["component_bits"] = [cursor.u32() for _ in range(3)]
        elif kind == "StringConstToken":
            raw = code[start + 1:start + stored]
            require(bool(raw) and raw[-1] == 0 and list(raw[:-1]) == token["utf16_units"], context, "ANSI literal units mismatch")
            row["units"] = token["utf16_units"]
        elif kind == "SkipToken":
            row["skip_bytes"] = cursor.u16()
        elif kind == "SwitchToken":
            row["selector_size"] = cursor.u8()
        elif kind == "AssertToken":
            row["source_line"] = cursor.u16()
        if kind in CONTROL_OPERANDS:
            offset = start + stored - 2 if kind == "IteratorToken" else start + 1
            value = struct.unpack_from("<H", code, offset)[0]
            require(value == token["code_offset"], context, "control target bits mismatch")
            require((kind == "CaseToken" and value == 0xFFFF) or value in positions, context, "control target is not an instruction boundary")
            row["control_target"] = value
        if kind == "NativeFunctionToken":
            row["call"] = {"dispatch": "native-index", "native_index": token["native_index"],
                           "metadata_targets": [c["identity"] for c in candidates],
                           "latent": any(c["flags"] & 8 for c in candidates), "runtime_owner_verified": False}
        elif kind == "FinalFunctionToken":
            row["call"] = {"dispatch": "final", "target": path}
        elif kind in ("VirtualFunctionToken", "GlobalFunctionToken"):
            dispatch = "global" if kind == "GlobalFunctionToken" else "virtual"
            row["call"] = {"dispatch": dispatch, "name": text,
                           "dispatch_set": name_key(text), "target_resolution_reviewed": False}
        rows.append(row)
        stack.append(index)
    calls, literals, controls = [], [], []
    for index, row in enumerate(rows):
        if row["kind"] in ("ContextToken", "ClassContextToken"):
            operands = children[index]
            require(len(operands) == 2, identity, "context does not contain receiver and expression")
            receiver, expression = (rows[operand] for operand in operands)
            header = receiver["serialized_offset"] + receiver["serialized_size"]
            require(expression["serialized_offset"] == header + 3 and expression["position"] == receiver["end"] + 3, identity, "context skip/result header extent mismatch")
            skip, clear = struct.unpack_from("<HB", code, header)
            target = receiver["end"] + 3 + skip
            require(target == row["end"], identity, "null-context skip does not reach expression end")
            row["null_context"] = {"skip_bytes": skip, "legacy_clear_bytes": clear, "target": target}
        elif row["kind"] == "SkipToken":
            parent = row["parent"]
            require(parent is not None and rows[parent].get("call", {}).get("native_index") in (130, 132), identity, "skip is not owned by a known short-circuit native")
            target = row["position"] + 3 + row["skip_bytes"]
            require(target == rows[parent]["end"], identity, "short-circuit skip does not reach call end")
            row["short_circuit_target"] = target
        if row["kind"] in CALL_TOKENS:
            parameters = children[index]
            require(bool(parameters) and rows[parameters[-1]]["kind"] == "EndFunctionParmsToken", identity, "call lacks direct parameter terminator")
            calls.append({"token": index, **row["call"], "argument_tokens": parameters[:-1],
                          "omitted_argument_tokens": [p for p in parameters[:-1] if rows[p]["kind"] == "NothingToken"],
                          "legacy_after_call": row["end"]})
        if any(key in row for key in ("units", "f32_bits", "component_bits", "name_reference")):
            literals.append(index)
        if "control_target" in row:
            controls.append(index)
    labels = definition["layout"].get("labels", [])
    for label in labels:
        require(label["offset"] in positions, identity, "loaded label does not target a token boundary")
    return {"identity": identity, "kind": definition["kind"], "source": unit["source"],
            "source_sha256": unit["source_sha256"], "original_script": definition["original_script"],
            "tokens": rows, "root_tokens": roots, "calls": calls, "literal_tokens": literals,
            "control_tokens": controls, "labels": labels, "diagnostics": diagnostics,
            "resume_candidates": sorted(positions | {r["end"] for r in rows}) if definition["kind"] == "state" else [],
            "semantic_review_accepted": False, "resume_mappings_verified": False}


def audit_units(inventory, audit_path, data_root):
    audit_path = Path(audit_path).resolve(strict=True)
    source_root = audit_path.parent
    raw_audit = audit_path.read_bytes()
    audit = json.loads(raw_audit)
    require(audit["schema_version"] == 1 and audit["failed_units"] == 0, str(audit_path), "incomplete exporter report")
    definitions = {name_key(d["identity"]): d for d in inventory["definitions"]}
    require(len(definitions) == len(inventory["definitions"]), str(audit_path), "definition identity collision")
    units = {name_key(u["identity"]): u for u in audit["units"]}
    require(len(units) == len(audit["units"]) and units.keys() == definitions.keys(), str(audit_path), "missing/extra/duplicate source units")
    natives = native_declarations(inventory["definitions"])
    functions_by_name = collections.defaultdict(list)
    for definition in inventory["definitions"]:
        if definition["kind"] == "function":
            functions_by_name[name_key(definition["identity"].rsplit(".", 1)[-1])].append(definition["identity"])
    packages, results = {}, []
    for definition in inventory["definitions"]:
        context = definition["identity"]
        relative = definition["package_path"]
        if relative not in packages:
            data = (Path(data_root) / relative).read_bytes()
            require(hashlib.sha256(data).hexdigest() == definition["package_sha256"], context, "package changed after census")
            parsed = package.PackageReader(relative, data).parse()
            packages[relative] = (data, parsed)
        data, parsed = packages[relative]
        span = definition["original_script"]["span"]
        require(span is not None, context, "unresolved original script span")
        code = memoryview(data)[span["offset"]:span["offset"] + span["size"]]
        require(hashlib.sha256(code).hexdigest() == definition["original_script"]["sha256"], context, "original body hash mismatch")
        results.append(audit_unit(units[name_key(context)], definition, code, parsed, natives, source_root))
    for unit in results:
        for call in unit["calls"]:
            if call["dispatch"] == "final":
                require(name_key(call["target"]) in definitions and definitions[name_key(call["target"])]["kind"] == "function", unit["identity"], "final call does not target an inventoried function")
    counts = {"units": len(results), "tokens": sum(len(u["tokens"]) for u in results),
              "calls": sum(len(u["calls"]) for u in results),
              "control_targets": sum(len(u["control_tokens"]) for u in results),
              "f32_constants": sum("f32_bits" in t for u in results for t in u["tokens"]),
              "diagnostic_units": sum(bool(u["diagnostics"]) for u in results)}
    return {"schema_version": 1, "unit_audit_path": str(audit_path),
            "unit_audit_sha256": hashlib.sha256(raw_audit).hexdigest(),
            "operand_integrity": "verified", "semantic_review_accepted": False,
            "runtime_native_owners_verified": False, "counts": counts,
            "dynamic_dispatch_sets": dict(sorted(functions_by_name.items())), "units": results}
