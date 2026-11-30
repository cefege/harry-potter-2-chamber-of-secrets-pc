"""Offline name-domain evidence from original defaults and frozen INI bytes.

Values are observations, not a proof that computed script names are finite.
INI records retain spelling, duplicates and raw values rather than interpreting
input aliases or claiming that a lexical token will execute as a command.
"""
from __future__ import annotations

import hashlib
from pathlib import Path

import package79_reference as package
from script_port import engine_name_key as _key


_FUNC_EXEC = 0x200
_NO_LABEL_TABLE = 0xFFFF


def _fields(census):
    result = {}

    def add(field):
        key = _key(field["identity"])
        previous = result.get(key)
        if previous is not None and previous != field:
            raise ValueError(f"conflicting name-domain field schema: {field['identity']}")
        result[key] = field
        if field["inner"] is not None:
            add(field["inner"])

    for definition in census["definitions"]:
        for field in definition["layout"].get("fields", []):
            add(field)
    for record in census["types"]:
        for field in record.get("fields", []):
            add(field)
    return result


def _text_values(value, field, schemas, path=()):
    if isinstance(value, str):
        kind = field["kind"] if field else None
        category = {"Core.NameProperty": "name", "Core.ObjectProperty": "object-reference",
                    "Core.ClassProperty": "class-reference"}.get(kind, "decoded-text")
        yield {"value_path": list(path), "category": category, "text": value}
    elif isinstance(value, dict) and "units" in value:
        units = value["units"]
        content = units[:-1] if units and units[-1] == 0 else units
        representable = all(0 <= unit <= 0x10FFFF for unit in content)
        yield {"value_path": list(path), "category": "string", "units": units,
               "text": "".join(map(chr, content)) if representable else None,
               "text_projection": "unicode-code-points" if representable else "unrepresentable-tchar"}
    elif isinstance(value, list):
        for index, item in enumerate(value):
            if isinstance(item, dict) and set(item) == {"identity", "value"}:
                member = schemas.get(_key(item["identity"]))
                if member is None:
                    raise ValueError(f"missing struct member schema: {item['identity']}")
                yield from _text_values(item["value"], member, schemas, path + (item["identity"],))
            else:
                inner = (field["inner"] if field["kind"] == "Core.ArrayProperty" else field) if field else None
                yield from _text_values(item, inner, schemas, path + (index,))


def _configuration(path, relative, sha256):
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != sha256:
        raise ValueError(f"configuration differs from frozen input: {relative}")
    # This is an exact byte projection, not the runtime's encoding/INI parser.
    text = data.decode("latin-1")
    section = None
    entries = []
    diagnostics = []
    for number, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith((";", "#", "//")):
            continue
        if line.startswith("[") and line.endswith("]"):
            section = line[1:-1]
            continue
        if "=" not in line or section is None:
            diagnostics.append({"line": number, "raw_line": raw,
                                "reason": "not a sectioned key/value record"})
            continue
        key, value = line.split("=", 1)
        entries.append({"section": section, "key": key.strip(), "value": value,
                        "line": number, "raw_line": raw})
    return {"path": relative, "sha256": sha256, "bytes": len(data),
            "projection": "latin-1-byte-preserving; not runtime interpretation",
            "entries": entries, "diagnostics": diagnostics}


def _catalog(census, root):
    containers = []
    for container in census["containers"]:
        relative = Path(container["path"])
        path = (root / relative).resolve(strict=True)
        if relative.is_absolute() or ".." in relative.parts or not path.is_relative_to(root):
            raise ValueError(f"container path leaves retail root: {relative}")
        data = path.read_bytes()
        if len(data) != container["size"] or hashlib.sha256(data).hexdigest() != container["sha256"]:
            raise ValueError(f"container differs from census: {relative}")
        parsed = package.PackageReader(relative.as_posix(), data).parse()
        exports = [{"index": index, "identity": parsed.resolver.export_path(index),
                    "class_identity": "Core.Class" if entry.class_ref == 0 else parsed.resolver.ref_path(entry.class_ref),
                    "outer_identity": parsed.resolver.ref_path(entry.outer_ref),
                    "super_identity": parsed.resolver.ref_path(entry.super_ref)}
                   for index, entry in enumerate(parsed.exports)]
        containers.append({"path": relative.as_posix(), "sha256": container["sha256"],
                           "names": [entry.text for entry in parsed.names], "exports": exports})
    return containers


def _candidate_universes(census, catalog, manifest):
    """Inventory declarations, not successful runtime name resolutions."""
    export_kinds = {_key(name): kind for name, kind in (
        ("Core.Class", "class"), ("Core.Function", "function"), ("Core.State", "state"))}
    manifest_files = {}
    for entry in manifest["files"]:
        path = entry["path"]
        if path in manifest_files:
            raise ValueError(f"duplicate frozen manifest path: {path}")
        manifest_files[path] = entry
    catalog_by_path = {entry["path"]: entry for entry in catalog}
    if len(catalog_by_path) != len(catalog):
        raise ValueError("duplicate name-domain container path")
    input_gaps = []
    frozen_containers = set(manifest["magic_bearing_containers"])
    for path in sorted(frozen_containers - catalog_by_path.keys()):
        input_gaps.append({"path": path, "reason": "frozen magic-bearing container absent from census"})
    for path in sorted(catalog_by_path.keys() - frozen_containers):
        input_gaps.append({"path": path, "reason": "census container absent from frozen magic-bearing list"})
    for path, container in sorted(catalog_by_path.items()):
        frozen = manifest_files.get(path)
        if frozen is None:
            input_gaps.append({"path": path, "reason": "container absent from frozen manifest files"})
        elif frozen["sha256"] != container["sha256"]:
            raise ValueError(f"container differs from frozen manifest: {path}")

    exports = {}
    for container in catalog:
        for export in container["exports"]:
            kind = export_kinds.get(_key(export["class_identity"]))
            if kind:
                exports[(container["path"], export["index"])] = (kind, export)
    definitions = {"class": [], "function": [], "state": []}
    seen = set()
    matched = set()
    label_rows = []
    label_gaps = []
    for definition in census["definitions"]:
        kind = definition["kind"]
        if kind not in definitions:
            raise ValueError(f"unknown declaration kind: {kind}")
        identity = definition["identity"]
        key = _key(identity)
        if key in seen:
            raise ValueError(f"duplicate declaration identity: {identity}")
        seen.add(key)
        path = definition["package_path"]
        index = definition["export_index"]
        export_key = (path, index)
        original = exports.get(export_key)
        if original is None or original[0] != kind or _key(original[1]["identity"]) != key:
            raise ValueError(f"declaration does not match original export: {identity}")
        if export_key in matched:
            raise ValueError(f"duplicate declaration export: {identity}")
        matched.add(export_key)
        if definition["package_sha256"] != catalog_by_path[path]["sha256"]:
            raise ValueError(f"declaration package hash mismatch: {identity}")
        layout = definition["layout"]
        if _key(layout["identity"]) != key:
            raise ValueError(f"declaration layout identity mismatch: {identity}")
        row = {"identity": identity, "name": identity.rsplit(".", 1)[-1],
               "declaring_scope": definition["outer"], "package_path": path,
               "package_sha256": definition["package_sha256"], "export_index": index}
        if kind == "function":
            flags = layout["function_flags"]
            terminal = definition["function_terminal"]
            if type(flags) is not int or flags < 0 or terminal["function_flags"] != flags:
                raise ValueError(f"function flags disagree with original terminal: {identity}")
            row["function_flags"] = flags
        definitions[kind].append(row)
        if kind not in ("state", "class"):
            continue
        table = layout.get("label_table_offset")
        trailer = definition["original_script"].get("state_trailer")
        if type(table) is not int or not isinstance(trailer, dict) or trailer.get("label_table_offset") != table:
            label_gaps.append({"scope": identity, "kind": kind, "reason": "missing or inconsistent original label table offset"})
            continue
        labels = layout.get("labels")
        # Class layouts omit label rows, but the no-table sentinel proves absence.
        if labels is None and table == _NO_LABEL_TABLE:
            labels = []
        if not isinstance(labels, list):
            label_gaps.append({"scope": identity, "kind": kind, "reason": "label table not decoded in canonical layout"})
            continue
        if table == _NO_LABEL_TABLE and labels:
            raise ValueError(f"labels present with no-table sentinel: {identity}")
        label_names = set()
        for label in labels:
            name, offset = label.get("name"), label.get("offset")
            if not isinstance(name, str) or not name or type(offset) is not int or offset < 0 or offset >= layout["script_size"]:
                raise ValueError(f"invalid decoded label in {identity}")
            name_key = _key(name)
            if name_key == _key("None") or name_key in label_names:
                raise ValueError(f"sentinel or duplicate decoded label in {identity}: {name}")
            label_names.add(name_key)
            label_rows.append({"identity": identity + "." + name, "name": name,
                               "declaring_scope": identity, "scope_kind": kind,
                               "offset": offset, "package_path": path,
                               "package_sha256": definition["package_sha256"], "export_index": index})

    for path, index in sorted(exports.keys() - matched):
        kind, export = exports[(path, index)]
        input_gaps.append({"path": path, "export_index": index, "identity": export["identity"],
                           "kind": kind, "reason": "original declaration absent from census"})
    for kind, count_key in (("class", "classes"), ("function", "functions"), ("state", "states")):
        if census["counts"][count_key] != len(definitions[kind]):
            input_gaps.append({"kind": kind, "reason": "census declaration count mismatch",
                               "reported": census["counts"][count_key], "observed": len(definitions[kind])})
        definitions[kind].sort(key=lambda row: (_key(row["identity"]), row["identity"]))
    label_rows.sort(key=lambda row: (_key(row["declaring_scope"]), _key(row["name"]), row["offset"]))
    label_gaps.sort(key=lambda row: (_key(row["scope"]), row["kind"]))
    functions = definitions["function"]
    exec_functions = [row["identity"] for row in functions if row["function_flags"] & _FUNC_EXEC]
    return {
        "scope": "frozen original declarations only; candidates are not resolved runtime targets",
        "name_comparison": "script_port.engine_name_key (ASCII-only case folding); spelling retained",
        "provenance": {"containers": "hash-checked original exports and frozen manifest",
                       "declarations": "census definitions reconciled with original exports",
                       "function_flags": "canonical layout reconciled with original function terminal",
                       "state_labels": "canonical loaded state label tables",
                       "class_labels": "original no-table sentinel or canonical decoded labels",
                       "layouts_sha256": census.get("layouts_sha256")},
        "universes": {
            "functions": {"count": len(functions), "declarations": functions},
            "exec_functions": {"count": len(exec_functions), "function_identities": exec_functions,
                               "flag_mask": _FUNC_EXEC},
            "classes": {"count": len(definitions["class"]), "declarations": definitions["class"]},
            "states": {"count": len(definitions["state"]), "declarations": definitions["state"]},
            "labels": {"count": len(label_rows), "declarations": label_rows,
                       "decoding_complete": not label_gaps and not input_gaps, "gaps": label_gaps},
        },
        "frozen_declaration_accounting_complete": not input_gaps,
        "input_gaps": input_gaps,
        "sentinels": {"state_auto": "Auto selects an auto state; not a declaration",
                      "state_none_or_missing": "None or an unresolved state selects the class state",
                      "label_none": "None terminates label tables and stops label execution; not a declaration",
                      "no_label_table_offset": _NO_LABEL_TABLE},
        "limitations": ["No receiver, inheritance, active state, visibility, command parsing or runtime success is resolved.",
                        "Frozen declarations do not bound external packages, user content, configuration changes or arbitrary computed strings.",
                        "Missing label decoding leaves the label universe incomplete; literal observations do not close domains."],
    }


def analyze(census, data_root, default_audit, frozen_manifest):
    root = Path(data_root).resolve(strict=True)
    if str(root) != census["data_root"] or str(root) != frozen_manifest["data_root"]:
        raise ValueError("name-domain roots differ from the census or frozen input")
    if frozen_manifest.get("profile") != "retail-only":
        raise ValueError("name domains require the frozen retail-only profile")
    if not default_audit["byte_decoding_complete"]:
        raise ValueError("name domains require completely decoded original default bytes")
    schemas = _fields(census)
    classes = {_key(d["identity"]): d for d in census["definitions"] if d["kind"] == "class"}
    defaults = []
    seen = set()
    for row in default_audit["classes"]:
        key = _key(row["identity"])
        definition = classes.get(key)
        if definition is None or key in seen:
            raise ValueError(f"unknown or duplicate default class: {row['identity']}")
        seen.add(key)
        if (row["package_sha256"], row["export_index"]) != (definition["package_sha256"], definition["export_index"]):
            raise ValueError(f"default provenance mismatch: {row['identity']}")
        for tag in row["tags"]:
            field = schemas.get(_key(tag["field"]))
            if field is None:
                raise ValueError(f"missing default field schema: {tag['field']}")
            for value in _text_values(tag["decoded_value"], field, schemas):
                defaults.append({"class": row["identity"], "package_path": row["package_path"],
                                 "package_sha256": row["package_sha256"], "export_index": row["export_index"],
                                 "field": tag["field"], "array_index": tag["array_index"],
                                 "tag_offset": tag["tag_offset"], "payload_sha256": tag["payload_sha256"],
                                 **value})
    if seen != classes.keys():
        raise ValueError("default name evidence does not cover every declaring class")
    configs = []
    paths = set()
    for entry in frozen_manifest["files"]:
        relative = Path(entry["path"])
        if relative.suffix.lower() != ".ini":
            continue
        if relative.is_absolute() or ".." in relative.parts or relative.as_posix() in paths:
            raise ValueError(f"invalid or duplicate frozen configuration path: {relative}")
        paths.add(relative.as_posix())
        path = (root / relative).resolve(strict=True)
        if not path.is_relative_to(root) or (root / relative).is_symlink():
            raise ValueError(f"configuration path leaves frozen retail root: {relative}")
        configs.append(_configuration(path, relative.as_posix(), entry["sha256"]))
    diagnostics = sum(len(config["diagnostics"]) for config in configs)
    catalog = _catalog(census, root)
    return {"schema_version": 1, "data_root": str(root), "defaults": defaults,
            "configuration": configs, "container_catalog": catalog,
            "frozen_candidate_universes": _candidate_universes(census, catalog, frozen_manifest),
            "original_default_snapshot_mismatches": default_audit["counts"]["tag_mismatches"],
            "counts": {"containers": len(catalog), "exported_objects": sum(len(c["exports"]) for c in catalog),
                       "package_names": sum(len(c["names"]) for c in catalog),
                       "default_classes": len(seen), "default_text_values": len(defaults),
                       "configuration_files": len(configs),
                       "configuration_records": sum(len(c["entries"]) for c in configs),
                       "configuration_diagnostics": diagnostics},
            "evidence_traversal_complete": diagnostics == 0,
            "computed_target_domains_closed": False, "semantic_review_accepted": False}
