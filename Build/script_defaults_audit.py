#!/usr/bin/env python3
"""Offline reconciliation of retail class default tags with canonical snapshots.

``audit_defaults(census, data_root)`` returns evidence only; it never modifies
packages or declares source semantics accepted. Offsets are absolute file offsets.
"""
from __future__ import annotations

import collections
import hashlib
from pathlib import Path

try:
    from . import package79_reference as package
except ImportError:
    import package79_reference as package


class AuditError(ValueError):
    pass


def key(text):
    return text.translate(str.maketrans("abcdefghijklmnopqrstuvwxyz", "ABCDEFGHIJKLMNOPQRSTUVWXYZ"))


def require(condition, message):
    if not condition:
        raise AuditError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def name(cursor, parsed):
    offset = cursor.pos
    index = cursor.compact_index()
    require(0 <= index < len(parsed.names), f"name index {index} outside table")
    result = {"index": index, "text": parsed.names[index].text}
    if hasattr(cursor, "references"):
        cursor.references.append({"kind": "name", "offset": offset, **result})
    return result


def reference(cursor, parsed):
    offset = cursor.pos
    ref = cursor.compact_index()
    require(-len(parsed.imports) <= ref <= len(parsed.exports), f"object reference {ref} outside table")
    result = {"ref": ref, "identity": parsed.resolver.ref_path(ref)}
    if hasattr(cursor, "references"):
        cursor.references.append({"kind": "object", "offset": offset, **result})
    return result


def count(cursor):
    n = cursor.compact_index()
    require(0 <= n <= len(cursor.data) - cursor.pos, f"invalid array count {n}")
    return n


def class_tail(cursor, parsed):
    flags = cursor.u32()
    guid = [cursor.u32() for _ in range(4)]
    dependencies = [{"class": reference(cursor, parsed), "deep": cursor.i32(), "script_text_crc": cursor.u32()}
                    for _ in range(count(cursor))]
    imports = [name(cursor, parsed) for _ in range(count(cursor))]
    return {"class_flags": flags, "guid": guid, "dependencies": dependencies,
            "package_imports": imports, "within": reference(cursor, parsed), "config": name(cursor, parsed)}


def array_index(cursor):
    first = cursor.u8()
    if first < 128:
        return first
    if first < 192:
        return ((first & 127) << 8) | cursor.u8()
    return ((first & 63) << 24) | (cursor.u8() << 16) | (cursor.u8() << 8) | cursor.u8()


def tag(cursor, parsed):
    start = cursor.pos
    prop = name(cursor, parsed)
    if key(prop["text"]) == "NONE":
        return None
    info = cursor.u8()
    kind = info & 15
    struct_name = name(cursor, parsed) if kind == 10 else None
    code = (info >> 4) & 7
    size = (1, 2, 4, 12, 16)[code] if code < 5 else (cursor.u8() if code == 5 else cursor.u16() if code == 6 else cursor.i32())
    require(size >= 0, "negative property tag size")
    index = array_index(cursor) if info & 128 and kind != 3 else 0
    return {"tag_offset": start, "name": prop, "info": info, "wire_type": kind,
            "struct_name": struct_name, "size": size, "array_index": index,
            "payload_offset": cursor.pos}


WIRE_TYPES = {"Core.ByteProperty": 1, "Core.IntProperty": 2, "Core.BoolProperty": 3,
              "Core.FloatProperty": 4, "Core.ObjectProperty": 5, "Core.ClassProperty": 5,
              "Core.NameProperty": 6, "Core.StrProperty": 13, "Core.ArrayProperty": 9,
              "Core.StructProperty": 10, "Core.StringProperty": 7}


class Decoder:
    def __init__(self, census):
        self.types = {}
        self.classes = {}
        for record in census["types"]:
            k = key(record["identity"])
            require(k not in self.types, f"duplicate type {record['identity']}")
            self.types[k] = record
        for record in census["definitions"]:
            if record["kind"] == "class":
                k = key(record["identity"])
                require(k not in self.classes, f"duplicate class {record['identity']}")
                self.classes[k] = record

    def fields(self, identity, table):
        seen = set()
        while identity is not None:
            k = key(identity)
            require(k not in seen, f"cyclic inheritance at {identity}")
            seen.add(k)
            record = table.get(k)
            require(record is not None, f"missing schema {identity}")
            layout = record["layout"] if table is self.classes else record
            if table is self.types:
                require(layout["kind"] == "struct", f"not a struct: {identity}")
            yield from layout["fields"]
            identity = layout["super"]

    def decode(self, cursor, parsed, field, depth=0):
        require(depth < 64, "property nesting exceeds 64")
        kind = field["kind"]
        if kind == "Core.ByteProperty":
            value = cursor.u8()
            enum = field.get("type_identity")
            if enum:
                schema = self.types.get(key(enum))
                require(schema is not None and schema["kind"] == "enum", f"missing enum {enum}")
            return value
        if kind == "Core.IntProperty":
            return cursor.i32()
        if kind == "Core.FloatProperty":
            return {"bits": cursor.u32()}
        if kind == "Core.BoolProperty":
            return cursor.u8() != 0
        if kind == "Core.NameProperty":
            return name(cursor, parsed)["text"]
        if kind in ("Core.ObjectProperty", "Core.ClassProperty"):
            return reference(cursor, parsed)["identity"]
        if kind == "Core.StrProperty":
            n = cursor.compact_index()
            require(abs(n) <= len(cursor.data) - cursor.pos, "string length outside payload")
            if n >= 0:
                units = list(cursor.take(n))
            else:
                raw = cursor.take(-n * 2)
                # Rust replaces invalid UTF-16 sequences rather than retaining surrogates.
                units = [ord(ch) for ch in raw.decode("utf-16le", errors="replace")]
            if units == [0]:
                units = []
            return {"units": units}
        if kind == "Core.ArrayProperty":
            inner = field.get("inner")
            require(isinstance(inner, dict), f"missing array inner for {field['identity']}")
            return [self.decode(cursor, parsed, inner, depth + 1) for _ in range(count(cursor))]
        if kind == "Core.StructProperty":
            identity = field.get("type_identity")
            require(isinstance(identity, str), f"missing struct type for {field['identity']}")
            values = []
            for member in self.fields(identity, self.types):
                if member["property_flags"] & (0x1000 | 0x2000):
                    continue
                dim = member["array_dim"]
                require(dim > 0, f"invalid dimension for {member['identity']}")
                result = [self.decode(cursor, parsed, member, depth + 1) for _ in range(dim)]
                values.append({"identity": member["identity"], "value": result[0] if dim == 1 else result})
            return values
        raise AuditError(f"unsupported binary property kind {kind} for {field['identity']}")


def compare(decoded, snapshot):
    # Struct snapshots also include transient fields, which have no bytes in this
    # persistent stream; compare exactly the members actually serialized.
    if isinstance(decoded, list) and decoded and isinstance(decoded[0], dict) and "identity" in decoded[0]:
        if not isinstance(snapshot, list):
            return False
        indexed = {key(item["identity"]): item["value"] for item in snapshot if isinstance(item, dict) and "identity" in item and "value" in item}
        return all(key(item["identity"]) in indexed and compare(item["value"], indexed[key(item["identity"])]) for item in decoded)
    if isinstance(decoded, list):
        return isinstance(snapshot, list) and len(decoded) == len(snapshot) and all(compare(a, b) for a, b in zip(decoded, snapshot))
    return decoded == snapshot


def audit_class(decoder, definition, data, parsed):
    identity = definition["identity"]
    export = parsed.exports[definition["export_index"]]
    require(parsed.resolver.export_path(definition["export_index"]) == identity, "class export identity mismatch")
    serial = definition["serialized_export"]
    require(export.serial_offset == serial["offset"] and export.serial_size == serial["size"], "class export extent mismatch")
    start, end = serial["offset"], serial["offset"] + serial["size"]
    require(end <= len(data) and digest(data[start:end]) == serial["sha256"], "class export hash mismatch")
    script = definition["original_script"]
    span = script.get("span")
    require(isinstance(span, dict), "unresolved original script span")
    pos, size = span["offset"], span["size"]
    require(start <= pos <= pos + size + 22 <= end, "script/state trailer outside class export")
    require(digest(data[pos:pos + size]) == script["sha256"], "script hash mismatch")
    trailer = data[pos + size:pos + size + 22]
    observed = {"probe_mask": int.from_bytes(trailer[:8], "little"), "ignore_mask": int.from_bytes(trailer[8:16], "little"),
                "label_table_offset": int.from_bytes(trailer[16:18], "little"), "state_flags": int.from_bytes(trailer[18:22], "little")}
    require(observed == script.get("state_trailer"), "state trailer mismatch")
    cursor = package.Cursor(data[:end], definition["package_path"], pos + size + 22, "class default stream")
    tail = class_tail(cursor, parsed)
    require(tail["class_flags"] == definition["layout"]["class_flags"], "class flags mismatch")
    fields = list(decoder.fields(identity, decoder.classes))
    by_name = {}
    for field in fields:
        by_name.setdefault(key(field["identity"].rsplit(".", 1)[-1]), field)
    snapshots = {key(f["identity"]): f["default"] for f in definition["layout"]["fields"]}
    snapshots.update({key(f["field"]): f["value"] for f in definition["layout"]["inherited_defaults"]})
    result = {"identity": identity, "package_path": definition["package_path"], "package_sha256": definition["package_sha256"],
              "export_index": definition["export_index"], "tail_offset": pos + size + 22,
              "class_tail": tail, "defaults_offset": cursor.pos, "tags": [], "errors": []}
    while True:
        entry = tag(cursor, parsed)
        if entry is None:
            break
        payload_start = cursor.pos
        # Bool's value is the high info bit; its nominal tag size is not a payload.
        payload_size = 0 if entry["wire_type"] == 3 else entry["size"]
        payload = cursor.take(payload_size)
        entry.update({"payload_size": payload_size, "payload_hex": payload.hex(), "payload_sha256": digest(payload),
                      "tag_hex": data[entry["tag_offset"]:cursor.pos].hex()})
        result["tags"].append(entry)
        try:
            field = by_name.get(key(entry["name"]["text"]))
            require(field is not None, f"unknown property {entry['name']['text']}")
            entry["field"] = field["identity"]
            require(WIRE_TYPES.get(field["kind"]) == entry["wire_type"], f"wire type mismatch for {field['identity']}")
            index = entry["array_index"]
            require(0 <= index < field["array_dim"], f"array index outside {field['identity']}")
            if entry["wire_type"] == 10:
                type_id = field.get("type_identity")
                require(isinstance(type_id, str) and key(type_id.rsplit(".", 1)[-1]) == key(entry["struct_name"]["text"]), f"struct tag type mismatch for {field['identity']}")
            if entry["wire_type"] == 3:
                value = bool(entry["info"] & 128)
            else:
                payload_cursor = package.Cursor(payload, definition["package_path"], 0, field["identity"])
                payload_cursor.references = []
                value = decoder.decode(payload_cursor, parsed, field)
                entry["references"] = payload_cursor.references
                require(payload_cursor.pos == len(payload), f"payload consumption {payload_cursor.pos}/{len(payload)} for {field['identity']}")
            entry["decoded_value"] = value
            snapshot = snapshots.get(key(field["identity"]))
            require(key(field["identity"]) in snapshots, f"missing snapshot for {field['identity']}")
            if field["array_dim"] != 1:
                require(isinstance(snapshot, list) and len(snapshot) == field["array_dim"], f"invalid snapshot dimension for {field['identity']}")
                snapshot = snapshot[index]
            entry["snapshot_property_flags"] = field["property_flags"]
            entry["snapshot_value"] = snapshot
            entry["snapshot_match"] = compare(value, snapshot)
            if not entry["snapshot_match"]:
                result["errors"].append({"tag_offset": entry["tag_offset"], "error": "canonical snapshot mismatch"})
        except (AuditError, package.PackageFormatError, IndexError, KeyError, ValueError) as exc:
            entry["error"] = str(exc)
            result["errors"].append({"tag_offset": entry["tag_offset"], "error": str(exc)})
    if cursor.pos != end:
        result["errors"].append({"error": f"class export has {end - cursor.pos} trailing bytes"})
    result["defaults_end"] = cursor.pos
    result["byte_decoding_complete"] = cursor.pos == end and all("error" not in entry for entry in result["tags"])
    return result


def audit_defaults(census, data_root):
    """Decode class defaults from verified v79 packages and compare snapshot values.

    Returns JSON-serializable per-class occurrences and errors. An incomplete or
    mismatching result is never accepted. No exporter or runtime is invoked.
    """
    root = Path(data_root).resolve(strict=True)
    require(Path(census["data_root"]).resolve() == root, "census data root mismatch")
    decoder = Decoder(census)
    cache = {}
    classes = []
    for definition in census["definitions"]:
        if definition["kind"] != "class":
            continue
        identity, relative = definition["identity"], definition["package_path"]
        try:
            if relative not in cache:
                path = (root / relative).resolve(strict=True)
                require(path.is_relative_to(root), f"package path escapes root: {relative}")
                data = path.read_bytes()
                reader = package.PackageReader(relative, data)
                parsed = reader.parse()
                require(parsed.summary["version"] == 79 and parsed.summary["licensee"] == 0, "unsupported package profile")
                cache[relative] = (data, parsed, digest(data))
            data, parsed, sha = cache[relative]
            require(sha == definition["package_sha256"], "package SHA-256 mismatch")
            classes.append(audit_class(decoder, definition, data, parsed))
        except (AuditError, package.PackageFormatError, OSError, IndexError, KeyError, ValueError) as exc:
            classes.append({"identity": identity, "package_path": relative, "package_sha256": definition.get("package_sha256"),
                            "tags": [], "errors": [{"error": str(exc)}]})
    counts = collections.Counter()
    for cls in classes:
        counts["classes"] += 1
        counts["classes_with_errors"] += bool(cls["errors"])
        counts["errors"] += len(cls["errors"])
        for entry in cls["tags"]:
            counts["tagged_properties"] += 1
            counts["struct_tags"] += entry["wire_type"] == 10
            counts["struct_tags_matched"] += entry["wire_type"] == 10 and entry.get("snapshot_match") is True
            counts["tag_errors"] += "error" in entry
            counts["tag_mismatches"] += entry.get("snapshot_match") is False
    return {"schema_version": 1, "data_root": str(root), "counts": dict(counts), "classes": classes,
            "byte_decoding_complete": all(cls.get("byte_decoding_complete", False) for cls in classes),
            "complete": all(not cls["errors"] for cls in classes), "semantic_review_accepted": False}
