#!/usr/bin/env python3
"""Inventory and ratchet for operating-system conditionals in the Rust crates.

An *OS conditional* is a `cfg(...)` / `cfg!(...)` / `cfg_attr(...)` predicate that
tests `target_os`, `target_family`, `target_vendor`, `target_env` or the bare
`windows` / `unix` names, or a build script reading `CARGO_CFG_TARGET_{OS,FAMILY,
VENDOR,ENV}`. Each attribute or macro counts once. Comments and string literals are
ignored. Generated code (the `hp2-script-aot*` crates and files whose first line is
`// @generated`) and `ThirdParty/` are not scanned.

Test-only occurrences (files under `tests/`, `benches/` or `examples/`, files or
directories named `tests` / `*_tests`, modules declared behind `#[cfg(test)]`, items
inside a `#[cfg(test)]` block, and predicates of the form `all(test, ...)`) are
reported separately and are not subject to `--check`.

Usage:
  python3 Build/os_cfg_inventory.py                 per-crate table (production and tests)
  python3 Build/os_cfg_inventory.py --files         also list every file and count
  python3 Build/os_cfg_inventory.py --list          also list every occurrence
  python3 Build/os_cfg_inventory.py --json          machine-readable occurrences
  python3 Build/os_cfg_inventory.py --check [FILE]  enforce Build/os_cfg_allowlist.toml

The categories are a keyword heuristic over the predicate, the next lines of code and
the file path; they guide seam design and are not part of the `--check` contract.
Standard library only.
"""

from __future__ import annotations

import argparse
import fnmatch
import json
import re
import sys
import tomllib
from collections import Counter, defaultdict
from dataclasses import asdict, dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_ALLOWLIST = ROOT / "Build" / "os_cfg_allowlist.toml"
GENERATED_CRATE_PREFIX = "hp2-script-aot"

OS_PREDICATE = re.compile(r"\btarget_(?:os|family|vendor|env)\b|\b(?:windows|unix)\b")
BUILD_ENV = re.compile(r"CARGO_CFG_TARGET_(?:OS|FAMILY|VENDOR|ENV)\b")
CHAR_LITERAL = re.compile(r"'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F]+\}|.)|[^\\'\n])'")
CFG_ATTR_OPEN = re.compile(r"#\[\s*cfg\s*\(")
OS_TEST = re.compile(r'\btarget_(?:os|family|vendor|env)\s*=\s*"[^"]*"|\b(?:windows|unix)\b')
OS_WORD = re.compile(r"(?i)windows|unix")
BLANK = re.compile(r"[^\n]")
CFG_START = re.compile(r"#!?\[\s*(cfg_attr|cfg)\s*\(|\b(cfg)\s*!\s*\(")

CATEGORIES = [
    "C type width",
    "file system/paths",
    "process/fork/signals",
    "clock/time",
    "dynamic loading",
    "windowing/input",
    "audio device",
    "GPU backend",
    "text/fonts",
    "save strategy",
    "crash reporting",
    "other",
]
SHORT = {
    "C type width": "ctype",
    "file system/paths": "fs",
    "process/fork/signals": "proc",
    "clock/time": "clock",
    "dynamic loading": "dl",
    "windowing/input": "win",
    "audio device": "audio",
    "GPU backend": "gpu",
    "text/fonts": "text",
    "save strategy": "save",
    "crash reporting": "crash",
    "other": "other",
}

# (category, path regex or None, context regex or None); first match wins.
RULES: list[tuple[str, str | None, str | None]] = [
    ("crash reporting", r"crash", None),
    ("save strategy", r"game_save", None),
    ("text/fonts", r"coretext|freetype|native_text", None),
    ("text/fonts", None, r"coretext|CoreText|freetype|FreeType|\bfont|Font|native_text|text-|TextResources"),
    ("GPU backend", r"hp2-wgpu/", None),
    ("GPU backend", None, r"wgpu|metal|Metal|vulkan|Vulkan|[dD]x12|[sS]urface|backend"),
    ("audio device", r"hp2-audio/", None),
    ("audio device", None, r"cpal|[aA]udio|pulse|Pulse"),
    (
        "C type width",
        None,
        r"\bT[cC]har\b|wchar|c_char\b|c_long|c_ulong|swprintf|\bwcs|APP_SPRINTF|type\s+\w+\s*=\s*[iu](?:16|32|64)",
    ),
    ("dynamic loading", None, r"dylib|\.so\b|dlopen|dlsym|LoadLibrary|GetProcAddress|\bdll|DLL|Dll"),
    ("clock/time", None, r"clock|timeval|timespec|gettimeofday|Instant|SystemTime|QueryPerformance|mach_|_time\b"),
    (
        "process/fork/signals",
        None,
        r"fork|[sS]ignal|sigaction|waitpid|getpid|\bpid|[pP]rocess|exec|rusage|set_var|putenv|environ|[tT]hread",
    ),
    (
        "windowing/input",
        None,
        r"[wW]indow|winit|[iI]nput|[mM]ouse|[kK]eyboard|[cC]ursor|[dD]isplay|gamepad|[cC]ontroller|"
        r"clipboard|message_box|[dD]ialog|[vV]iewport|browser|Browser|speech",
    ),
    (
        "file system/paths",
        None,
        r"[pP]ath|\bfile|File|fs::|\bdir|Dir|fopen|fdopen|\bfd\b|Fd|symlink|OsStr|urandom|\bmode\(|"
        r"Permissions|Handle|stat|errno|stdio|fnmatch|MEMFS|case",
    ),
]


@dataclass
class Occurrence:
    crate: str
    path: str
    line: int
    kind: str
    predicate: str
    test_only: bool
    category: str


TOKEN_START = re.compile(r"//|/\*|\"|'|(?<![A-Za-z0-9_])b?r(#*)\"")


def noncode_ranges(text: str) -> list[tuple[int, int]]:
    """Spans of comments and string/char literals (everything that is not Rust code)."""
    ranges = []
    n = len(text)
    i = 0
    while True:
        m = TOKEN_START.search(text, i)
        if not m:
            return ranges
        start = m.start()
        token = m.group(0)
        if token == "//":
            end = text.find("\n", start)
            end = n if end < 0 else end
        elif token == "/*":
            depth, j = 0, start
            while j < n:
                if text.startswith("/*", j):
                    depth += 1
                    j += 2
                elif text.startswith("*/", j):
                    depth -= 1
                    j += 2
                    if depth == 0:
                        break
                else:
                    j += 1
            end = min(j, n)
        elif token == '"':
            j = start + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            end = min(j + 1, n)
        elif token == "'":
            lit = CHAR_LITERAL.match(text, start)
            if not lit:
                i = start + 1  # a lifetime or label
                continue
            end = lit.end()
        else:  # raw string
            close = text.find('"' + m.group(1), m.end())
            end = n if close < 0 else close + 1 + len(m.group(1))
        ranges.append((start, end))
        i = end


def strip_noncode(text: str) -> str:
    """`text` with comments and literals blanked (newlines kept, so offsets and lines match)."""
    out = []
    pos = 0
    for start, end in noncode_ranges(text):
        out.append(text[pos:start])
        out.append(BLANK.sub(" ", text[start:end]))
        pos = end
    out.append(text[pos:])
    return "".join(out)


def balanced(code: str, start: int) -> int:
    """Index just past the parenthesis or brace group opening at `start`."""
    open_ch = code[start]
    close_ch = {"(": ")", "{": "}", "[": "]"}[open_ch]
    depth = 0
    for i in range(start, len(code)):
        if code[i] == open_ch:
            depth += 1
        elif code[i] == close_ch:
            depth -= 1
            if depth == 0:
                return i + 1
    return len(code)


def split_top(args: str) -> list[str]:
    parts, depth, cur = [], 0, []
    for ch in args:
        if ch in "([":
            depth += 1
        elif ch in ")]":
            depth -= 1
        if ch == "," and depth == 0:
            parts.append("".join(cur).strip())
            cur = []
        else:
            cur.append(ch)
    if "".join(cur).strip():
        parts.append("".join(cur).strip())
    return parts


def normalize(predicate: str) -> str:
    """One line, no padding inside parentheses, no trailing commas."""
    text = " ".join(predicate.split())
    text = re.sub(r"\(\s+", "(", text)
    text = re.sub(r",?\s*\)", ")", text)
    return text.rstrip(", ")


def top_level_comma(args: str) -> int:
    depth = 0
    for i, ch in enumerate(args):
        if ch in "([":
            depth += 1
        elif ch in ")]":
            depth -= 1
        elif ch == "," and depth == 0:
            return i
    return len(args)


def is_test_predicate(pred: str) -> bool:
    pred = pred.strip()
    if pred == "test":
        return True
    m = re.fullmatch(r"all\s*\((.*)\)", pred, re.S)
    return bool(m) and any(part == "test" for part in split_top(m.group(1)))


def module_dir(path: Path) -> Path:
    if path.name in ("lib.rs", "main.rs", "mod.rs"):
        return path.parent
    return path.parent / path.stem


def is_test_path(rel: Path) -> bool:
    parts = rel.parts
    if len(parts) > 2 and parts[2] in ("tests", "benches", "examples"):
        return True
    names = list(parts[3:-1]) + [rel.stem]
    return any(name == "tests" or name.endswith("_tests") for name in names)


def classify(path: str, context: str) -> str:
    # `windows`/`unix` name the OS (`os::windows`, `windows_files`), not a window.
    context = OS_WORD.sub("", context)
    for category, path_re, ctx_re in RULES:
        if path_re is not None and not re.search(path_re, path):
            continue
        if ctx_re is not None and not re.search(ctx_re, context):
            continue
        return category
    return "other"


def source_files(root: Path) -> list[tuple[str, Path]]:
    files = []
    for crate_dir in sorted((root / "crates").iterdir()):
        if not (crate_dir / "Cargo.toml").is_file() or crate_dir.name.startswith(GENERATED_CRATE_PREFIX):
            continue
        for path in sorted(crate_dir.rglob("*.rs")):
            rel = path.relative_to(crate_dir)
            if rel.parts[0] == "target":
                continue
            files.append((crate_dir.name, path))
    return files


def scan(root: Path = ROOT) -> list[Occurrence]:
    files = source_files(root)
    texts: dict[Path, str] = {}
    for _, path in files:
        texts[path] = path.read_text(encoding="utf-8", errors="replace")

    # Files that are test-only because a `#[cfg(test)]` module declaration names them.
    test_dirs: set[str] = set()
    test_files: set[Path] = set()
    mod_after = re.compile(r"\s*\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;")
    for _, path in files:
        text = texts[path]
        for m in CFG_ATTR_OPEN.finditer(text):
            close = balanced(text, m.end() - 1)
            item = mod_after.match(text, close)
            if item and is_test_predicate(text[m.end() : close - 1]):
                base = module_dir(path) / item.group(1)
                test_files.update({base.with_suffix(".rs"), base / "mod.rs"})
                test_dirs.add(base.as_posix() + "/")

    def test_file(path: Path) -> bool:
        posix = path.as_posix()
        return path in test_files or any(posix.startswith(d) for d in test_dirs)

    occurrences: list[Occurrence] = []
    for crate, path in files:
        text = texts[path]
        if text.startswith("// @generated"):
            continue
        if path.name == "build.rs":
            scan_build_script(crate, path.relative_to(root).as_posix(), text, occurrences)
        if not OS_PREDICATE.search(text):
            continue
        code = strip_noncode(text)
        rel = path.relative_to(root)
        rel_str = rel.as_posix()
        path_test = is_test_path(rel) or test_file(path)
        code_lines = code.splitlines()
        line_starts = [0] + [i + 1 for i, ch in enumerate(code) if ch == "\n"]

        def line_of(index: int) -> int:
            lo, hi = 0, len(line_starts)
            while lo + 1 < hi:
                mid = (lo + hi) // 2
                if line_starts[mid] <= index:
                    lo = mid
                else:
                    hi = mid
            return lo + 1

        # Ranges of items gated by a test predicate (`#[cfg(test)] mod tests { ... }`).
        test_ranges: list[tuple[int, int]] = []
        for m in CFG_ATTR_OPEN.finditer(code):
            open_at = m.end() - 1
            close = balanced(code, open_at)
            if not is_test_predicate(code[open_at + 1 : close - 1]):
                continue
            item = re.compile(r"[{;]").search(code, close)
            if item and code[item.start()] == "{":
                test_ranges.append((m.start(), balanced(code, item.start())))

        for m in CFG_START.finditer(code):
            kind = "cfg_attr" if m.group(1) == "cfg_attr" else ("cfg" if m.group(1) else "cfg!")
            open_at = m.end() - 1
            close = balanced(code, open_at)
            raw = text[open_at + 1 : close - 1]
            pred_code = code[open_at + 1 : close - 1]
            if kind == "cfg_attr":
                # `cfg_attr(predicate, attrs...)`: the predicate, or a `cfg(...)` it applies.
                cut = top_level_comma(pred_code)
                attrs = pred_code[cut:]
                if not OS_PREDICATE.search(pred_code[:cut]) and re.search(r"\bcfg\s*\(", attrs):
                    pred_code = attrs
                else:
                    pred_code, raw = pred_code[:cut], raw[:cut]
            if not OS_PREDICATE.search(pred_code):
                continue
            in_test_block = any(lo <= m.start() < hi for lo, hi in test_ranges)
            test_only = path_test or in_test_block or is_test_predicate(pred_code)
            end_line = line_of(close) + 8
            context = OS_TEST.sub("", raw) + "\n" + "\n".join(code_lines[line_of(close) - 1 : end_line])
            occurrences.append(
                Occurrence(
                    crate=crate,
                    path=rel_str,
                    line=line_of(m.start()),
                    kind=kind,
                    predicate=normalize(raw),
                    test_only=test_only,
                    category=classify(rel_str, context),
                )
            )
    return occurrences


def scan_build_script(crate: str, rel_str: str, text: str, occurrences: list[Occurrence]) -> None:
    """Build scripts see the target through `CARGO_CFG_TARGET_*` environment variables."""
    # The variable names are string literals, so search the text; skip `//` comments.
    for m in BUILD_ENV.finditer(text):
        if _in_comment(text, m.start()):
            continue
        context = "\n".join(text[m.start() :].splitlines()[:8])
        occurrences.append(
            Occurrence(
                crate=crate,
                path=rel_str,
                line=text.count("\n", 0, m.start()) + 1,
                kind="build-env",
                predicate=m.group(0),
                test_only=False,
                category=classify(rel_str, context),
            )
        )


def _in_comment(text: str, index: int) -> bool:
    line_start = text.rfind("\n", 0, index) + 1
    return "//" in text[line_start:index]


def print_table(occurrences: list[Occurrence], files: bool, listing: bool) -> None:
    prod = [o for o in occurrences if not o.test_only]
    tests = [o for o in occurrences if o.test_only]
    crates = sorted({o.crate for o in occurrences})
    cols = [SHORT[c] for c in CATEGORIES]
    header = f"{'crate':<22}{'prod':>5}{'test':>5}  " + "".join(f"{c:>6}" for c in cols)
    print("OS conditionals per crate (prod = production code; category columns count production only)")
    print(header)
    print("-" * len(header))
    by_crate = defaultdict(Counter)
    for o in prod:
        by_crate[o.crate][o.category] += 1
    test_counts = Counter(o.crate for o in tests)
    for crate in crates:
        counts = by_crate[crate]
        row = f"{crate:<22}{sum(counts.values()):>5}{test_counts[crate]:>5}  "
        row += "".join(f"{counts[c] or '.':>6}" for c in CATEGORIES)
        print(row)
    total = Counter(o.category for o in prod)
    print("-" * len(header))
    print(
        f"{'total':<22}{len(prod):>5}{len(tests):>5}  " + "".join(f"{total[c] or '.':>6}" for c in CATEGORIES)
    )
    print("categories: " + ", ".join(f"{SHORT[c]}={c}" for c in CATEGORIES))
    if files or listing:
        per_file = Counter((o.path, o.test_only) for o in occurrences)
        print("\nfiles (production count, test-only count)")
        for path in sorted({o.path for o in occurrences}):
            print(f"  {path}: {per_file[(path, False)]} prod, {per_file[(path, True)]} test")
    if listing:
        print("\noccurrences")
        for o in occurrences:
            flag = " [test]" if o.test_only else ""
            print(f"  {o.path}:{o.line}: {o.kind}({o.predicate}) -> {o.category}{flag}")


def load_allowlist(path: Path) -> dict:
    with path.open("rb") as handle:
        return tomllib.load(handle)


def check(occurrences: list[Occurrence], allowlist_path: Path, root: Path = ROOT) -> list[str]:
    """Problems with the ratchet; an empty list passes."""
    config = load_allowlist(allowlist_path)
    platform_crates = set(config.get("platform", {}).get("crates", []))
    allowed_globs = list(config.get("platform", {}).get("files", [])) + list(config.get("seams", {}).get("files", []))
    legacy: dict[str, int] = dict(config.get("legacy", {}))
    problems: list[str] = []

    def allowed(o_path: str, crate: str) -> bool:
        return crate in platform_crates or any(fnmatch.fnmatchcase(o_path, g) for g in allowed_globs)

    counts = Counter(o.path for o in occurrences if not o.test_only and not allowed(o.path, o.crate))
    lines = defaultdict(list)
    for o in occurrences:
        if not o.test_only and not allowed(o.path, o.crate):
            lines[o.path].append(o.line)
    for path, recorded in sorted(legacy.items()):
        crate = path.split("/")[1] if path.startswith("crates/") else ""
        if allowed(path, crate):
            problems.append(f"{path}: listed under [legacy] but also allowed as platform/seam code; remove it")
        elif not (root / path).is_file():
            problems.append(f"{path}: listed under [legacy] but the file no longer exists; remove the entry")
    for path in sorted(set(counts) | set(legacy)):
        found, recorded = counts.get(path, 0), legacy.get(path)
        where = ", ".join(str(n) for n in lines.get(path, []))
        if recorded is None:
            problems.append(
                f"{path}: {found} OS conditional(s) outside the allowed seams (lines {where}); move them "
                f"behind a seam (hp2_core::sys, the crate's sys.rs, hp2-platform) instead of adding a "
                f"[legacy] entry"
            )
        elif found > recorded:
            problems.append(
                f"{path}: {found} OS conditionals, more than the recorded {recorded} (lines {where}); "
                f"the legacy count may only go down"
            )
        elif found < recorded:
            problems.append(
                f"{path}: {found} OS conditionals, fewer than the recorded {recorded}: lower its [legacy] "
                f"count in {allowlist_path.name}"
                + (" (remove the entry)" if found == 0 else "")
            )
    return problems


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--files", action="store_true", help="list per-file counts")
    parser.add_argument("--list", action="store_true", help="list every occurrence")
    parser.add_argument("--json", action="store_true", help="print occurrences as JSON")
    parser.add_argument("--root", type=Path, default=ROOT, help="repository root to scan (default: this one)")
    parser.add_argument(
        "--check",
        nargs="?",
        const=str(DEFAULT_ALLOWLIST),
        metavar="ALLOWLIST",
        help="fail unless every production OS conditional is allowed by the allow-list",
    )
    args = parser.parse_args(argv)
    occurrences = scan(args.root.resolve())
    if args.json:
        print(json.dumps([asdict(o) for o in occurrences], indent=1))
        return 0
    if args.check:
        problems = check(occurrences, Path(args.check).resolve(), args.root.resolve())
        prod = sum(1 for o in occurrences if not o.test_only)
        if problems:
            print("os-cfg: OS conditionals outside the allowed seams (Docs/RUST_STYLE.md, \"OS conditionals\"):")
            for problem in problems:
                print(f"  {problem}")
            return 1
        print(f"os-cfg: ok ({prod} production OS conditionals, all in platform code, seams or recorded legacy files)")
        return 0
    print_table(occurrences, args.files, args.list)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
