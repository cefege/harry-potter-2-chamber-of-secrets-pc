#!/usr/bin/env python3
"""Offline retail script inventory and recovery; never executes script code.

The layout report is an independent required input from hp2_ucc_rust script-layout.
Export payload hashes describe serialized objects, not UnrealScript body hashes.
"""
from __future__ import annotations

import argparse
import hashlib
import re
import subprocess
import json
from pathlib import Path
import sys

import package79_reference as package


class InventoryError(ValueError):
    pass


def digest(data):
    return hashlib.sha256(data).hexdigest()


def read_json(path):
    with open(path, encoding="utf-8") as stream:
        return json.load(stream)


def write_json(path, value):
    destination = Path(path)
    destination.parent.mkdir(parents=True, exist_ok=True)
    destination.write_text(json.dumps(value, indent=2, sort_keys=True, ensure_ascii=True) + "\n", encoding="utf-8")


def engine_name_key(identity):
    """Core name::to_upper folds ASCII only; retain original export spelling."""
    return identity.translate(str.maketrans("abcdefghijklmnopqrstuvwxyz", "ABCDEFGHIJKLMNOPQRSTUVWXYZ")) if identity is not None else None


def keyed(items, description, engine_names=False):
    result = {}
    for item in items:
        if not isinstance(item, dict) or not isinstance(item.get("identity"), str) or not item["identity"]:
            raise InventoryError(f"{description}: missing identity")
        key = engine_name_key(item["identity"]) if engine_names else item["identity"]
        if key in result:
            raise InventoryError(f"{description}: duplicate identity {key}")
        result[key] = item
    return result


def validate_property(field, context):
    required = ("identity", "export_index", "kind", "offset", "element_size", "array_dim", "property_flags", "bit_mask", "type_identity", "rep_offset", "inner", "default")
    missing = [key for key in required if key not in field]
    if missing:
        raise InventoryError(f"{context}: missing property fields {missing}")
    for key in ("offset", "element_size", "array_dim", "property_flags", "bit_mask"):
        if type(field[key]) is not int or field[key] < 0:
            raise InventoryError(f"{context}: invalid {key}")
    if field["property_flags"] > 0xFFFFFFFFFFFFFFFF or field["bit_mask"] > 0xFFFFFFFF:
        raise InventoryError(f"{context}: property flags or bit mask overflow")
    if not isinstance(field["kind"], str) or not field["kind"].startswith("Core.") or not field["kind"].endswith("Property"):
        raise InventoryError(f"{context}: invalid property kind")
    if field["array_dim"] == 0 or field["element_size"] == 0:
        raise InventoryError(f"{context}: zero property extent")
    if field["kind"] != "Core.BoolProperty" and field["bit_mask"] != 0:
        raise InventoryError(f"{context}: non-bool has bit mask")
    if field["kind"] == "Core.BoolProperty" and field["bit_mask"] == 0:
        raise InventoryError(f"{context}: unresolved bool mask")
    if field["type_identity"] is not None and not isinstance(field["type_identity"], str):
        raise InventoryError(f"{context}: invalid type identity")
    index = field["export_index"]
    if index is not None and (type(index) is not int or index < 0):
        raise InventoryError(f"{context}: invalid property export index")
    inner = field["inner"]
    if field["kind"] in ("Core.ArrayProperty", "Core.FixedArrayProperty"):
        if not isinstance(inner, dict):
            raise InventoryError(f"{context}: array inner is unresolved")
        validate_property(inner, context + ".inner")
        if inner["default"] is not None:
            raise InventoryError(f"{context}: array inner unexpectedly has a default")
    elif inner is not None:
        raise InventoryError(f"{context}: non-array property has an inner")
    if field["kind"] == "Core.FixedArrayProperty" and (type(field.get("fixed_count")) is not int or field["fixed_count"] <= 0):
        raise InventoryError(f"{context}: invalid fixed array count")
    if field["property_flags"] & 0x20:
        if type(field["rep_offset"]) is not int or not 0 <= field["rep_offset"] <= 0xFFFF:
            raise InventoryError(f"{context}: unresolved replicated-property offset")
    elif field["rep_offset"] is not None:
        raise InventoryError(f"{context}: non-replicated property has a replication offset")


def validate_fields(fields, context):
    if not isinstance(fields, list):
        raise InventoryError(f"{context}: fields must be a list")
    for identity, field in keyed(fields, context, engine_names=True).items():
        validate_property(field, identity)


def initial_review(original_script):
    span = original_script.get("span")
    return {"status": "interpreted-pending", "body": {"span": span, "sha256": original_script.get("sha256"), "classification": "unresolved"},
            "recovery_diagnostics": None, "calls": None, "dynamic_name_domains": None,
            "latent_sites": None, "replication_regions": None, "resume_mappings": None,
            "rust_module": None, "entry_point": None, "implementation_owner": None, "behavioral_scenario": None,
            "receiver_fields": None,
            "evidence": None}


def load_script_metadata(path):
    if path is None:
        return None, None, {}
    path = Path(path).resolve(strict=True)
    data = path.read_bytes()
    report = json.loads(data)
    if report.get("schema_version") != 1 or not isinstance(report.get("structures"), list):
        raise InventoryError("unsupported recovery script metadata")
    records = {}
    for record in report["structures"]:
        if not isinstance(record, dict) or not isinstance(record.get("package"), str) or not isinstance(record.get("identity"), str):
            raise InventoryError("recovery script metadata lacks an identity")
        for key in ("export_index", "script_offset", "script_size", "data_script_size", "byte_script_size"):
            if type(record.get(key)) is not int or record[key] < 0:
                raise InventoryError(f"{record['identity']}: invalid recovery {key}")
        key = (engine_name_key(record["package"]), record["export_index"])
        if key in records:
            raise InventoryError(f"{record['identity']}: duplicate recovered export")
        records[key] = record
    return str(path), digest(data), records


def original_script(reader, parsed, export, kind, schema, terminal, metadata=None):
    memory_size = schema["script_size"]
    if export.object_flags & 0x02000000:
        raise InventoryError(f"{reader.relative_path}: RF_HAS_STACK script metadata is unsupported")
    if export.serial_offset is None:
        raise InventoryError(f"{reader.relative_path}: script export has no serialized payload")
    start = export.serial_offset
    end = start + export.serial_size
    # UObject::Serialize omits property tags when Class == StaticClass (UClass).
    # Function/state metadata has a different reflected class and keeps tags.
    projection = ({"status": "decoded", "property_bytes": 0} if kind == "class"
                  else reader.property_projection(reader.data[start:end], parsed.names))
    if projection.get("status") != "decoded":
        raise InventoryError(f"{reader.relative_path}: unresolved tagged-property prefix at {start}")
    cursor = package.Cursor(reader.data, reader.relative_path, start + projection["property_bytes"], "script metadata")
    refs = {}
    for name in ("super", "next", "script_text", "children"):
        offset = cursor.pos
        value = cursor.compact_index()
        reader.validate_object_ref(value, offset, name, parsed.imports, parsed.exports)
        refs[name] = {"ref": value, "identity": parsed.resolver.ref_path(value)}
    friendly_offset = cursor.pos
    friendly_name = cursor.compact_index()
    reader.validate_name_index(friendly_name, friendly_offset, "friendly name", parsed.names)
    line, text_pos, script_size = cursor.i32(), cursor.i32(), cursor.i32()
    if script_size < 0 or script_size != memory_size:
        raise InventoryError(f"{reader.relative_path}: serialized script size disagrees with loaded layout at {start}")
    script_start = cursor.pos
    if script_start > end:
        raise InventoryError(f"{reader.relative_path}: script header exceeds export at {start}")
    header = {"tagged_property_bytes": projection["property_bytes"], "references": refs,
              "friendly_name_index": friendly_name, "friendly_name": parsed.names[friendly_name].text,
              "line": line, "text_pos": text_pos}
    if metadata is not None:
        if (metadata["script_offset"] != script_start - start or
                metadata["data_script_size"] != memory_size or metadata["byte_script_size"] != memory_size):
            raise InventoryError(f"{reader.relative_path}: recovered script header disagrees with canonical layout at {start}")
    if kind == "class" and metadata is None:
        return {"status": "unresolved-class-region" if script_size else "empty-class-script",
                "memory_size": script_size, "span": None if script_size else {"offset": script_start, "size": 0},
                "sha256": None if script_size else digest(b""), "header": header}
    if kind == "class":
        trailer_start = script_start + metadata["script_size"]
        if trailer_start + 22 > end or bool(script_size) != bool(metadata["script_size"]):
            raise InventoryError(f"{reader.relative_path}: recovered class script span exceeds export at {start}")
    else:
        trailer_start = terminal["trailer_offset"] if kind == "function" else end - 22
    if script_start > trailer_start or trailer_start > end:
        raise InventoryError(f"{reader.relative_path}: malformed script span at {start}")
    trailer = None
    if kind in ("state", "class"):
        cursor = package.Cursor(reader.data, reader.relative_path, trailer_start, "state trailer")
        trailer = {"probe_mask": int.from_bytes(cursor.take(8), "little"),
                   "ignore_mask": int.from_bytes(cursor.take(8), "little"),
                   "label_table_offset": cursor.u16(), "state_flags": cursor.u32()}
        if (kind == "state" and cursor.pos != end) or any(schema[key] != value for key, value in trailer.items()):
            raise InventoryError(f"{reader.relative_path}: state/class trailer disagrees with loaded layout at {start}")
        if kind == "class" and trailer["label_table_offset"] != 0xFFFF and trailer["label_table_offset"] >= memory_size:
            raise InventoryError(f"{reader.relative_path}: recovered class label table is outside script at {start}")
    size = trailer_start - script_start
    if metadata is not None and metadata["script_size"] != size:
        raise InventoryError(f"{reader.relative_path}: recovered serialized script size disagrees with archive trailer at {start}")
    return {"status": "resolved-serialized-span", "memory_size": script_size,
            "span": {"offset": script_start, "size": size}, "sha256": package.sha256_span(reader.data, script_start, size),
            "header": header, "state_trailer": trailer}


def build_inventory(root, layout_path, script_metadata_path=None):
    root = Path(root).resolve()
    layout_path = Path(layout_path).resolve()
    script_metadata_path, script_metadata_sha256, script_metadata = load_script_metadata(script_metadata_path)
    seen_script_metadata = set()
    if not root.is_dir():
        raise InventoryError(f"data root is not a directory: {root}")
    layout_bytes = layout_path.read_bytes()
    layouts = json.loads(layout_bytes)
    if layouts.get("schema_version") != 1 or not isinstance(layouts.get("classes"), list) or not isinstance(layouts.get("types"), list):
        raise InventoryError("unsupported or malformed layout report")
    if not isinstance(layouts.get("data_root"), str) or Path(layouts["data_root"]).resolve() != root:
        raise InventoryError("layout report data_root differs from requested root")
    layout_classes = keyed(layouts["classes"], "layout classes", engine_names=True)
    layout_types = keyed(layouts["types"], "layout types", engine_names=True)
    for identity, record in layout_types.items():
        if record.get("kind") not in ("struct", "enum") or "export_index" not in record:
            raise InventoryError(f"{identity}: invalid type kind or export index")
        index = record["export_index"]
        if index is not None and (type(index) is not int or index < 0):
            raise InventoryError(f"{identity}: invalid type export index")
        if record["kind"] == "struct":
            for key in ("properties_size", "properties_align"):
                if type(record.get(key)) is not int or record[key] < 0:
                    raise InventoryError(f"{identity}: invalid {key}")
            if "super" not in record:
                raise InventoryError(f"{identity}: missing super")
            validate_fields(record.get("fields"), identity)
        elif not isinstance(record.get("names"), list) or any(not isinstance(name, str) for name in record["names"]):
            raise InventoryError(f"{identity}: invalid enum names")
    layout_functions = {}
    layout_states = {}
    for identity, cls in layout_classes.items():
        for key in ("package_path", "package_sha256", "export_index", "super", "properties_size", "properties_align", "script_size", "class_flags", "state_flags", "probe_mask", "ignore_mask", "label_table_offset", "fields", "inherited_defaults", "functions", "states"):
            if key not in cls:
                raise InventoryError(f"{identity}: missing {key}")
        for key in ("properties_size", "properties_align", "script_size", "class_flags", "state_flags", "probe_mask", "ignore_mask", "label_table_offset"):
            if type(cls[key]) is not int or cls[key] < 0:
                raise InventoryError(f"{identity}: invalid {key}")
        validate_fields(cls["fields"], identity)
        defaults = cls["inherited_defaults"]
        if not isinstance(defaults, list) or any(not isinstance(value, dict) or
                not isinstance(value.get("field"), str) or "value" not in value for value in defaults):
            raise InventoryError(f"{identity}: invalid inherited defaults")
        names = [engine_name_key(value["field"]) for value in defaults]
        if len(names) != len(set(names)):
            raise InventoryError(f"{identity}: duplicate inherited default field")
        for dest, key in ((layout_functions, "functions"), (layout_states, "states")):
            if not isinstance(cls[key], list):
                raise InventoryError(f"{identity}: {key} must be a list")
            for name, record in keyed(cls[key], identity + " " + key, engine_names=True).items():
                if name in dest:
                    raise InventoryError(f"duplicate layout {key} identity {name}")
                dest[name] = record
        for function in cls["functions"]:
            for key in ("export_index", "properties_size", "properties_align", "script_size", "parms_size", "num_parms", "return_value_offset", "function_flags", "native_index", "fields"):
                if key not in function:
                    raise InventoryError(f"{function['identity']}: missing {key}")
            for key in ("export_index", "properties_size", "properties_align", "script_size", "parms_size", "num_parms", "return_value_offset", "function_flags", "native_index"):
                if type(function[key]) is not int or function[key] < 0 or function[key] > 0xFFFFFFFF:
                    raise InventoryError(f"{function['identity']}: invalid {key}")
            validate_fields(function["fields"], function["identity"])
        for state in cls["states"]:
            for key in ("super", "export_index", "script_size", "state_flags", "probe_mask", "ignore_mask", "label_table_offset", "labels"):
                if key not in state:
                    raise InventoryError(f"{state['identity']}: missing {key}")
            if state["export_index"] is not None and (type(state["export_index"]) is not int or state["export_index"] < 0):
                raise InventoryError(f"{state['identity']}: invalid export index")
            for key in ("script_size", "state_flags", "probe_mask", "ignore_mask", "label_table_offset"):
                if type(state[key]) is not int or state[key] < 0:
                    raise InventoryError(f"{state['identity']}: invalid {key}")
            if not isinstance(state["labels"], list) or any(not isinstance(label, dict) or not isinstance(label.get("name"), str) or type(label.get("offset")) is not int for label in state["labels"]):
                raise InventoryError(f"{state['identity']}: invalid labels")
    linked_fields = {}
    def collect_field(field):
        if field["export_index"] is not None:
            name = engine_name_key(field["identity"])
            previous = linked_fields.get(name)
            shape = (field["export_index"], engine_name_key(field["kind"]))
            if previous is not None and previous != shape:
                raise InventoryError(f"{field['identity']}: conflicting property export schemas")
            linked_fields[name] = shape
        if field["inner"] is not None:
            collect_field(field["inner"])
    for cls in layout_classes.values():
        for field in cls["fields"]:
            collect_field(field)
        for function in cls["functions"]:
            for field in function["fields"]:
                collect_field(field)
    for record in layout_types.values():
        if record["kind"] == "struct":
            for field in record["fields"]:
                collect_field(field)


    containers = []
    definitions = []
    seen = {"class": set(), "function": set(), "state": set()}
    seen_types = set()
    type_exports = []
    seen_fields = set()
    totals = {"classes": 0, "functions": 0, "native": 0, "non_native": 0, "states": 0}
    for path in sorted(root.rglob("*")):
        if not path.is_file():
            continue
        with path.open("rb") as stream:
            tag = stream.read(4)
            if tag != package.PACKAGE_TAG.to_bytes(4, "little"):
                continue
            data = tag + stream.read()
        relative = path.relative_to(root).as_posix()
        reader = package.PackageReader(relative, data)
        parsed = reader.parse()
        resolver = parsed.resolver
        sha = digest(data)
        counts = dict.fromkeys(totals, 0)
        imports = sorted({resolver.import_path(i).split(".")[0] for i in range(len(parsed.imports))})
        for index, export in enumerate(parsed.exports):
            class_path = "Core.Class" if export.class_ref == 0 else resolver.ref_path(export.class_ref)
            export_identity = resolver.export_path(index)
            source_key = (engine_name_key(reader.package_name), index)
            source_metadata = script_metadata.get(source_key)
            if script_metadata_path is not None and class_path in ("Core.Class", "Core.Function", "Core.State", "Core.Struct"):
                if source_metadata is None or engine_name_key(source_metadata["identity"]) != engine_name_key(export_identity):
                    raise InventoryError(f"{export_identity}: recovered structure identity/index mismatch")
                seen_script_metadata.add(source_key)
            field_key = engine_name_key(export_identity)
            if field_key in linked_fields:
                expected_index, expected_kind = linked_fields[field_key]
                if expected_index != index or expected_kind != engine_name_key(class_path):
                    raise InventoryError(f"{export_identity}: property export index or kind mismatch")
                if field_key in seen_fields:
                    raise InventoryError(f"{export_identity}: duplicate property export")
                seen_fields.add(field_key)
            if class_path in ("Core.Struct", "Core.Enum"):
                type_identity = resolver.export_path(index)
                type_key = engine_name_key(type_identity)
                type_schema = layout_types.get(type_key)
                expected_kind = "struct" if class_path == "Core.Struct" else "enum"
                if type_schema is None or type_schema["kind"] != expected_kind or type_schema["export_index"] != index:
                    raise InventoryError(f"{type_identity}: type export does not match loaded layout")
                if type_key in seen_types:
                    raise InventoryError(f"{type_identity}: duplicate type export")
                seen_types.add(type_key)
                type_exports.append({"identity": type_identity, "kind": expected_kind, "package_path": relative,
                                     "package_sha256": sha, "export_index": index})
            kind = {"Core.Class": "class", "Core.Function": "function", "Core.State": "state"}.get(class_path)
            if kind is None:
                continue
            identity = resolver.export_path(index)
            if identity in seen[kind]:
                raise InventoryError(f"duplicate {kind} export identity {identity}")
            seen[kind].add(identity)
            counts[{"class": "classes", "function": "functions", "state": "states"}[kind]] += 1
            schema = {"class": layout_classes, "function": layout_functions, "state": layout_states}[kind].get(engine_name_key(identity))
            if schema is None:
                raise InventoryError(f"{identity}: {kind} missing from layout report")
            if kind == "class":
                if (schema["package_path"] != relative or schema["package_sha256"] != sha or
                        schema["export_index"] != index or engine_name_key(schema["super"]) != engine_name_key(resolver.ref_path(export.super_ref))):
                    raise InventoryError(f"{identity}: class layout identity, package, hash, index or super mismatch")
            elif schema["export_index"] is not None and schema["export_index"] != index:
                raise InventoryError(f"{identity}: layout export index mismatch")
            terminal = None
            if kind == "function":
                terminal = reader.parse_function_terminal(export)
                if schema["function_flags"] != terminal["function_flags"] or schema["native_index"] != terminal["native_index"]:
                    raise InventoryError(f"{identity}: function terminal disagrees with layout")
                counts["native" if terminal["function_flags"] & package.FUNCTION_FLAG_NATIVE else "non_native"] += 1
            serial = None
            if export.serial_offset is not None:
                serial = {"offset": export.serial_offset, "size": export.serial_size,
                          "sha256": package.sha256_span(data, export.serial_offset, export.serial_size)}
            script = original_script(reader, parsed, export, kind, schema, terminal, source_metadata)
            definitions.append({"identity": identity, "kind": kind, "package_path": relative,
                                "package_sha256": sha, "export_index": index,
                                "outer": resolver.ref_path(export.outer_ref) or reader.package_name,
                                "super": resolver.ref_path(export.super_ref), "object_flags": export.object_flags,
                                "serialized_export": serial, "function_terminal": terminal, "original_script": script,
                                "layout": schema, "review": initial_review(script)})
        for key in totals:
            totals[key] += counts[key]
        containers.append({"path": relative, "package": reader.package_name, "sha256": sha,
                           "size": len(data), "version": parsed.summary["version"],
                           "licensee": parsed.summary["licensee"], "imports": imports, "counts": counts})
    for kind, schemas in (("class", layout_classes), ("function", layout_functions), ("state", layout_states)):
        extra = set(schemas) - {engine_name_key(identity) for identity in seen[kind]}
        if extra:
            raise InventoryError(f"layout contains {kind} absent from package exports: {sorted(extra)[:5]}")
    missing_types = [name for name, record in layout_types.items() if record["export_index"] is not None and name not in seen_types]
    if missing_types:
        raise InventoryError(f"linked layout types absent from package exports: {missing_types[:5]}")
    missing_fields = set(linked_fields) - seen_fields
    if missing_fields:
        raise InventoryError(f"linked layout fields absent from package exports: {sorted(missing_fields)[:5]}")
    extra_script_metadata = set(script_metadata) - seen_script_metadata
    if extra_script_metadata:
        raise InventoryError(f"recovery metadata contains absent or non-struct exports: {sorted(extra_script_metadata)[:5]}")
    return {"schema_version": 1, "data_root": str(root), "layouts_path": str(layout_path),
            "layouts_sha256": digest(layout_bytes), "container_count": len(containers),
            "script_metadata_path": script_metadata_path, "script_metadata_sha256": script_metadata_sha256,
            "counts": totals, "containers": containers, "types": layouts["types"],
            "type_exports": type_exports, "definitions": definitions}


def recovery_order(containers):
    """Dependency-first SCC order, with stable ordering within cycles."""
    by_name = {}
    for container in containers:
        name = container["package"]
        if name in by_name:
            raise InventoryError(f"ambiguous package name in recovery catalog: {name}")
        by_name[name] = container
    needed = {c["package"] for c in containers if any(c["counts"][k] for k in ("classes", "functions", "states"))}
    if not {"Core", "Engine"} <= needed:
        raise InventoryError("recovery requires Core and Engine metadata")
    queue = list(needed)
    while queue:
        name = queue.pop()
        for dependency in by_name[name]["imports"]:
            if dependency in by_name and dependency not in needed:
                needed.add(dependency)
                queue.append(dependency)
    edges = {name: sorted((set(by_name[name]["imports"]) & needed) - {name}) for name in needed}
    indices, low, stack, on_stack, groups = {}, {}, [], set(), []

    def visit(name):
        indices[name] = low[name] = len(indices)
        stack.append(name)
        on_stack.add(name)
        for child in edges[name]:
            if child not in indices:
                visit(child)
                low[name] = min(low[name], low[child])
            elif child in on_stack:
                low[name] = min(low[name], indices[child])
        if low[name] == indices[name]:
            group = []
            while True:
                child = stack.pop()
                on_stack.remove(child)
                group.append(child)
                if child == name:
                    break
            groups.append(sorted(group, key=lambda item: (item != "Core", item != "Engine", item)))

    for name in sorted(needed):
        if name not in indices:
            visit(name)
    return [by_name[name] for group in groups for name in group], groups


def recover(args):
    inventory = read_json(args.inventory)
    actual = build_inventory(args.data_root, args.layouts, inventory.get("script_metadata_path"))
    for key in ("data_root", "layouts_sha256", "script_metadata_path", "script_metadata_sha256", "container_count", "counts", "containers", "types", "type_exports", "definitions"):
        if inventory.get(key) != actual[key]:
            raise InventoryError(f"recovery requires an unaltered, current census: {key}")
    exporter = Path(args.exporter).resolve(strict=True)
    runtime = Path(args.runtime).resolve(strict=True)
    producer = Path(args.producer_dir).resolve(strict=True)
    destination = Path(args.output).resolve()
    destination.mkdir(parents=True, exist_ok=False)
    ordered, groups = recovery_order(actual["containers"])
    code_packages = {c["path"]: c for c in ordered}
    classes = []
    for definition in actual["definitions"]:
        if definition["kind"] != "class":
            continue
        container = code_packages[definition["package_path"]]
        classes.append({"identity": definition["identity"], "package": container["package"],
                        "export_index": definition["export_index"],
                        "output": f"{container['package']}/{definition['export_index']:06d}.uc"})
    catalog = {"schema_version": 1,
               "packages": [{"name": c["package"], "path": str(Path(args.data_root).resolve() / c["path"]),
                             "sha256": c["sha256"], "version": c["version"], "licensee": c["licensee"],
                             "contains_script": any(c["counts"][key] for key in ("classes", "functions", "states"))}
                            for c in ordered],
               "classes": classes, "dependency_sccs": groups}
    catalog_path = destination / "catalog.json"
    write_json(catalog_path, catalog)
    producer_files = {}
    for name in ("Program.cs", "Hp2Branch.cs", "AuditExport.cs", "RetailExport.csproj"):
        source = producer / name
        producer_files[name] = digest(source.read_bytes())
    executable_files = {p.name: digest(p.read_bytes()) for p in sorted(exporter.parent.iterdir())
                        if p.is_file() and (p.suffix == ".dll" or p.name.endswith((".deps.json", ".runtimeconfig.json")))}
    command = [str(runtime), str(exporter), str(catalog_path), str(destination / "source")]
    write_json(destination / "producer.json",
               {"command": command, "runtime_sha256": digest(runtime.read_bytes()),
                "exporter_sha256": digest(exporter.read_bytes()), "producer_files_sha256": producer_files,
                "exporter_directory_sha256": executable_files,
                "inventory_sha256": digest(Path(args.inventory).read_bytes()),
                "layouts_sha256": actual["layouts_sha256"]})
    result = subprocess.run(command, capture_output=True, check=False)
    (destination / "stdout.log").write_bytes(result.stdout)
    (destination / "stderr.log").write_bytes(result.stderr)
    diagnostics = []
    marker = re.compile(r"MISMATCHING|invalid\s+token|malformed\s+operator|__NFUN_\d+__|\bERROR\b|\bFAILED\b", re.IGNORECASE)
    source_root = destination / "source"
    for path in sorted(source_root.rglob("*")) if source_root.is_dir() else []:
        if path.is_file() and (path.suffix == ".uc" or path.name.endswith(".error.txt")):
            text = path.read_text(encoding="utf-8", errors="replace")
            for number, line in enumerate(text.splitlines(), 1):
                if path.name.endswith(".error.txt") or marker.search(line):
                    diagnostics.append({"path": path.relative_to(destination).as_posix(), "line": number, "text": line})
    for name, content in (("stdout.log", result.stdout), ("stderr.log", result.stderr)):
        for number, line in enumerate(content.decode("utf-8", errors="replace").splitlines(), 1):
            if marker.search(line):
                diagnostics.append({"path": name, "line": number, "text": line})
    missing = [c["identity"] for c in classes if not (source_root / c["output"]).is_file()]
    write_json(destination / "result.json", {"exit_code": result.returncode, "missing_classes": missing,
                                             "diagnostics": diagnostics, "recovery_accepted": False})
    if result.returncode or missing:
        raise InventoryError(f"exporter failed or omitted {len(missing)} classes; see {destination}/result.json and logs")


def rust_string(value):
    if not isinstance(value, str) or any(ord(c) < 32 for c in value):
        raise InventoryError("descriptor string contains invalid characters")
    return json.dumps(value, ensure_ascii=False)


def checked_hex(value, context):
    if not isinstance(value, str) or not re.fullmatch(r"[0-9a-f]{64}", value):
        raise InventoryError(f"{context}: expected lowercase SHA-256")
    return value


def checked_evidence(root, evidence, context):
    if not isinstance(evidence, dict):
        raise InventoryError(f"{context}: missing review evidence")
    relative = evidence.get("path")
    if not isinstance(relative, str) or not relative or Path(relative).is_absolute():
        raise InventoryError(f"{context}: invalid evidence path")
    path = (root / relative).resolve(strict=True)
    if not path.is_relative_to(root) or not path.is_file():
        raise InventoryError(f"{context}: evidence escapes source root")
    expected = checked_hex(evidence.get("sha256"), context + " evidence")
    data = path.read_bytes()
    if digest(data) != expected:
        raise InventoryError(f"{context}: evidence hash mismatch")
    proof = json.loads(data)
    if not isinstance(proof, dict):
        raise InventoryError(f"{context}: evidence must be an object")
    if proof.get("identity") != context or not isinstance(proof.get("reviewed_by"), str) or not proof["reviewed_by"].strip():
        raise InventoryError(f"{context}: evidence must identify the unit and reviewer")
    return proof


def signature_hash(layout):
    signature = {key: layout[key] for key in
                 ("parms_size", "num_parms", "return_value_offset", "function_flags", "fields")}
    return digest(json.dumps(signature, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode())


def reviewed_definitions(recorded, actual, source_root, allow_pending=False):
    original = keyed(recorded.get("definitions", []), "inventory definitions")
    rebuilt = keyed(actual["definitions"], "rescanned definitions")
    if original.keys() != rebuilt.keys():
        raise InventoryError("inventory definitions do not match package exports")
    root = Path(source_root).resolve(strict=True) if source_root else None
    pending = []
    for identity, new in rebuilt.items():
        old = original[identity]
        for key, value in new.items():
            if key != "review" and old.get(key) != value:
                raise InventoryError(f"{identity}: immutable {key} mismatch")
        review = old.get("review")
        if not isinstance(review, dict):
            raise InventoryError(f"{identity}: missing review")
        status = review.get("status")
        if status in ("interpreted-pending", "blocked-recovery"):
            if not allow_pending:
                raise InventoryError(f"{identity}: unresolved status {status!r}")
            pending.append(identity)
            continue
        if status not in ("native-owner", "compiled-body", "authored-empty", "metadata-only"):
            raise InventoryError(f"{identity}: unknown status {status!r}")
        if root is None:
            raise InventoryError(f"{identity}: --source-root is required to check review evidence")
        proof = checked_evidence(root, review.get("evidence"), identity)
        if proof.get("status") != status or proof.get("package_sha256") != old["package_sha256"]:
            raise InventoryError(f"{identity}: evidence status or profile mismatch")
        if not isinstance(review.get("implementation_owner"), str) or not review["implementation_owner"].strip():
            raise InventoryError(f"{identity}: missing implementation owner")
        if not isinstance(review.get("behavioral_scenario"), str) or not review["behavioral_scenario"].strip():
            raise InventoryError(f"{identity}: missing behavioral scenario")
        for key in ("recovery_diagnostics", "calls", "dynamic_name_domains", "latent_sites",
                    "replication_regions", "resume_mappings"):
            if not isinstance(review.get(key), list):
                raise InventoryError(f"{identity}: unresolved {key}")
            if proof.get(key) != review[key]:
                raise InventoryError(f"{identity}: {key} differs from reviewed evidence")
        if proof.get("coverage_complete") is not True:
            raise InventoryError(f"{identity}: evidence does not attest complete coverage")
        kind = old["kind"]
        if status == "metadata-only" and kind != "class":
            raise InventoryError(f"{identity}: metadata-only is valid only for classes")
        if old["original_script"]["status"] == "unresolved-class-region":
            raise InventoryError(f"{identity}: class script and replication region remains unresolved")
        if status == "native-owner" and (kind != "function" or not old["function_terminal"]["function_flags"] & package.FUNCTION_FLAG_NATIVE):
            raise InventoryError(f"{identity}: native-owner requires an actual native declaration")
        if status in ("compiled-body", "authored-empty"):
            if kind not in ("function", "state") or (kind == "function" and old["function_terminal"]["function_flags"] & package.FUNCTION_FLAG_NATIVE):
                raise InventoryError(f"{identity}: compiled body requires a non-native function or state")
            if status == "authored-empty" and kind != "function":
                raise InventoryError(f"{identity}: authored-empty requires a function declaration")
            body = review.get("body")
            if not isinstance(body, dict) or body.get("classification") != status:
                raise InventoryError(f"{identity}: body classification does not match status")
            span = body.get("span")
            serial = old["serialized_export"]
            if not isinstance(span, dict) or serial is None:
                raise InventoryError(f"{identity}: missing original script span")
            offset, size = span.get("offset"), span.get("size")
            if (type(offset) is not int or type(size) is not int or size < 0 or
                    offset < serial["offset"] or offset + size > serial["offset"] + serial["size"]):
                raise InventoryError(f"{identity}: script span is outside serialized export")
            body_hash = checked_hex(body.get("sha256"), identity + " body")
            if span != old["original_script"]["span"] or body_hash != old["original_script"]["sha256"]:
                raise InventoryError(f"{identity}: body span/hash differs from original serialized script")
            with (Path(actual["data_root"]) / old["package_path"]).open("rb") as stream:
                stream.seek(offset)
                if digest(stream.read(size)) != body_hash:
                    raise InventoryError(f"{identity}: script body hash mismatch")
            if review.get("accepted_package_sha256") != old["package_sha256"]:
                raise InventoryError(f"{identity}: accepted package profile mismatch")
            if proof.get("body_sha256") != body_hash:
                raise InventoryError(f"{identity}: body audit evidence mismatch")
            if kind == "function" and (review.get("signature_sha256") != signature_hash(old["layout"]) or
                                       proof.get("signature_sha256") != review["signature_sha256"]):
                raise InventoryError(f"{identity}: layout signature hash mismatch")
            receiver_fields = review.get("receiver_fields", [] if kind == "state" else None)
            audited_receiver_fields = proof.get("receiver_fields", [] if kind == "state" else None)
            if (not isinstance(receiver_fields, list) or
                    any(not isinstance(name, str) or not name for name in receiver_fields) or
                    len({engine_name_key(name) for name in receiver_fields}) != len(receiver_fields) or
                    audited_receiver_fields != receiver_fields):
                raise InventoryError(f"{identity}: audited receiver field list is missing or invalid")
            if status == "authored-empty" and proof.get("authored_empty_corroborated") is not True:
                raise InventoryError(f"{identity}: authored-empty lacks body corroboration")
            if kind == "state":
                mappings = review["resume_mappings"]
                offsets = [mapping.get("legacy_offset") for mapping in mappings if isinstance(mapping, dict)]
                if (len(offsets) != len(mappings) or any(type(offset) is not int or offset < 0 or
                        offset >= old["layout"]["script_size"] for offset in offsets) or
                        len(set(offsets)) != len(offsets)):
                    raise InventoryError(f"{identity}: invalid or duplicate state resume offset")
                required = {label["offset"] for label in old["layout"]["labels"]}
                required.update(site["possible_resume_offset"] for site in review["latent_sites"])
                if not required.issubset(offsets):
                    raise InventoryError(f"{identity}: state labels or latent returns lack accepted resumes")
                for mapping in mappings:
                    for field in ("continuation", "entry_point"):
                        if not isinstance(mapping.get(field), str) or not re.fullmatch(
                                r"crate(?:::[A-Za-z_][A-Za-z0-9_]*){2,}", mapping[field]):
                            raise InventoryError(f"{identity}: invalid state resume {field}")
                    if not isinstance(mapping.get("reason"), str) or not mapping["reason"].strip():
                        raise InventoryError(f"{identity}: missing original state resume rationale")
            symbol = review.get("entry_point")
            if not isinstance(symbol, str) or not re.fullmatch(r"crate(?:::[A-Za-z_][A-Za-z0-9_]*){2,}", symbol):
                raise InventoryError(f"{identity}: invalid handwritten Rust symbol")
            keywords = {"as", "break", "const", "continue", "crate", "else", "enum", "extern", "false",
                        "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
                        "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait",
                        "true", "type", "unsafe", "use", "where", "while", "async", "await", "dyn"}
            if any(part in keywords for part in symbol.split("::")[1:]):
                raise InventoryError(f"{identity}: Rust symbol contains a keyword")
            source = review.get("source_path")
            crate_name = "hp2-core" if identity.split(".")[0] == "Core" else "hp2-engine"
            base = (root / "crates" / crate_name / "src").resolve()
            if not isinstance(source, str) or Path(source).is_absolute():
                raise InventoryError(f"{identity}: invalid handwritten source path")
            path = (base / source).resolve(strict=True)
            if not path.is_relative_to(base) or path.suffix != ".rs" or not path.is_file() or path.name.startswith("generated_"):
                raise InventoryError(f"{identity}: source is not a handwritten crate file")
            module = symbol.split("::")[1:-1]
            expected = list(path.relative_to(base).with_suffix("").parts)
            if expected[-1] == "mod":
                expected.pop()
            if module != expected:
                raise InventoryError(f"{identity}: symbol module does not match source file")
            text = path.read_text(encoding="utf-8")
            if proof.get("source_sha256") != digest(path.read_bytes()) or proof.get("entry_point") != symbol:
                raise InventoryError(f"{identity}: handwritten source evidence mismatch")
            if not re.search(r"\bfn\s+" + re.escape(symbol.split("::")[-1]) + r"\s*\(", text):
                raise InventoryError(f"{identity}: handwritten function declaration not found")
            if kind == "state":
                prefix = "::".join(symbol.split("::")[:-1]) + "::"
                for mapping in review["resume_mappings"]:
                    continuation = mapping["continuation"]
                    entry = mapping["entry_point"]
                    if not continuation.startswith(prefix) or not entry.startswith(prefix):
                        raise InventoryError(f"{identity}: resume symbols are outside the audited state module")
                    if not re.search(r"\bpub\s+const\s+" + re.escape(continuation.split("::")[-1]) +
                                     r"\s*:\s*NativeStateContinuation\b", text):
                        raise InventoryError(f"{identity}: audited continuation declaration is missing")
                    if not re.search(r"\bfn\s+" + re.escape(entry.split("::")[-1]) + r"\s*\(", text):
                        raise InventoryError(f"{identity}: audited continuation body is missing")
        elif status == "native-owner":
            if not isinstance(review.get("entry_point"), str) or not review["entry_point"].strip() or proof.get("entry_point") != review["entry_point"]:
                raise InventoryError(f"{identity}: native owner entry point is missing or unaudited")
            source = proof.get("source_path")
            if not isinstance(source, str) or Path(source).is_absolute():
                raise InventoryError(f"{identity}: native owner evidence lacks source path")
            path = (root / source).resolve(strict=True)
            if not path.is_relative_to(root) or not path.is_file() or digest(path.read_bytes()) != proof.get("source_sha256"):
                raise InventoryError(f"{identity}: native owner source evidence mismatch")
            if review["entry_point"].split("::")[-1] not in path.read_text(encoding="utf-8"):
                raise InventoryError(f"{identity}: native owner symbol absent from source")
        elif status != "metadata-only":
            raise InventoryError(f"{identity}: unsupported status for {kind}")
    return list(original.values()), pending


def rust_bytes(value):
    return "[" + ", ".join(f"0x{value[i:i + 2]}" for i in range(0, 64, 2)) + "]"


def field_descriptor(field):
    type_name = "None" if field["type_identity"] is None else f"Some({rust_string(field['type_identity'])})"
    inner = "None" if field.get("inner") is None else f"Some(&{field_descriptor(field['inner'])})"
    fixed_count = "None" if field.get("fixed_count") is None else f"Some({field['fixed_count']})"
    return ("ScriptFieldDescriptor { identity: " + rust_string(field["identity"]) +
            ", kind: " + rust_string(field["kind"]) +
            f", offset: {field['offset']}, element_size: {field['element_size']}, array_dim: {field['array_dim']},"
            f" property_flags: {field['property_flags']}, bit_mask: {field['bit_mask']}, type_identity: {type_name},"
            f" inner: {inner}, fixed_count: {fixed_count} }}")


def generated_name(identity):
    stem = re.sub(r"[^A-Za-z0-9_]", "_", identity).upper()
    return "FIELD_" + stem + "_" + digest(identity.encode())[:12].upper()


def emit_bindings(args):
    recorded = read_json(args.inventory)
    actual = build_inventory(args.data_root, args.layouts, recorded.get("script_metadata_path"))
    for key in ("schema_version", "data_root", "layouts_sha256", "script_metadata_path", "script_metadata_sha256", "container_count", "counts", "containers", "types", "type_exports"):
        if recorded.get(key) != actual[key]:
            raise InventoryError(f"inventory mismatch: {key}")
    definitions, _ = reviewed_definitions(recorded, actual, args.source_root, allow_pending=args.allow_pending)
    root = Path(args.source_root).resolve(strict=True)
    by_identity = {engine_name_key(item["identity"]): item for item in definitions}
    def receiver_fields(definition):
        owner = by_identity.get(engine_name_key(definition["outer"]))
        while owner is not None and owner["kind"] != "class":
            owner = by_identity.get(engine_name_key(owner["outer"]))
        if owner is None:
            raise InventoryError(f"{definition['identity']}: missing declaring class")
        available = {}
        seen = set()
        while owner is not None:
            name = engine_name_key(owner["identity"])
            if name in seen:
                raise InventoryError(f"{definition['identity']}: cyclic class ancestry")
            seen.add(name)
            for field in owner["layout"]["fields"]:
                available[engine_name_key(field["identity"])] = field
            parent = owner["super"]
            owner = by_identity.get(engine_name_key(parent)) if parent else None
            if parent and owner is None:
                raise InventoryError(f"{definition['identity']}: unresolved class ancestry {parent}")
        result = []
        for name in definition["review"].get("receiver_fields", []):
            field = available.get(engine_name_key(name))
            if field is None:
                raise InventoryError(f"{definition['identity']}: receiver field outside declaring ancestry: {name}")
            result.append(field)
        return result
    outputs = {}
    for core, crate_name in ((True, "hp2-core"), (False, "hp2-engine")):
        owner = "crate" if core else "hp2_core"
        binding_types = "ScriptBindingDescriptor"
        if any(item["kind"] in ("function", "state") and
               (item["identity"].split(".")[0] == "Core") == core and
               item["review"]["status"] in ("compiled-body", "authored-empty")
               for item in definitions):
            binding_types += ", ScriptFieldDescriptor"
        if any(item["kind"] == "function" and
               (item["identity"].split(".")[0] == "Core") == core and
               item["review"]["status"] in ("compiled-body", "authored-empty")
               for item in definitions):
            binding_types += ", ScriptSignature"
        registry = ["// @generated by Build/script_port.py; do not edit.",
                    f"use {owner}::script_binding::{{{binding_types}}};",
                    f"use {owner}::script_state_binding::StateBindingDescriptor;",
                    "", "pub static SCRIPT_BINDINGS: &[ScriptBindingDescriptor] = &["]
        accessors = ["// @generated by Build/script_port.py; do not edit.",
                     f"use {owner}::script_binding::ScriptFieldDescriptor;", ""]
        field_names = {}
        def append_field(field):
            name = generated_name(field["identity"])
            if name in field_names:
                if field_names[name] != field:
                    raise InventoryError(f"conflicting accessor for {field['identity']}")
                return
            field_names[name] = field
            accessors.append(f"pub const {name}_OFFSET: usize = {field['offset']};")
            accessors.append(f"pub const {name}_MASK: u32 = {field['bit_mask']};")
            accessors.append(f"pub static {name}: ScriptFieldDescriptor = {field_descriptor(field)};")
            if field["inner"] is not None:
                append_field(field["inner"])
        for definition in sorted(definitions, key=lambda item: item["identity"]):
            if (definition["identity"].split(".")[0] == "Core") != core:
                continue
            layout = definition["layout"]
            if definition["kind"] in ("class", "function"):
                for field in layout["fields"]:
                    append_field(field)
            review = definition["review"]
            if definition["kind"] != "function" or review["status"] not in ("compiled-body", "authored-empty"):
                continue
            fields = ", ".join(field_descriptor(field) for field in layout["fields"])
            receiver = ", ".join(field_descriptor(field) for field in receiver_fields(definition))
            registry.extend(["    ScriptBindingDescriptor {",
                             f"        identity: {rust_string(definition['identity'])},",
                             f"        package_sha256: {rust_bytes(definition['package_sha256'])},",
                             f"        body_sha256: {rust_bytes(review['body']['sha256'])},",
                             "        signature: ScriptSignature {",
                             f"            properties_size: {layout['properties_size']}, properties_align: {layout['properties_align']},",
                             f"            parms_size: {layout['parms_size']}, num_parms: {layout['num_parms']},",
                             f"            return_value_offset: {layout['return_value_offset']}, function_flags: {layout['function_flags']},",
                             f"            fields: &[{fields}],",
                             "        },",
                             f"        receiver_fields: &[{receiver}],",
                             f"        body: {review['entry_point']},",
                             f"        entry: {owner}::script_runtime::local_entry::<{layout['properties_size']}, {layout['properties_align']}>,",
                             "    },"])
        for record in sorted(actual["types"], key=lambda item: item["identity"]):
            if record["kind"] == "struct" and (record["identity"].split(".")[0] == "Core") == core:
                for field in record["fields"]:
                    append_field(field)
        registry.append("];")
        registry.extend(["", "pub static STATE_BINDINGS: &[StateBindingDescriptor] = &["])
        for definition in sorted(definitions, key=lambda item: item["identity"]):
            if (definition["identity"].split(".")[0] == "Core") != core:
                continue
            review = definition["review"]
            if definition["kind"] != "state" or review["status"] != "compiled-body":
                continue
            layout = definition["layout"]
            resumes = ", ".join(mapping["continuation"] for mapping in review["resume_mappings"])
            receiver = ", ".join(field_descriptor(field) for field in receiver_fields(definition))
            registry.extend(["    StateBindingDescriptor {",
                             f"        identity: {rust_string(definition['identity'])},",
                             f"        package_sha256: {rust_bytes(definition['package_sha256'])},",
                             f"        export_index: {definition['export_index']},",
                             f"        body_sha256: {rust_bytes(review['body']['sha256'])},",
                             f"        script_size: {layout['script_size']}, label_table_offset: {layout['label_table_offset']},",
                             f"        probe_mask: {layout['probe_mask']}, ignore_mask: {layout['ignore_mask']}, state_flags: {layout['state_flags']},",
                             f"        receiver_fields: &[{receiver}],",
                             f"        resumes: &[{resumes}],",
                             "    },"])
        registry.append("];")
        directory = root / "crates" / crate_name / "src" / "compiled_script"
        selected = ((args.core_registry, args.core_accessors) if core else
                    (args.engine_registry, args.engine_accessors))
        for requested, name, lines in zip(selected, ("generated_registry.rs", "generated_accessors.rs"), (registry, accessors)):
            path = directory / name
            if Path(requested).absolute() != path or path.is_symlink() or not directory.resolve().is_relative_to(root):
                raise InventoryError(f"output is not the permitted generated path: {requested}")
            if path.exists() and not path.read_text(encoding="utf-8").startswith("// @generated by Build/script_port.py;"):
                raise InventoryError(f"refusing to overwrite non-generated file: {path}")
            outputs[path] = "\n".join(lines) + "\n"
    for path, content in outputs.items():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")


def verify(args):
    recorded = read_json(args.inventory)
    if recorded.get("schema_version") != 1:
        raise InventoryError("unsupported inventory schema")
    actual = build_inventory(args.data_root, args.layouts, recorded.get("script_metadata_path"))
    for key in ("data_root", "layouts_sha256", "script_metadata_path", "script_metadata_sha256", "container_count", "counts", "containers", "types", "type_exports"):
        if recorded.get(key) != actual[key]:
            raise InventoryError(f"inventory mismatch: {key}")
    _, pending = reviewed_definitions(recorded, actual, args.source_root, allow_pending=True)
    if args.final and pending:
        raise InventoryError(f"final acceptance blocked: {len(pending)} definitions have unresolved review/evidence")
    write_json(args.output, {"schema_version": 1, "integrity": "verified",
                             "final_acceptance": args.final and not pending,
                             "unresolved_definitions": len(pending), "counts": actual["counts"]})


def audit_source(args):
    from script_source_audit import audit_units

    recorded = read_json(args.inventory)
    actual = build_inventory(args.data_root, args.layouts, recorded.get("script_metadata_path"))
    if recorded != actual:
        raise InventoryError("source audit requires an unaltered, matching census")
    write_json(args.output, audit_units(actual, args.unit_audit, args.data_root))


def audit_defaults(args):
    from script_defaults_audit import audit_defaults as decode_defaults

    recorded = read_json(args.inventory)
    actual = build_inventory(args.data_root, args.layouts, recorded.get("script_metadata_path"))
    if recorded != actual:
        raise InventoryError("default audit requires an unaltered, matching census")
    result = decode_defaults(actual, args.data_root)
    write_json(args.output, result)
    if not result["byte_decoding_complete"]:
        raise InventoryError("default byte decoding incomplete; see the retained audit")


def repair_defaults(args):
    from script_default_source import render_defaults
    from script_defaults_audit import audit_defaults as decode_defaults
    from script_source_audit import audit_units
    from script_source_blocks import replace_defaultproperties

    recorded = read_json(args.inventory)
    actual = build_inventory(args.data_root, args.layouts, recorded.get("script_metadata_path"))
    if recorded != actual:
        raise InventoryError("default source repair requires an unaltered, matching census")
    defaults = read_json(args.default_audit)
    if defaults != decode_defaults(actual, args.data_root) or not defaults["byte_decoding_complete"]:
        raise InventoryError("default source repair requires matching, completely decoded original tags")
    audit_units(actual, args.unit_audit, args.data_root)
    units = read_json(args.unit_audit)
    classes = keyed(defaults["classes"], "default audit classes")
    source_root = Path(args.unit_audit).resolve(strict=True).parent
    output = Path(args.output).absolute()
    output.mkdir(parents=True, exist_ok=False)
    repaired = []
    for unit in units["units"]:
        relative = Path(unit["source"])
        source_path = (source_root / relative).resolve(strict=True)
        if relative.is_absolute() or not source_path.is_relative_to(source_root) or ".." in relative.parts:
            raise InventoryError(f"{unit['identity']}: source path leaves recovery directory")
        content = source_path.read_bytes()
        if digest(content) != unit["source_sha256"]:
            raise InventoryError(f"{unit['identity']}: source changed during repair")
        if unit["kind"] == "class":
            original_sha = digest(content)
            block = render_defaults(actual, classes[unit["identity"]])
            content = replace_defaultproperties(content.decode("utf-8"), block).encode("utf-8")
            repaired.append({"identity": unit["identity"], "original_source_sha256": original_sha,
                             "source_sha256": digest(content), "original_tags": len(classes[unit["identity"]]["tags"])})
        destination = output / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        with destination.open("xb") as stream:
            stream.write(content)
        unit["source_sha256"] = digest(content)
    write_json(output / "unit-audit.json", units)
    write_json(output / "default-source-repair.json", {
        "schema_version": 1, "inventory_sha256": digest(Path(args.inventory).read_bytes()),
        "default_audit_sha256": digest(Path(args.default_audit).read_bytes()),
        "original_unit_audit_sha256": digest(Path(args.unit_audit).read_bytes()),
        "original_source_root": str(source_root), "classes": repaired,
        "snapshot_mismatches_retained": defaults["counts"]["tag_mismatches"],
        "semantic_review_accepted": False,
    })


def analyze(args):
    from script_defaults_audit import audit_defaults as decode_defaults
    from script_map_domains import analyze as map_domains
    from script_name_domains import analyze as name_domains
    from script_semantic_graph import analyze as semantic_graph
    from script_source_audit import audit_units

    recorded = read_json(args.inventory)
    actual = build_inventory(args.data_root, args.layouts, recorded.get("script_metadata_path"))
    if recorded != actual:
        raise InventoryError("analysis requires an unaltered, matching census")
    output = Path(args.output).absolute()
    output.mkdir(parents=True, exist_ok=False)
    operands = audit_units(actual, args.unit_audit, args.data_root)
    write_json(output / "source-operand-audit.json", operands)
    defaults = read_json(args.default_audit)
    if defaults != decode_defaults(actual, args.data_root) or not defaults["byte_decoding_complete"]:
        raise InventoryError("analysis requires matching, completely decoded original defaults")
    units = read_json(args.unit_audit)
    frozen = read_json(args.frozen_manifest)
    graph = semantic_graph(actual, args.data_root, units)
    write_json(output / "semantic-graph.json", graph)
    names = name_domains(actual, args.data_root, defaults, frozen)
    write_json(output / "name-domains.json", names)
    maps = map_domains(actual, args.data_root, units, frozen)
    write_json(output / "map-domains.json", maps)
    summaries = keyed(operands["units"], "operand audit")
    definitions = keyed(actual["definitions"], "conversion definitions")
    for row in graph["definitions"]:
        definition = definitions[row["identity"]]
        review = definition["review"]
        review["calls"] = row["callsites"]
        review["recovery_diagnostics"] = summaries[row["identity"]]["diagnostics"]
        review["dynamic_name_domains"] = row["dynamic_target_sites"]
        review["latent_sites"] = row["latent_call_evidence"]
        review["replication_regions"] = row["replication_regions"]
        review["proposed_rust"] = row["rust_proposal"]
        review["save_resume_candidates"] = row["possible_resume_offsets"]
        review["resume_obligations"] = row["resume_obligations"]
        review["dynamic_domain_evidence"] = ["name-domains.json", "map-domains.json"]
        for site in review["dynamic_name_domains"]:
            site["candidate_universe_evidence"] = {
                "declarations": "name-domains.json#/frozen_candidate_universes/universes",
                "objects_and_package_names": "name-domains.json#/container_catalog",
                "configured_and_authored_names": ["name-domains.json", "map-domains.json"],
                "status": "conservative frozen candidate accounting; not receiver/state resolution or runtime target success",
            }
    actual["analysis"] = {
        "input_inventory_sha256": digest(Path(args.inventory).read_bytes()),
        "unit_audit_sha256": digest(Path(args.unit_audit).read_bytes()),
        "default_audit_sha256": digest(Path(args.default_audit).read_bytes()),
        "frozen_manifest_sha256": digest(Path(args.frozen_manifest).read_bytes()),
        "sidecars": {path.name: digest(path.read_bytes()) for path in sorted(output.glob("*.json"))},
        "name_evidence_traversal_complete": names["evidence_traversal_complete"],
        "map_evidence_complete": maps["complete"],
        "map_property_traversal_complete": maps["property_traversal_complete"],
        "external_resource_accounting": maps["external_resource_accounting"],
        "frozen_candidate_universe_accounting": names["frozen_candidate_universes"]["frozen_declaration_accounting_complete"],
        "frozen_label_decoding_complete": names["frozen_candidate_universes"]["universes"]["labels"]["decoding_complete"],
        "resume_obligation_counts": graph["completion"]["resume_obligation_counts"],
        "graph_unknowns": len(graph["unknowns"]), "semantic_review_accepted": False,
    }
    write_json(output / "conversion-ledger.json", actual)
    write_json(output / "result.json", {"counts": actual["counts"], "graph": graph["completion"],
        "names": names["counts"], "maps": maps["counts"], "map_evidence_complete": maps["complete"],
        "map_property_traversal_complete": maps["property_traversal_complete"],
        "external_resource_accounting": maps["external_resource_accounting"],
        "frozen_candidate_universe_accounting": names["frozen_candidate_universes"]["frozen_declaration_accounting_complete"],
        "frozen_label_decoding_complete": names["frozen_candidate_universes"]["universes"]["labels"]["decoding_complete"],
        "resume_obligation_counts": graph["completion"]["resume_obligation_counts"],
        "semantic_review_accepted": False, "final_acceptance": False})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    census = commands.add_parser("census", help="scan all package-tagged files and join resolved layouts")
    census.add_argument("--data-root", required=True)
    census.add_argument("--layouts", required=True)
    census.add_argument("--script-metadata", help="explicit recovery script-metadata.json for corroborated class spans")
    census.add_argument("--output", required=True)
    check = commands.add_parser("verify", help="rescan and validate inventory integrity")
    check.add_argument("--inventory", required=True)
    check.add_argument("--data-root", required=True)
    check.add_argument("--layouts", required=True)
    check.add_argument("--output", required=True)
    check.add_argument("--source-root", help="repository root containing reviewed sources and evidence")
    check.add_argument("--final", action="store_true")
    recovery = commands.add_parser("recover", help="run the catalog-driven offline exporter")
    recovery.add_argument("--inventory", required=True)
    recovery.add_argument("--data-root", required=True)
    recovery.add_argument("--layouts", required=True)
    recovery.add_argument("--exporter", required=True, help="compiled generalized RetailExport.dll")
    recovery.add_argument("--runtime", required=True, help="explicit dotnet executable")
    recovery.add_argument("--producer-dir", required=True, help="copied exporter source directory")
    recovery.add_argument("--output", required=True, help="new artifact directory")
    bindings = commands.add_parser("emit-bindings", help="generate bindings after ABI and reviewed bodies exist")
    bindings.add_argument("--inventory", required=True)
    bindings.add_argument("--data-root", required=True)
    bindings.add_argument("--layouts", required=True)
    bindings.add_argument("--source-root", required=True)
    bindings.add_argument("--allow-pending", action="store_true",
                          help="emit reviewed functions during migration; leave unresolved definitions unbound (not final acceptance)")
    bindings.add_argument("--core-registry", required=True)
    bindings.add_argument("--core-accessors", required=True)
    bindings.add_argument("--engine-registry", required=True)
    bindings.add_argument("--engine-accessors", required=True)
    source = commands.add_parser("audit-source", help="check recovered operand evidence against frozen package bytes")
    source.add_argument("--inventory", required=True)
    source.add_argument("--data-root", required=True)
    source.add_argument("--layouts", required=True)
    source.add_argument("--unit-audit", required=True)
    source.add_argument("--output", required=True)
    defaults = commands.add_parser("audit-defaults", help="decode original default tags and compare effective snapshots")
    defaults.add_argument("--inventory", required=True)
    defaults.add_argument("--data-root", required=True)
    defaults.add_argument("--layouts", required=True)
    defaults.add_argument("--output", required=True)
    repair = commands.add_parser("repair-defaults", help="materialize original defaults in a new recovered source directory")
    repair.add_argument("--inventory", required=True)
    repair.add_argument("--data-root", required=True)
    repair.add_argument("--layouts", required=True)
    repair.add_argument("--unit-audit", required=True)
    repair.add_argument("--default-audit", required=True)
    repair.add_argument("--output", required=True)
    analysis = commands.add_parser("analyze", help="join original dispatch, defaults, configuration and map-name evidence")
    analysis.add_argument("--inventory", required=True)
    analysis.add_argument("--data-root", required=True)
    analysis.add_argument("--layouts", required=True)
    analysis.add_argument("--unit-audit", required=True)
    analysis.add_argument("--default-audit", required=True)
    analysis.add_argument("--frozen-manifest", required=True)
    analysis.add_argument("--output", required=True, help="new artifact directory")
    args = parser.parse_args()
    try:
        if args.command == "census":
            write_json(args.output, build_inventory(args.data_root, args.layouts, args.script_metadata))
        elif args.command == "verify":
            verify(args)
        elif args.command == "recover":
            recover(args)
        elif args.command == "audit-source":
            audit_source(args)
        elif args.command == "audit-defaults":
            audit_defaults(args)
        elif args.command == "repair-defaults":
            repair_defaults(args)
        elif args.command == "analyze":
            analyze(args)
        else:
            emit_bindings(args)
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"script_port: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
