"""Render audited original property tags as offline UnrealScript source.

This consumes the conversion ledger and one class from defaults.json; it never
uses effective default snapshots. Unsupported or ambiguous literals fail closed.
"""
from __future__ import annotations

from decimal import Decimal
import math
import re
import struct


class DefaultSourceError(ValueError):
    """The original audited value cannot be represented safely as source."""


_IDENTIFIER = re.compile(r"[A-Za-z_][A-Za-z_0-9]*\Z")
_WIRE = {"Core.ByteProperty": 1, "Core.IntProperty": 2, "Core.BoolProperty": 3,
         "Core.FloatProperty": 4, "Core.ObjectProperty": 5, "Core.ClassProperty": 5,
         "Core.NameProperty": 6, "Core.ArrayProperty": 9, "Core.StructProperty": 10,
         "Core.StrProperty": 13}


def _fail(where, message):
    raise DefaultSourceError(f"{where}: {message}")


def _key(value, where):
    if not isinstance(value, str) or not value:
        _fail(where, "missing identity")
    return value.upper()


def _identifier(value, where):
    if not isinstance(value, str) or not _IDENTIFIER.fullmatch(value):
        _fail(where, f"unspellable identifier {value!r}")
    return value


def _path(value, where):
    _key(value, where)
    parts = value.split(".")
    if len(parts) < 2:
        _fail(where, f"unqualified identity {value!r}")
    for part in parts:
        _identifier(part, where)
    return value


def _integer(value, lo, hi, where):
    if type(value) is not int or not lo <= value <= hi:
        _fail(where, f"invalid integer {value!r}")
    return value


def _quoted(text, where):
    if not isinstance(text, str):
        _fail(where, "expected text")
    # Property text ReadToken decodes backslash-backslash and two hex digits;
    # unlike script expression strings, backslash-quote is not a quote escape.
    if any(0xD800 <= ord(ch) <= 0xDFFF for ch in text):
        _fail(where, "string contains a surrogate")
    encoded = []
    for ch in text:
        code = ord(ch)
        if ch == '\\':
            encoded.append('\\\\')
        elif ch == '"' or code < 32 or code == 127:
            encoded.append(f'\\{code:02X}')
        else:
            encoded.append(ch)
    return '"' + ''.join(encoded) + '"'


def _float(value, where):
    if not isinstance(value, dict) or set(value) != {"bits"}:
        _fail(where, "missing exact f32 bits")
    bits = _integer(value["bits"], 0, 0xffffffff, where)
    number = struct.unpack('<f', struct.pack('<I', bits))[0]
    if not math.isfinite(number):
        _fail(where, f"nonfinite f32 bits 0x{bits:08x}")
    if number == 0:
        return '-0.0' if bits >> 31 else '0.0'
    # Nine significant decimal digits suffice to round-trip every finite f32.
    # Pick the first precision that round-trips, then expand its exponent.
    for precision in range(1, 10):
        candidate = format(number, f'.{precision}g')
        try:
            encoded = struct.unpack('<I', struct.pack('<f', float(candidate)))[0]
        except OverflowError:
            continue
        if encoded == bits:
            text = format(Decimal(candidate), 'f')
            if '.' not in text:
                text += '.0'
            return text
    _fail(where, f"unspellable f32 bits 0x{bits:08x}")


class _Renderer:
    def __init__(self, census, class_audit):
        self.identity = _path(class_audit.get('identity'), 'class audit')
        self.classes = self._table((x for x in census['definitions'] if x['kind'] == 'class'), 'class')
        self.types = self._table(census['types'], 'type')
        self.audit = class_audit
        definition = self.classes.get(_key(self.identity, self.identity))
        if definition is None:
            _fail(self.identity, 'class is absent from census')
        for name in ('package_path', 'package_sha256', 'export_index'):
            if name not in class_audit or class_audit[name] != definition.get(name):
                _fail(self.identity, f'audit {name} does not match census')
        if class_audit.get('byte_decoding_complete') is not True:
            _fail(self.identity, 'original byte decoding is incomplete')
        if not isinstance(class_audit.get('tags'), list):
            _fail(self.identity, 'missing original tags')

    @staticmethod
    def _table(records, kind):
        table = {}
        for record in records:
            identity = _path(record.get('identity'), kind)
            key = _key(identity, kind)
            if key in table:
                _fail(identity, f'duplicate {kind} identity')
            table[key] = record
        return table

    def _fields(self, identity, is_class):
        table = self.classes if is_class else self.types
        seen = set()
        while identity is not None:
            key = _key(identity, self.identity)
            if key in seen:
                _fail(identity, 'cyclic schema inheritance')
            seen.add(key)
            record = table.get(key)
            if record is None or (not is_class and record.get('kind') != 'struct'):
                _fail(identity, 'missing class or struct schema')
            layout = record['layout'] if is_class else record
            fields = layout.get('fields')
            if not isinstance(fields, list):
                _fail(identity, 'missing schema fields')
            for field in fields:
                field_id = _path(field.get('identity'), identity)
                if field_id.rsplit('.', 1)[0].upper() != key:
                    _fail(field_id, f'field is not confined to {identity}')
                yield field
            identity = layout.get('super')

    def _value(self, field, value, where, depth=0):
        if depth >= 64:
            _fail(where, 'property nesting exceeds 64')
        kind = field.get('kind')
        if kind == 'Core.ByteProperty':
            number = _integer(value, 0, 255, where)
            enum_id = field.get('type_identity')
            if enum_id is not None:
                enum = self.types.get(_key(_path(enum_id, where), where))
                if enum is None or enum.get('kind') != 'enum' or not isinstance(enum.get('names'), list):
                    _fail(where, f'missing enum schema {enum_id}')
                if number < len(enum['names']):
                    return _identifier(enum['names'][number], where)
            return str(number)
        if kind == 'Core.IntProperty':
            return str(_integer(value, -2147483648, 2147483647, where))
        if kind == 'Core.BoolProperty':
            if type(value) is not bool:
                _fail(where, 'invalid boolean')
            return 'True' if value else 'False'
        if kind == 'Core.FloatProperty':
            return _float(value, where)
        if kind == 'Core.NameProperty':
            return _quoted(value, where)
        if kind in ('Core.ObjectProperty', 'Core.ClassProperty'):
            if value is None:
                return 'None'
            _path(value, where)
            # The census contains script-declaring exports, not every native
            # class (for example Engine.Font). The audited resolver and field
            # schema, not membership in that subset, supply these identities.
            if kind == 'Core.ClassProperty':
                typename = 'Class'
            else:
                type_id = _path(field.get('type_identity'), where)
                typename = _identifier(type_id.rsplit('.', 1)[-1], where)
            return f"{typename}'{value}'"
        if kind == 'Core.StrProperty':
            if not isinstance(value, dict) or set(value) != {'units'} or not isinstance(value['units'], list):
                _fail(where, 'missing decoded FString units')
            units = value['units']
            for unit in units:
                _integer(unit, 0, 0x10ffff, where)
            if units and units[-1] != 0:
                _fail(where, 'nonempty FString is missing its terminal NUL')
            if units:
                units = units[:-1]
            if 0 in units:
                _fail(where, 'embedded FString NUL cannot be represented')
            return _quoted(''.join(chr(unit) for unit in units), where)
        if kind == 'Core.ArrayProperty':
            _fail(where, 'dynamic array default syntax is not established')
        if kind == 'Core.StructProperty':
            type_id = _path(field.get('type_identity'), where)
            members = [m for m in self._fields(type_id, False) if not m['property_flags'] & (0x1000 | 0x2000)]
            if not isinstance(value, list) or len(value) != len(members):
                _fail(where, f'incomplete decoded struct {type_id}')
            parts = []
            names = set()
            for member, item in zip(members, value):
                mid = member['identity']
                if not isinstance(item, dict) or _key(item.get('identity'), where) != _key(mid, where) or 'value' not in item:
                    _fail(where, f'missing or out-of-order struct member {mid}')
                name = _identifier(mid.rsplit('.', 1)[-1], mid)
                if name.upper() in names:
                    _fail(mid, 'ambiguous inherited struct member')
                names.add(name.upper())
                dim = _integer(member.get('array_dim'), 1, 0x7fffffff, mid)
                values = item['value']
                if dim == 1:
                    parts.append(name + '=' + self._value(member, values, mid, depth + 1))
                else:
                    if not isinstance(values, list) or len(values) != dim:
                        _fail(mid, 'incomplete nested static array')
                    for index, element in enumerate(values):
                        parts.append(f'{name}[{index}]=' + self._value(member, element, f'{mid}[{index}]', depth + 1))
            return '(' + ','.join(parts) + ')'
        _fail(where, f'unsupported property kind {kind!r}')

    def render(self):
        by_name = {}
        for field in self._fields(self.identity, True):
            name = _identifier(field['identity'].rsplit('.', 1)[-1], field['identity'])
            by_name.setdefault(name.upper(), field)
        lines = ['defaultproperties', '{']
        for tag in self.audit['tags']:
            where = f"{self.identity} tag {tag.get('tag_offset', '?')}"
            if 'error' in tag or 'decoded_value' not in tag:
                _fail(where, f"missing or erroneous decoded value: {tag.get('error')!r}")
            name_record = tag.get('name')
            if not isinstance(name_record, dict):
                _fail(where, 'missing tag name')
            name = _identifier(name_record.get('text'), where)
            field = by_name.get(name.upper())
            if field is None or _key(tag.get('field'), where) != _key(field['identity'], where):
                _fail(where, f'unconfined or shadowed field {tag.get("field")!r}')
            where = f"{where} {field['identity']}"
            if _WIRE.get(field.get('kind')) != tag.get('wire_type'):
                _fail(where, 'property wire type mismatch')
            dim = _integer(field.get('array_dim'), 1, 0x7fffffff, where)
            index = _integer(tag.get('array_index'), 0, dim - 1, where)
            if tag['wire_type'] == 10:
                struct_name = tag.get('struct_name')
                type_id = _path(field.get('type_identity'), where)
                if not isinstance(struct_name, dict) or _key(struct_name.get('text'), where) != _key(type_id.rsplit('.', 1)[-1], where):
                    _fail(where, 'struct tag type mismatch')
            if tag['wire_type'] == 3:
                info = _integer(tag.get('info'), 0, 255, where)
                if type(tag['decoded_value']) is not bool or tag['decoded_value'] != bool(info & 128):
                    _fail(where, 'boolean value disagrees with original tag bit')
            suffix = f'({index})' if dim != 1 else ''
            lines.append('    ' + name + suffix + '=' + self._value(field, tag['decoded_value'], where))
        lines.append('}')
        return '\n'.join(lines) + '\n'


def render_defaults(census, class_audit) -> str:
    """Return a block for one audited class, or raise DefaultSourceError."""
    try:
        return _Renderer(census, class_audit).render()
    except DefaultSourceError:
        raise
    except (KeyError, TypeError, AttributeError) as exc:
        identity = class_audit.get('identity', '<unknown>') if isinstance(class_audit, dict) else '<unknown>'
        raise DefaultSourceError(f'{identity}: malformed census or audit: {exc}') from exc
