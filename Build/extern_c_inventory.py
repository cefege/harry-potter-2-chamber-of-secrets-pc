#!/usr/bin/env python3
"""Inventory and ratchet for the C ABI between Rust modules (`extern "C" fn`).

Every `extern "C" fn` in a hand-written crate is either an *item* (a function
definition, `extern "C" fn name(...)`) or a *fn-pointer type* (`extern "C" fn(...)`
in a field, alias, parameter, cast or local). Each occurrence is put in one family:

  a  fn-pointer field of a service/ops table: a struct with fn-pointer fields that
     Rust constructs and Rust calls (also a type alias used by such a field)
  b  a function assigned to a field of such a table
  c  the UnrealScript VM native table (`GNatives`), dispatched by index
  d  callback handed to a C library or the OS (argument of a foreign function,
     field of a foreign struct, or a type in an `extern "C" { ... }` block)
  e  exported symbol (`#[no_mangle]`, `#[export_name]`)
  f  test-only (tests/, *_tests.rs, `#[cfg(test)]` and `#[test]` code)
  g  other: a Rust fn pointer that is not a table field (callback parameter,
     continuation, array entry, local) or a function only called directly

Families a, b and g are Rust calling Rust and the migration target of
Docs/RUST_STYLE.md ("Internal calls"); c, d and e keep the C ABI. The classifier is a
heuristic over source text (comments and literals removed): it resolves a function
by name, preferring references in the same file, then the same crate, then others.
Generated code (the `hp2-script-aot*` crates and files whose first line is
`// @generated`) and `ThirdParty/` are not scanned, but tables whose type name those
generated sources mention are reported as out of scope.

Usage:
  python3 Build/extern_c_inventory.py                 per-crate family table
  python3 Build/extern_c_inventory.py --tables        also the per-table inventory (a/b)
  python3 Build/extern_c_inventory.py --list          also every occurrence with its reason
  python3 Build/extern_c_inventory.py --json          machine-readable occurrences and tables
  python3 Build/extern_c_inventory.py --check [FILE]  enforce Build/extern_c_baseline.toml

`--check` fails when a crate's count of a+b+g occurrences differs from the recorded
one: a rise is a new Rust-to-Rust C ABI use, and a fall must lower the record in the
same change. Standard library only.
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import re
import sys
import tomllib
from collections import Counter, defaultdict
from dataclasses import asdict, dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_BASELINE = ROOT / "Build" / "extern_c_baseline.toml"
GENERATED_CRATE_PREFIX = "hp2-script-aot"
FAMILIES = "abcdefg"
RATCHETED = "abg"
FAMILY_NAMES = {
    "a": "table field",
    "b": "table function",
    "c": "VM native",
    "d": "C/OS callback",
    "e": "exported",
    "f": "test-only",
    "g": "other Rust fn ptr",
}

_SPEC = importlib.util.spec_from_file_location("_os_cfg_inventory", Path(__file__).with_name("os_cfg_inventory.py"))
assert _SPEC and _SPEC.loader
_os_cfg = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(_os_cfg)
noncode_ranges = _os_cfg.noncode_ranges
balanced = _os_cfg.balanced
is_test_predicate = _os_cfg.is_test_predicate
is_test_path = _os_cfg.is_test_path
module_dir = _os_cfg.module_dir
BLANK = _os_cfg.BLANK
CFG_ATTR_OPEN = _os_cfg.CFG_ATTR_OPEN

ABI_LITERAL = re.compile(r'"(?:C|C-unwind|system)"')
EXTERN_FN = re.compile(r'\bextern\s+"C(?:-unwind)?"\s+fn\b')
FOREIGN_BLOCK = re.compile(r'\bextern\s+"(?:C|C-unwind|system)"\s*\{')
STRUCT = re.compile(r"\bstruct\s+([A-Za-z_]\w*)")
ALIAS = re.compile(r"\btype\s+([A-Za-z_]\w*)\s*(?:<[^=;]*>)?\s*=")
IMPL = re.compile(r"\bimpl\b")
IDENT = re.compile(r"[A-Za-z_]\w*")
TEST_ATTR = re.compile(r"#\[\s*test\s*\]")
ITEM_BOUNDARY = re.compile(r"[;{}]")
# The VM native table: `GNatives` slots and the handler alias they hold.
NATIVE_ALIASES = frozenset({"Hp2VmNativeHandler"})
# Callee or struct paths that name a C library or OS binding rather than Rust code.
FOREIGN_PATH = re.compile(r"^(?:libc|objc2?|objc_sys|ffi|sys|ndk_sys|jni|core_foundation\w*|pa|pulse)::")
SCAN_BACK = 60_000


@dataclass
class Occurrence:
    crate: str
    path: str
    line: int
    kind: str  # "item" or "type"
    name: str  # the function name, or the field/alias/enclosing item for a type
    family: str
    reason: str
    table: str = ""


@dataclass
class Table:
    name: str
    crate: str
    path: str
    line: int
    repr_c: bool
    test_only: bool
    fields: int = 0
    fn_fields: list[str] = field(default_factory=list)
    constructions: list[str] = field(default_factory=list)
    test_constructions: int = 0
    calls: int = 0
    test_calls: int = 0
    functions: int = 0
    crates: list[str] = field(default_factory=list)
    in_static: bool = False
    via_void: bool = False
    generated_refs: list[str] = field(default_factory=list)


@dataclass
class Source:
    crate: str
    path: Path
    rel: str
    text: str
    code: str
    test_path: bool
    line_starts: list[int] = field(default_factory=list)
    test_ranges: list[tuple[int, int]] = field(default_factory=list)
    foreign_ranges: list[tuple[int, int]] = field(default_factory=list)
    impls: list[tuple[int, int, str]] = field(default_factory=list)

    def line_of(self, index: int) -> int:
        lo, hi = 0, len(self.line_starts)
        while lo + 1 < hi:
            mid = (lo + hi) // 2
            if self.line_starts[mid] <= index:
                lo = mid
            else:
                hi = mid
        return lo + 1

    def is_test(self, index: int) -> bool:
        return self.test_path or any(lo <= index < hi for lo, hi in self.test_ranges)

    def in_foreign(self, index: int) -> bool:
        return any(lo <= index < hi for lo, hi in self.foreign_ranges)

    def impl_type(self, index: int) -> str:
        best = ""
        best_start = -1
        for lo, hi, name in self.impls:
            if lo <= index < hi and lo > best_start:
                best, best_start = name, lo
        return best


def strip_noncode(text: str) -> str:
    """Comments and literals blanked, except ABI strings such as `"C"`."""
    out = []
    pos = 0
    for start, end in noncode_ranges(text):
        out.append(text[pos:start])
        segment = text[start:end]
        out.append(segment if ABI_LITERAL.fullmatch(segment) else BLANK.sub(" ", segment))
        pos = end
    out.append(text[pos:])
    return "".join(out)


def skip_angle(code: str, i: int) -> int:
    """Index just past a `<...>` group at `i` (arrows `->` are not closers)."""
    depth = 0
    n = len(code)
    while i < n:
        ch = code[i]
        if ch == "<":
            depth += 1
        elif ch == ">" and code[i - 1] != "-":
            depth -= 1
            if depth == 0:
                return i + 1
        elif ch in "{;":
            return i
        i += 1
    return n


def split_fields(body: str) -> list[tuple[int, str]]:
    """Top-level comma-separated parts of a struct body with their offsets."""
    parts: list[tuple[int, str]] = []
    depth = 0
    start = 0
    for i, ch in enumerate(body):
        if ch in "([{<":
            depth += 1
        elif ch in ")]}" or (ch == ">" and (i == 0 or body[i - 1] != "-")):
            depth -= 1
        elif ch == "," and depth == 0:
            parts.append((start, body[start:i]))
            start = i + 1
    if body[start:].strip():
        parts.append((start, body[start:]))
    return parts


def strip_attrs(part: str) -> tuple[int, str]:
    """`part` without leading attributes and visibility, and how much was removed."""
    i = 0
    n = len(part)
    while True:
        while i < n and part[i].isspace():
            i += 1
        if part.startswith("#", i):
            j = part.find("[", i)
            if j < 0:
                break
            i = balanced(part, j)
            continue
        m = re.match(r"pub(?:\s*\([^)]*\))?\s+", part[i:])
        if m:
            i += m.end()
            continue
        break
    return i, part[i:]


def item_prefix(code: str, index: int) -> str:
    """The attributes and qualifiers written before the item at `index`."""
    j = index
    while j > 0:
        j -= 1
        ch = code[j]
        if ch in ";{}":
            break
        if ch == "]":
            # Skip a whole attribute group (attributes may contain `{` in cfg strings).
            depth = 0
            while j > 0:
                if code[j] == "]":
                    depth += 1
                elif code[j] == "[":
                    depth -= 1
                    if depth == 0:
                        break
                j -= 1
    return code[j + 1 : index]


def hand_written_sources(root: Path) -> list[Source]:
    sources: list[Source] = []
    for crate_dir in sorted((root / "crates").iterdir()):
        if not (crate_dir / "Cargo.toml").is_file() or crate_dir.name.startswith(GENERATED_CRATE_PREFIX):
            continue
        for path in sorted(crate_dir.rglob("*.rs")):
            rel = path.relative_to(crate_dir)
            if rel.parts[0] == "target":
                continue
            text = path.read_text(encoding="utf-8", errors="replace")
            if text.startswith("// @generated"):
                continue
            sources.append(
                Source(
                    crate=crate_dir.name,
                    path=path,
                    rel=path.relative_to(root).as_posix(),
                    text=text,
                    code="",
                    test_path=is_test_path(path.relative_to(root)),
                )
            )
    # Files that are test-only because a `#[cfg(test)]` module declaration names them.
    test_files: set[Path] = set()
    test_dirs: list[str] = []
    mod_after = re.compile(r"\s*\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;")
    for source in sources:
        for m in CFG_ATTR_OPEN.finditer(source.text):
            close = balanced(source.text, m.end() - 1)
            item = mod_after.match(source.text, close)
            if item and is_test_predicate(source.text[m.end() : close - 1]):
                base = module_dir(source.path) / item.group(1)
                test_files.update({base.with_suffix(".rs"), base / "mod.rs"})
                test_dirs.append(base.as_posix() + "/")
    for source in sources:
        posix = source.path.as_posix()
        if source.path in test_files or any(posix.startswith(d) for d in test_dirs):
            source.test_path = True
        prepare(source)
    return sources


def prepare(source: Source) -> None:
    code = strip_noncode(source.text)
    source.code = code
    source.line_starts = [0] + [i + 1 for i, ch in enumerate(code) if ch == "\n"]
    for m in CFG_ATTR_OPEN.finditer(code):
        open_at = m.end() - 1
        close = balanced(code, open_at)
        if not is_test_predicate(code[open_at + 1 : close - 1]):
            continue
        item = ITEM_BOUNDARY.search(code, close)
        if item and code[item.start()] == "{":
            source.test_ranges.append((m.start(), balanced(code, item.start())))
    for m in TEST_ATTR.finditer(code):
        item = ITEM_BOUNDARY.search(code, m.end())
        if item and code[item.start()] == "{":
            source.test_ranges.append((m.start(), balanced(code, item.start())))
    for m in FOREIGN_BLOCK.finditer(code):
        source.foreign_ranges.append((m.start(), balanced(code, m.end() - 1)))
    for m in IMPL.finditer(code):
        brace = code.find("{", m.end())
        semi = code.find(";", m.end())
        if brace < 0 or (0 <= semi < brace):
            continue
        header = code[m.end() : brace]
        header = re.split(r"\bwhere\b", header)[0]
        if re.search(r"\bfor\b", header):
            header = re.split(r"\bfor\b", header)[-1]
        header = re.sub(r"<[^<>]*(?:<[^<>]*>[^<>]*)*>", "", header)
        names = IDENT.findall(header)
        if names:
            source.impls.append((m.start(), balanced(code, brace), names[-1]))


@dataclass
class Scan:
    sources: list[Source]
    occurrences: list[Occurrence]
    tables: dict[str, Table]


def scan(root: Path = ROOT, with_tables: bool = True) -> Scan:
    sources = hand_written_sources(root)
    _CODE_BY_PATH.clear()
    _ALIAS_USERS.clear()
    _alias_cache.clear()
    for source in sources:
        _CODE_BY_PATH[source.path] = source.code

    # Pass 1: aliases of extern "C" fn types, foreign functions, structs with fn fields.
    aliases: dict[str, tuple[Source, int]] = {}
    foreign_fns: set[str] = set()
    for source in sources:
        code = source.code
        for m in ALIAS.finditer(code):
            end = code.find(";", m.end())
            if end > 0 and EXTERN_FN.search(code, m.end(), end):
                aliases.setdefault(m.group(1), (source, m.start()))
        for lo, hi in source.foreign_ranges:
            foreign_fns.update(re.findall(r"\bfn\s+(\w+)", code[lo:hi]))

    _FOREIGN_FNS.clear()
    _FOREIGN_FNS.update(foreign_fns)
    fn_alias = re.compile(r"\b(?:" + "|".join(map(re.escape, sorted(aliases))) + r")\b") if aliases else None
    tables: dict[str, Table] = {}
    # (source path, start, end) of each fn-pointer field type -> (table, field)
    field_spans: dict[Path, list[tuple[int, int, str, str]]] = defaultdict(list)
    table_fields: dict[str, set[str]] = defaultdict(set)
    for source in sources:
        code = source.code
        for m in STRUCT.finditer(code):
            i = m.end()
            while i < len(code) and code[i].isspace():
                i += 1
            if i < len(code) and code[i] == "<":
                i = skip_angle(code, i)
            brace = code.find("{", i)
            stop = min((p for p in (code.find(";", i), code.find("(", i)) if p >= 0), default=-1)
            if brace < 0 or (0 <= stop < brace):
                continue
            body_end = balanced(code, brace) - 1
            body = code[brace + 1 : body_end]
            fn_fields = []
            total = 0
            for offset, part in split_fields(body):
                cut, stripped = strip_attrs(part)
                fm = re.match(r"([A-Za-z_]\w*)\s*:", stripped)
                if not fm:
                    continue
                total += 1
                ftype = stripped[fm.end() :]
                if EXTERN_FN.search(ftype) or (fn_alias and fn_alias.search(ftype)):
                    fn_fields.append(fm.group(1))
                    start = brace + 1 + offset + cut + fm.end()
                    field_spans[source.path].append((start, start + len(ftype), m.group(1), fm.group(1)))
            if not fn_fields:
                continue
            name = m.group(1)
            prefix = item_prefix(code, m.start())
            table = Table(
                name=name,
                crate=source.crate,
                path=source.rel,
                line=source.line_of(m.start()),
                repr_c=bool(re.search(r"#\[\s*repr\s*\(\s*(?:C|transparent)\b", prefix)),
                test_only=source.is_test(m.start()),
                fields=total,
                fn_fields=fn_fields,
            )
            if name in tables and not tables[name].test_only:
                # Keep the production definition; a same-named fixture is listed under f.
                if table.test_only:
                    continue
                table.name = name
            tables[name] = table
            table_fields[name].update(fn_fields)
    field_owner: dict[str, set[str]] = defaultdict(set)
    for name, fields in table_fields.items():
        for f in fields:
            field_owner[f].add(name)

    # Pass 2: every `extern "C" fn` occurrence.
    items: list[tuple[Source, int, str]] = []
    occurrences: list[Occurrence] = []
    for source in sources:
        code = source.code
        for m in EXTERN_FN.finditer(code):
            tail = re.match(r"\s*([A-Za-z_]\w*)", code[m.end() : m.end() + 200])
            if tail:
                items.append((source, m.start(), tail.group(1)))
                continue
            occurrences.append(classify_type(source, m.start(), field_spans, aliases))

    # Pass 3: resolve items through an identifier index.
    wanted = {name for _, _, name in items}
    refs: dict[str, list[tuple[Source, int]]] = defaultdict(list)
    for source in sources:
        for m in IDENT.finditer(source.code):
            if m.group(0) in wanted:
                refs[m.group(0)].append((source, m.start()))
    for source, start, name in items:
        occurrences.append(classify_item(source, start, name, refs, tables, field_owner, foreign_fns))

    if with_tables:
        table_report(sources, occurrences, tables, root)
    return Scan(sources, occurrences, tables)


def occurrence(source: Source, index: int, kind: str, name: str, family: str, reason: str, table: str = ""):
    return Occurrence(source.crate, source.rel, source.line_of(index), kind, name, family, reason, table)


def classify_type(source, index, field_spans, aliases) -> Occurrence:
    code = source.code
    for lo, hi, table, fname in field_spans.get(source.path, ()):
        if lo <= index < hi:
            if source.is_test(index):
                return occurrence(source, index, "type", fname, "f", f"field of test table {table}", table)
            return occurrence(source, index, "type", fname, "a", f"field of table {table}", table)
    if source.in_foreign(index):
        return occurrence(source, index, "type", "", "d", "type in an extern \"C\" block")
    alias = None
    for name, (asource, at) in aliases.items():
        if asource is source and at <= index <= code.find(";", at):
            alias = name
            break
    if source.is_test(index):
        return occurrence(source, index, "type", alias or "", "f", "test-only code")
    if alias:
        if alias in NATIVE_ALIASES:
            return occurrence(source, index, "type", alias, "c", "GNatives handler type")
        if alias_in_foreign(alias, aliases):
            return occurrence(source, index, "type", alias, "d", "alias used by an extern \"C\" block")
        users = alias_tables(alias, field_spans, aliases)
        if users:
            return occurrence(
                source, index, "type", alias, "a", f"alias used by table field(s) {', '.join(users)}", users[0]
            )
        return occurrence(source, index, "type", alias, "g", "fn-pointer alias (parameter/continuation)")
    if native_context(code, index):
        return occurrence(source, index, "type", "", "c", "GNatives handler type")
    if foreign_statement(code, index, _FOREIGN_FNS):
        return occurrence(source, index, "type", "", "d", "fn-pointer type handed to a C/OS API")
    return occurrence(source, index, "type", "", "g", "fn-pointer type in a signature, cast or local")


_alias_cache: dict[str, object] = {}
_FOREIGN_FNS: set[str] = set()


def alias_in_foreign(alias: str, aliases) -> bool:
    key = "foreign:" + alias
    if key not in _alias_cache:
        pattern = re.compile(r"\b" + re.escape(alias) + r"\b")
        hit = False
        for asource, _ in {id(s): (s, 0) for s, _ in aliases.values()}.values():
            for lo, hi in asource.foreign_ranges:
                if pattern.search(asource.code, lo, hi):
                    hit = True
        _alias_cache[key] = hit
    return bool(_alias_cache[key])


_ALIAS_USERS: dict[str, list[str]] = {}


def alias_tables(alias, field_spans, aliases) -> list[str]:
    if alias not in _ALIAS_USERS:
        pattern = re.compile(r"\b" + re.escape(alias) + r"\b")
        users: list[str] = []
        for path, spans in field_spans.items():
            code = _CODE_BY_PATH.get(path, "")
            for lo, hi, table, _ in spans:
                if pattern.search(code, lo, hi) and table not in users:
                    users.append(table)
        _ALIAS_USERS[alias] = users
    return _ALIAS_USERS[alias]


_CODE_BY_PATH: dict[Path, str] = {}


def native_context(code: str, index: int) -> bool:
    window = code[max(0, index - 200) : index + 300]
    return "NATIVE_COUNT" in window or "GNatives" in window


def enclosing_opener(code: str, index: int, limit: int = SCAN_BACK) -> tuple[str, int] | None:
    depth = 0
    stop = max(0, index - limit)
    i = index - 1
    while i >= stop:
        ch = code[i]
        if ch in ")]}":
            depth += 1
        elif ch in "([{":
            if depth == 0:
                return ch, i
            depth -= 1
        i -= 1
    return None


PATH_BEFORE = re.compile(r"((?:[A-Za-z_]\w*\s*::\s*)*[A-Za-z_]\w*)\s*(?:::\s*<[^<>]*>)?\s*(?:<[^<>{}()]*>)?\s*$")


def path_before(code: str, index: int) -> str:
    m = PATH_BEFORE.search(code[max(0, index - 300) : index])
    return re.sub(r"\s+", "", m.group(1)) if m else ""


def classify_item(source, start, name, refs, tables, field_owner, foreign_fns) -> Occurrence:
    code = source.code
    prefix = item_prefix(code, start)
    if re.search(r"\b(?:no_mangle|export_name)\b", prefix):
        return occurrence(source, start, "item", name, "e", "exported symbol")
    if source.is_test(start):
        return occurrence(source, start, "item", name, "f", "test-only code")
    name_end = code.find(name, start) + len(name)
    candidates = [(s, p) for s, p in refs.get(name, ()) if not (s is source and p == name_end - len(name))]
    same_file = [(s, p) for s, p in candidates if s is source]
    same_crate = [(s, p) for s, p in candidates if s.crate == source.crate and s is not source]
    others = [(s, p) for s, p in candidates if s.crate != source.crate]
    best: tuple[int, Occurrence] | None = None
    direct = False
    for group in (same_file, same_crate, others):
        for s, p in group:
            verdict = classify_reference(s, p, name, tables, field_owner, foreign_fns)
            if verdict is None:
                continue
            if verdict == "call":
                direct = True
                continue
            family, reason, table = verdict
            rank = "dcbg".index(family)
            if best is None or rank < best[0]:
                best = (rank, occurrence(source, start, "item", name, family, f"{reason} ({s.rel}:{s.line_of(p)})", table))
        if best is not None:
            break
    if best is not None:
        return best[1]
    if direct:
        return occurrence(source, start, "item", name, "g", "only called directly")
    return occurrence(source, start, "item", name, "g", "no resolved reference")


def classify_reference(s: Source, p: int, name: str, tables, field_owner, foreign_fns):
    code = s.code
    before = code[max(0, p - 8) : p]
    after = code[p + len(name) : p + len(name) + 40]
    if re.search(r"\bfn\s+$", before) or re.search(r"\.\s*$", before):
        return None
    if re.match(r"\s*(?:!|::)", after) or re.match(r"\s*:(?!:)", after):
        return None
    if s.in_foreign(p):
        return None
    if re.match(r"\s*\(", after):
        return "call"
    if re.match(r"\s*as\s+(?:" + "|".join(NATIVE_ALIASES) + r")\b", after) or native_context(code, p):
        return ("c", "stored in the GNatives table", "")
    opener = enclosing_opener(code, p)
    while opener and opener[0] == "(":
        callee = path_before(code, opener[1])
        last = callee.rsplit("::", 1)[-1]
        if last in foreign_fns or FOREIGN_PATH.match(callee):
            return ("d", f"argument of foreign {callee}", "")
        if callee and last not in ("Some", "Ok", "transmute"):
            return ("g", f"fn-pointer argument of {callee}", "")
        opener = enclosing_opener(code, opener[1])
    if opener and opener[0] == "[":
        return ("g", "fn-pointer array entry", "")
    if opener and opener[0] == "{":
        type_path = path_before(code, opener[1])
        last = type_path.rsplit("::", 1)[-1]
        if last == "Self":
            last = s.impl_type(opener[1])
        if FOREIGN_PATH.match(type_path):
            return ("d", f"field of foreign struct {type_path}", "")
        if last in tables:
            return ("b", f"assigned in a {last} literal", last)
    if foreign_statement(code, p, foreign_fns):
        return ("d", "handed to a C/OS API in the same statement", "")
    statement = code[max(0, p - 200) : p]
    statement = re.split(r"[;{}]", statement)[-1]
    fm = re.search(r"\.\s*([A-Za-z_]\w*)\s*=\s*(?:Some\s*\(\s*)?(?:[\w:]*::)?$", statement)
    if fm and fm.group(1) in field_owner:
        owners = sorted(field_owner[fm.group(1)])
        return ("b", f"assigned to field {fm.group(1)} of {'/'.join(owners)}", owners[0])
    return ("g", "fn-pointer value (local, return or continuation)", "")


FOREIGN_WORDS = re.compile(r"\b(?:libc::|objc_msgSend\b|msg_send_fn\b|sa_sigaction\b|sighandler_t\b|dlsym\b)")


# A `{` that opens an item or control block, not an `unsafe { ... }` expression.
BLOCK_OPEN = re.compile(r"(?<!unsafe)(?<!unsafe )\{")


def foreign_statement(code: str, index: int, foreign_fns: set[str]) -> bool:
    """Whether the statement around `index` passes something to a C library or the OS."""
    start = max(code.rfind(";", 0, index), code.rfind("{", 0, index), code.rfind("}", 0, index)) + 1
    block = BLOCK_OPEN.search(code, index)
    ends = [p for p in (code.find(";", index), block.start() if block else -1, code.find("}", index)) if p >= 0]
    statement = code[start : min(ends, default=len(code))]
    if FOREIGN_WORDS.search(statement):
        return True
    return any(name in foreign_fns for name in IDENT.findall(statement))


def generated_identifiers(root: Path) -> dict[str, set[str]]:
    """Identifier sets of the generated sources and the compiled-script generator."""
    found: dict[str, set[str]] = {}
    paths: list[Path] = []
    crates = root / "crates"
    for crate_dir in sorted(crates.iterdir()) if crates.is_dir() else ():
        if crate_dir.name.startswith(GENERATED_CRATE_PREFIX):
            paths.extend(p for p in crate_dir.rglob("*.rs") if "target" not in p.relative_to(crate_dir).parts[:1])
        elif crate_dir.name == "hp2-abi":
            paths.extend(crate_dir.rglob("*.rs"))
        else:
            for path in crate_dir.rglob("*.rs"):
                with path.open(encoding="utf-8", errors="replace") as handle:
                    if handle.readline().startswith("// @generated"):
                        paths.append(path)
    generator = root / "Build" / "script_aot.py"
    if generator.is_file():
        paths.append(generator)
    for path in paths:
        key = path.relative_to(root).parts
        label = "/".join(key[:2]) if key[0] == "crates" and key[1] != "hp2-abi" and key[1].startswith(GENERATED_CRATE_PREFIX) else "/".join(key)
        text = path.read_text(encoding="utf-8", errors="replace")
        # Comments name things in prose ("Native linker policy ..."), not in code.
        if path.suffix == ".rs":
            text = strip_noncode(text)
        else:
            text = re.sub(r"(?m)^\s*#.*$", "", text)
        found.setdefault(label, set()).update(IDENT.findall(text))
    return found


def table_report(sources: list[Source], occurrences: list[Occurrence], tables: dict[str, Table], root: Path):
    idents = [set(IDENT.findall(source.code)) for source in sources]
    functions = Counter(o.table for o in occurrences if o.family == "b")
    for name, table in tables.items():
        table.functions = functions[name]
        literal = re.compile(r"\b" + re.escape(name) + r"\s*(?:::\s*)?(?:<[^<>{};]*>)?\s*\{")
        calls = re.compile(r"\.\s*(" + "|".join(map(re.escape, table.fn_fields)) + r")\s*\)\s*\(")
        self_literal = re.compile(r"\bSelf\s*\{")
        crates: set[str] = set()
        for source, names in zip(sources, idents):
            if name not in names:
                continue
            code = source.code
            crates.add(source.crate)
            for m in literal.finditer(code):
                head = code[max(0, m.start() - 40) : m.start()]
                if re.search(r"(?:\bstruct|\bimpl|\bfor|->|\benum|\bunion|\bdyn|\bmut|&)\s*$", head):
                    continue
                add_construction(table, source, m.start())
            for m in self_literal.finditer(code):
                if source.impl_type(m.start()) == name:
                    head = code[max(0, m.start() - 40) : m.start()]
                    if not re.search(r"->\s*$", head):
                        add_construction(table, source, m.start())
            for m in calls.finditer(code):
                if source.is_test(m.start()):
                    table.test_calls += 1
                else:
                    table.calls += 1
            if re.search(r"\bstatic\s+(?:mut\s+)?\w+\s*:[^=;]*\b" + re.escape(name) + r"\b", code):
                table.in_static = True
            if re.search(r"(?:cast(?:_mut|_const)?\s*::\s*<\s*" + re.escape(name) + r"\s*>|as\s+\*(?:const|mut)\s+" + re.escape(name) + r"\b)", code):
                table.via_void = True
        table.crates = sorted(crates - {table.crate})
    generated = generated_identifiers(root)
    for name, table in tables.items():
        table.generated_refs = sorted(label for label, names in generated.items() if name in names)


def add_construction(table: Table, source: Source, index: int) -> None:
    if source.is_test(index):
        table.test_constructions += 1
    else:
        table.constructions.append(f"{source.rel}:{source.line_of(index)}")


def crate_counts(occurrences: list[Occurrence]) -> dict[str, Counter]:
    counts: dict[str, Counter] = defaultdict(Counter)
    for o in occurrences:
        counts[o.crate][o.family] += 1
    return counts


def print_table(result: Scan, tables: bool, listing: bool) -> None:
    counts = crate_counts(result.occurrences)
    header = f"{'crate':<22}{'total':>7}" + "".join(f"{f:>7}" for f in FAMILIES) + f"{'a+b+g':>8}"
    print('extern "C" fn occurrences per crate and family')
    print(header)
    print("-" * len(header))
    total: Counter = Counter()
    for crate in sorted(counts):
        c = counts[crate]
        total.update(c)
        row = f"{crate:<22}{sum(c.values()):>7}" + "".join(f"{c[f] or '.':>7}" for f in FAMILIES)
        print(row + f"{sum(c[f] for f in RATCHETED):>8}")
    print("-" * len(header))
    print(
        f"{'total':<22}{sum(total.values()):>7}"
        + "".join(f"{total[f] or '.':>7}" for f in FAMILIES)
        + f"{sum(total[f] for f in RATCHETED):>8}"
    )
    print("families: " + ", ".join(f"{f}={FAMILY_NAMES[f]}" for f in FAMILIES))
    print("table columns: fnf/fld = fn-pointer/all fields; ctor/t.ctor = production/test literal sites;")
    print("  calls/t.call = `(x.field)(` calls in production/test code; fns = functions assigned (b);")
    print("  xcrate = other crates naming the type; void = cast from a raw pointer; gen = named by generated code")
    if tables:
        print_tables(result)
    if listing:
        print("\noccurrences")
        for o in sorted(result.occurrences, key=lambda o: (o.path, o.line)):
            label = f" {o.name}" if o.name else ""
            print(f"  {o.path}:{o.line}: {o.kind}{label} -> {o.family}: {o.reason}")


def print_tables(result: Scan) -> None:
    prod = [t for t in result.tables.values() if not t.test_only]
    print(f"\nservice/ops tables (production: {len(prod)}; test fixtures: {len(result.tables) - len(prod)})")
    print(
        f"{'table':<40}{'crate':<14}{'repr':>5}{'fnf':>5}{'fld':>5}{'ctor':>5}{'t.ctor':>7}{'calls':>6}{'t.call':>7}{'fns':>5}"
        f"  {'xcrate':<8}{'static':<7}{'void':<5}{'gen':<4} definition"
    )
    for t in sorted(prod, key=lambda t: (t.crate, len(t.fn_fields), t.name)):
        print(
            f"{t.name:<40}{t.crate.removeprefix('hp2-'):<14}{'C' if t.repr_c else '-':>5}{len(t.fn_fields):>5}"
            f"{t.fields:>5}{len(t.constructions):>5}{t.test_constructions:>7}{t.calls:>6}{t.test_calls:>7}{t.functions:>5}  "
            f"{','.join(c.removeprefix('hp2-') for c in t.crates) or '-':<8}{'yes' if t.in_static else '-':<7}"
            f"{'yes' if t.via_void else '-':<5}{'yes' if t.generated_refs else '-':<4} {t.path}:{t.line}"
        )
    out = [t for t in prod if t.generated_refs]
    print("\nout of scope (named by generated sources):" + ("" if out else " none"))
    for t in out:
        print(f"  {t.name}: {', '.join(t.generated_refs)}")
    print("\nproduction construction sites")
    for t in sorted(prod, key=lambda t: (t.crate, t.name)):
        print(f"  {t.name}: {', '.join(t.constructions) or 'none (only test fixtures or zeroed storage)'}")


def load_baseline(path: Path) -> dict[str, int]:
    with path.open("rb") as handle:
        return dict(tomllib.load(handle).get("crates", {}))


def check(occurrences: list[Occurrence], baseline_path: Path) -> list[str]:
    recorded = load_baseline(baseline_path)
    counts = crate_counts(occurrences)
    found = {crate: sum(c[f] for f in RATCHETED) for crate, c in counts.items()}
    problems = []
    for crate in sorted(set(found) | set(recorded)):
        now, was = found.get(crate, 0), recorded.get(crate, 0)
        if now > was:
            problems.append(
                f"{crate}: {now} Rust-to-Rust extern \"C\" fn occurrences (families a, b, g), more than the "
                f"recorded {was}; use a trait, a direct call or a Rust-ABI fn pointer instead "
                f"(Docs/RUST_STYLE.md, \"Internal calls\"), or run with --list to see the new ones"
            )
        elif now < was:
            problems.append(
                f"{crate}: {now} Rust-to-Rust extern \"C\" fn occurrences, fewer than the recorded {was}: "
                f"lower it in {baseline_path.name}" + (" (remove the entry)" if now == 0 else "")
            )
    return problems


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--tables", action="store_true", help="print the per-table inventory")
    parser.add_argument("--list", action="store_true", help="list every occurrence")
    parser.add_argument("--json", action="store_true", help="print occurrences and tables as JSON")
    parser.add_argument("--root", type=Path, default=ROOT, help="repository root to scan (default: this one)")
    parser.add_argument(
        "--check",
        nargs="?",
        const=str(DEFAULT_BASELINE),
        metavar="BASELINE",
        help="fail unless each crate's a+b+g count equals the recorded baseline",
    )
    args = parser.parse_args(argv)
    result = scan(args.root.resolve(), with_tables=not args.check)
    if args.json:
        print(
            json.dumps(
                {
                    "occurrences": [asdict(o) for o in result.occurrences],
                    "tables": [asdict(t) for t in result.tables.values()],
                },
                indent=1,
            )
        )
        return 0
    if args.check:
        problems = check(result.occurrences, Path(args.check).resolve())
        if problems:
            print("extern-c: Rust-to-Rust C ABI counts changed (Docs/RUST_STYLE.md, \"Internal calls\"):")
            for problem in problems:
                print(f"  {problem}")
            return 1
        total = sum(1 for o in result.occurrences if o.family in RATCHETED)
        print(f"extern-c: ok ({total} Rust-to-Rust extern \"C\" fn occurrences, matching the baseline)")
        return 0
    print_table(result, args.tables, args.list)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
