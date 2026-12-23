#!/usr/bin/env python3
"""Offline map property evidence; this is not a script or cutscene interpreter."""
from __future__ import annotations

import collections
import hashlib
from pathlib import Path

try:
    from . import package79_reference as package
    from . import script_defaults_audit as defaults
    from . import smoke_maps
    from . import game_test
except ImportError:
    import package79_reference as package
    import script_defaults_audit as defaults
    import smoke_maps
    import game_test

HAS_STACK = 0x02000000
ERRORS = (defaults.AuditError, package.PackageFormatError, game_test.GameTestError,
          OSError, ValueError, IndexError, KeyError, TypeError, UnicodeError)


def _fields(decoder, identity):
    """Keep the known derived fields even when a native ancestor is absent."""
    result, seen = {}, set()
    while identity is not None:
        folded = defaults.key(identity)
        defaults.require(folded not in seen, f"cyclic class inheritance at {identity}")
        seen.add(folded)
        record = decoder.classes.get(folded)
        if record is None:
            return result, f"missing class schema {identity}"
        layout = record["layout"]
        for field in layout["fields"]:
            result.setdefault(defaults.key(field["identity"].rsplit(".", 1)[-1]), field)
        identity = layout["super"]
    return result, None


def _text_values(field, value, path):
    """Extract only strings whose decoded field type is known, with nested indices."""
    kind = field["kind"]
    if kind == "Core.StrProperty":
        units = value["units"]
        if units and units[-1] == 0:
            units = units[:-1]
        yield {"path": path, "text": "".join(chr(unit) for unit in units)}
    elif kind in ("Core.NameProperty", "Core.ObjectProperty", "Core.ClassProperty") and value is not None:
        yield {"path": path, "text": value, "category": kind}
    elif kind == "Core.ArrayProperty":
        for index, item in enumerate(value):
            yield from _text_values(field["inner"], item, path + [index])
    # Struct members can carry string/name values; the decoder supplies their
    # identities but the member schema must be consulted by the caller.


def _collect_text(decoder, field, value, path):
    if field["kind"] == "Core.StructProperty":
        members = {defaults.key(f["identity"]): f for f in
                   decoder.fields(field["type_identity"], decoder.types)}
        for member in value:
            schema = members[defaults.key(member["identity"])]
            item = member["value"]
            if schema["array_dim"] == 1:
                yield from _collect_text(decoder, schema, item, path + [schema["identity"]])
            else:
                for index, element in enumerate(item):
                    yield from _collect_text(decoder, schema, element, path + [schema["identity"], index])
    elif field["kind"] == "Core.ArrayProperty":
        for index, item in enumerate(value):
            yield from _collect_text(decoder, field["inner"], item, path + [index])
    else:
        yield from _text_values(field, value, path)


def _cutscene_class(decoder, identity):
    seen = set()
    while identity is not None:
        key = defaults.key(identity)
        if key == "HGAME.CUTSCENE":
            return True
        if key in seen or key not in decoder.classes:
            return False
        seen.add(key)
        identity = decoder.classes[key]["layout"]["super"]
    return False


def _cutscene_files(root, row, decoder, frozen_files):
    definition = decoder.classes.get(defaults.key(row["class_identity"]))
    defaults.require(definition is not None, "CutScene class lacks canonical defaults")
    layout = definition["layout"]
    snapshots = {defaults.key(item["field"]): item["value"] for item in layout["inherited_defaults"]}
    snapshots.update({defaults.key(field["identity"]): field["default"] for field in layout["fields"]})
    fields, _ = _fields(decoder, row["class_identity"])

    def values(name):
        field = fields.get(name)
        defaults.require(field is not None and field["kind"] == "Core.StrProperty",
                         f"CutScene {name} is not a canonical string property")
        key = defaults.key(field["identity"])
        defaults.require(key in snapshots, f"CutScene {name} lacks default values")
        initial = snapshots[key]
        initial = [initial] if field["array_dim"] == 1 else initial
        defaults.require(isinstance(initial, list) and len(initial) == field["array_dim"],
                         f"CutScene {name} has inconsistent default dimensions")
        effective = [{"value": value, "origin": "canonical-class-default",
                      "class_identity": row["class_identity"], "field": field["identity"],
                      "array_index": index} for index, value in enumerate(initial)]
        for tag in row["tags"]:
            if defaults.key(tag["name"]["text"]) == name:
                defaults.require("error" not in tag, f"CutScene {name} override failed decoding")
                effective[tag["array_index"]] = {"value": tag["decoded_value"],
                    "origin": "map-property-tag", "field": field["identity"],
                    "array_index": tag["array_index"], "tag_offset": tag["tag_offset"]}
        for item in effective:
            texts = list(_collect_text(decoder, field, item["value"], []))
            defaults.require(len(texts) == 1, f"CutScene {name} has ambiguous string value")
            item["text"] = texts[0]["text"]
        return effective

    try:
        filename = values("FILENAME")
        defaults.require(len(filename) == 1, "CutScene FileName is not scalar")
        threads = values("ATHREADSCRIPTS")
        row["cutscene_sources"] = {"filename": filename[0], "inline_threads": threads,
                                  "selected_source": "disk" if filename[0]["text"] else "inline"}
        for thread in threads:
            thread["lines"] = [{"character_offset": offset, "text": text}
                               for offset, text in game_test._inline_cutscript_lines(thread["text"])]
        if not filename[0]["text"]:
            row["cutscene_sources"]["external_resource"] = {"availability": "not_required"}
            return
        requested = Path("System/Cutscenes/" + filename[0]["text"] + ".int")
        defaults.require(not requested.is_absolute() and ".." not in requested.parts,
                         "cutscene file escapes data root")
        resource = {"requested_path": requested.as_posix(), "availability": "unverified",
                    "reference": filename[0], "package_path": row["package_path"],
                    "export_index": row["export_index"], "actor_identity": row["identity"],
                    "class_identity": row["class_identity"]}
        row["cutscene_sources"]["external_resource"] = resource
        key = defaults.key(requested.as_posix())
        frozen = frozen_files.get(key)
        if frozen is None:
            resource["availability"] = "absent_from_frozen_manifest"
            resource["failure_type"] = "missing_authored_external_resource"
            resource["error_index"] = len(row["errors"])
            row["errors"].append({"source": "effective CutScene strings",
                                  "error": f"CutScene file absent from frozen inputs: {filename[0]['text']}"})
            return
        relative = Path(frozen["path"])
        path = (root / relative).resolve(strict=True)
        defaults.require(not relative.is_absolute() and ".." not in relative.parts
                         and path.is_relative_to(root), "cutscene file escapes data root")
        data = path.read_bytes()
        defaults.require(hashlib.sha256(data).hexdigest() == frozen["sha256"],
                         f"CutScene file differs from frozen input: {relative}")
        lines = [{"thread_index": thread, "line_index": line, "text": text}
                 for thread in range(len(threads))
                 for line, text in game_test._ini_localize_rows(data, thread)]
        row["cutscene_sources"]["disk"] = {"path": path.relative_to(root).as_posix(),
            "sha256": hashlib.sha256(data).hexdigest(), "lines": lines}
        resource["availability"] = "verified_frozen_resource"
    except ERRORS as exc:
        row["errors"].append({"source": "effective CutScene strings", "error": str(exc)})


def _export(data, parsed, relative, index, decoder, schema_cache):
    export = parsed.exports[index]
    identity = parsed.resolver.export_path(index)
    cls = parsed.resolver.ref_path(export.class_ref)
    row = {"package_path": relative, "export_index": index, "identity": identity, "class_identity": cls,
           "class_ref": export.class_ref, "object_flags": export.object_flags,
           "serial_offset": export.serial_offset, "serial_size": export.serial_size,
           "tags": [], "errors": [], "unknowns": [], "property_prefix_complete": False}
    if not export.serial_size:
        row["unknowns"].append("no serialized property stream")
        return row
    start = export.serial_offset
    defaults.require(start is not None and 0 <= start <= start + export.serial_size <= len(data),
                     f"invalid export extent for {identity}")
    end = start + export.serial_size
    cursor = package.Cursor(data[:end], relative, start, identity)
    if export.object_flags & HAS_STACK:
        node = defaults.reference(cursor, parsed)
        state = defaults.reference(cursor, parsed)
        probe = int.from_bytes(cursor.take(8), "little")
        latent = cursor.i32()
        code_offset = cursor.compact_index() if node["ref"] else None
        row["stack"] = {"node": node, "state_node": state, "probe_mask": probe,
                        "latent_action": latent, "code_offset": code_offset}
    row["properties_offset"] = cursor.pos
    if cls is None:
        fields, schema_error = {}, "export has no class reference"
    else:
        folded = defaults.key(cls)
        if folded not in schema_cache:
            schema_cache[folded] = _fields(decoder, cls)
        fields, schema_error = schema_cache[folded]
    row["class_schema_diagnostic"] = schema_error
    while True:
        try:
            entry = defaults.tag(cursor, parsed)
            if entry is None:
                row["property_prefix_complete"] = True
                row["properties_end"] = cursor.pos
                row["native_tail_size"] = end - cursor.pos
                row["native_tail_decoded"] = False
                break
            size = 0 if entry["wire_type"] == 3 else entry["size"]
            payload = cursor.take(size)
        except ERRORS as exc:
            row["errors"].append({"offset": cursor.pos, "error": str(exc)})
            break
        entry["payload_size"] = size
        entry["payload_sha256"] = hashlib.sha256(payload).hexdigest()
        row["tags"].append(entry)
        try:
            field = fields.get(defaults.key(entry["name"]["text"]))
            defaults.require(field is not None, f"unresolved field {entry['name']['text']} in {cls}")
            entry["field_identity"] = field["identity"]
            entry["field_kind"] = field["kind"]
            defaults.require(defaults.WIRE_TYPES.get(field["kind"]) == entry["wire_type"],
                             f"wire type mismatch for {field['identity']}")
            defaults.require(0 <= entry["array_index"] < field["array_dim"],
                             f"array index out of range for {field['identity']}")
            if entry["wire_type"] == 10:
                type_id = field.get("type_identity")
                defaults.require(isinstance(type_id, str) and
                                 defaults.key(type_id.rsplit(".", 1)[-1]) == defaults.key(entry["struct_name"]["text"]),
                                 f"struct type mismatch for {field['identity']}")
            if entry["wire_type"] == 3:
                value = bool(entry["info"] & 128)
                references = []
            else:
                pc = package.Cursor(payload, relative, 0, field["identity"])
                pc.references = []
                value = decoder.decode(pc, parsed, field)
                defaults.require(pc.pos == len(payload), f"payload consumption {pc.pos}/{len(payload)} for {field['identity']}")
                references = pc.references
            entry["decoded_value"] = value
            entry["references"] = references
            texts = list(_collect_text(decoder, field, value, []))
            # The shared FString reader verifies termination and exact text for
            # top-level strings, rather than interpreting arbitrary bytes.
            if field["kind"] == "Core.StrProperty":
                texts[0]["text"] = smoke_maps._decode_fstring(payload, relative, field["identity"])
            if texts:
                entry["text_values"] = texts
            if defaults.key(entry["name"]["text"]) == "ATHREADSCRIPTS":
                entry["cutscene_lines"] = [
                    {"character_offset": offset, "text": text}
                    for item in texts for offset, text in game_test._inline_cutscript_lines(item["text"])
                ]
        except ERRORS as exc:
            entry["error"] = str(exc)
            row["errors"].append({"tag_offset": entry["tag_offset"], "error": str(exc)})
    return row


def analyze(census: dict, data_root: Path, unit_audit: dict, frozen_manifest: dict) -> dict:
    """Traverse every inventoried retail map export without executing scripts.

    Class/default snapshots supply schema only. Property-prefix completion is
    distinct from native-tail decoding and from semantic review.
    """
    root = Path(data_root).resolve(strict=True)
    defaults.require(Path(census["data_root"]).resolve() == root, "census data root mismatch")
    defaults.require(unit_audit.get("schema_version") == 1 and isinstance(unit_audit.get("units"), list),
                     "invalid original-token unit audit")
    decoder = defaults.Decoder(census)
    defaults.require(Path(frozen_manifest["data_root"]).resolve() == root
                     and frozen_manifest["profile"] == "retail-only", "frozen retail root mismatch")
    frozen_files = {defaults.key(entry["path"]): entry for entry in frozen_manifest["files"]}
    defaults.require(len(frozen_files) == len(frozen_manifest["files"]),
                     "frozen file paths collide under engine name comparison")
    cache = {}
    maps = []
    containers = [c for c in census["containers"] if Path(c["path"]).suffix.lower() == ".unr"]
    for container in containers:
        relative = container["path"]
        item = {"package_path": relative, "package": container["package"],
                "package_sha256": container["sha256"], "exports": [], "errors": []}
        maps.append(item)
        try:
            path = (root / relative).resolve(strict=True)
            defaults.require(path.is_relative_to(root), f"package path escapes root: {relative}")
            data = path.read_bytes()
            defaults.require(len(data) == container["size"] and hashlib.sha256(data).hexdigest() == container["sha256"],
                             f"package size/hash mismatch: {relative}")
            parsed = package.PackageReader(relative, data).parse()
            defaults.require(parsed.summary["version"] == container["version"]
                             and parsed.summary["licensee"] == container["licensee"],
                             f"package profile differs from frozen census: {relative}")
            item["export_count"] = len(parsed.exports)
            for index in range(len(parsed.exports)):
                try:
                    row = _export(data, parsed, relative, index, decoder, cache)
                    if _cutscene_class(decoder, row["class_identity"]):
                        _cutscene_files(root, row, decoder, frozen_files)
                    item["exports"].append(row)
                except ERRORS as exc:
                    item["exports"].append({"export_index": index, "property_prefix_complete": False,
                                            "tags": [], "unknowns": [], "errors": [{"error": str(exc)}]})
        except ERRORS as exc:
            item["errors"].append(str(exc))
    counts = collections.Counter()
    for item in maps:
        counts["maps"] += 1
        counts["map_errors"] += len(item["errors"])
        for row in item["exports"]:
            counts["exports"] += 1
            counts["property_prefixes_complete"] += row["property_prefix_complete"]
            counts["export_errors"] += len(row["errors"])
            counts["export_unknowns"] += len(row["unknowns"])
            counts["tags"] += len(row["tags"])
            counts["text_values"] += sum(len(tag.get("text_values", [])) for tag in row["tags"])
            counts["references"] += sum(len(tag.get("references", [])) for tag in row["tags"])
    complete = bool(maps) and not counts["map_errors"] and all(
        len(item["exports"]) == item.get("export_count", -1) and all(
            row["property_prefix_complete"] and not row["errors"] and not row["unknowns"]
            for row in item["exports"]) for item in maps)
    # The legacy completion flag includes missing external content. Keep it
    # unchanged while exposing property traversal and bounded resource
    # accounting independently; neither implies native-tail or semantic review.
    property_traversal_complete = bool(maps) and not counts["map_errors"] and all(
        len(item["exports"]) == item.get("export_count", -1) and all(
            row["property_prefix_complete"] and not row["unknowns"] and not any(
                error.get("source") != "effective CutScene strings" for error in row["errors"])
            for row in item["exports"]) for item in maps)
    resource_counts = collections.Counter()
    unaccounted_resource_errors = 0
    for item in maps:
        for row in item["exports"]:
            resource = row.get("cutscene_sources", {}).get("external_resource")
            if resource is not None:
                resource_counts[resource["availability"]] += 1
            accounted_index = (resource.get("error_index") if resource and
                               resource.get("failure_type") == "missing_authored_external_resource"
                               else None)
            unaccounted_resource_errors += sum(
                error.get("source") == "effective CutScene strings" and index != accounted_index
                for index, error in enumerate(row["errors"]))
    resource_accounting_complete = (property_traversal_complete and
                                    not unaccounted_resource_errors and
                                    not resource_counts["unverified"])
    resource_availability_complete = (resource_accounting_complete and
                                      not resource_counts["absent_from_frozen_manifest"])
    return {"schema_version": 1, "data_root": str(root),
            "provenance": {"census": "canonical conversion ledger", "unit_audit_schema_version": unit_audit["schema_version"],
                           "unit_audit_unit_count": len(unit_audit["units"]),
                           "reader": "package79_reference", "property_schema": "canonical census layouts"},
            "counts": dict(counts), "maps": maps, "complete": complete,
            "property_traversal_complete": property_traversal_complete,
            "external_resource_accounting": {
                "scope": "recognized CutScene effective sources",
                "availability_counts": dict(sorted(resource_counts.items())),
                "unaccounted_errors": unaccounted_resource_errors,
                "accounted": resource_accounting_complete,
                "availability_complete": resource_availability_complete},
            "native_payloads_complete": False, "semantic_review_accepted": False}
