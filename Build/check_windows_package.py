#!/usr/bin/env python3
"""Checks a Windows package (HP2-Windows-<arch>.zip) and, optionally, its installer.

The ZIP must hold exactly the files HP2Install.cmake stages: both executables, the
README and the license notices, with no debug symbols or game data. Every executable
must be a PE32+ image for the requested architecture, and must not import the Visual
C++ or Universal C runtime DLLs (vcruntime*, msvcp*, ucrtbase*, api-ms-win-crt-*):
the static CRT is what lets the package run without the VC++ Redistributable.

The PE parsing is pure Python, so the check also runs on macOS/Linux against
cross-compiled executables. --launch (Windows only) extracts the ZIP and starts
hp2_import.exe without arguments, which must exit with its usage error (code 2):
a missing runtime DLL would stop the process before main runs.

    python3 Build/check_windows_package.py --arch x64 \\
        --zip dist/windows-x64/HP2-Windows-x64.zip \\
        --installer dist/windows-x64/HP2-Windows-x64-Setup.exe --launch
"""
from __future__ import annotations

import argparse
import json
import os
import struct
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

EXPECTED_FILES = {
    "hp2_game_rust.exe",
    "hp2_import.exe",
    "README.txt",
    "licenses/NOTICE.md",
    "licenses/RUNTIME-LICENSES.txt",
    "licenses/RUNTIME-LICENSES-WINDOWS.txt",
    "licenses/sadie_h14_LICENSE.txt",
    "licenses/sadie_h14_provenance.txt",
}
EXECUTABLES = ("hp2_game_rust.exe", "hp2_import.exe")
MACHINES = {"x64": 0x8664, "arm64": 0xAA64}
FORBIDDEN_IMPORT_PREFIXES = ("vcruntime", "msvcp", "ucrtbase", "api-ms-win-crt-", "concrt", "vccorlib")


class PeError(ValueError):
    pass


def pe_facts(data: bytes) -> dict[str, object]:
    """Machine, optional-header magic, subsystem and imported DLL names of a PE image."""
    def unpack(fmt: str, offset: int) -> tuple:
        if offset < 0 or offset + struct.calcsize(fmt) > len(data):
            raise PeError(f"truncated PE image at offset {offset:#x}")
        return struct.unpack_from(fmt, data, offset)

    if data[:2] != b"MZ":
        raise PeError("missing MZ header")
    (pe_offset,) = unpack("<I", 0x3C)
    if data[pe_offset:pe_offset + 4] != b"PE\0\0":
        raise PeError("missing PE signature")
    machine, section_count, _, _, _, optional_size, _ = unpack("<HHIIIHH", pe_offset + 4)
    optional = pe_offset + 24
    (magic,) = unpack("<H", optional)
    if magic != 0x20B:
        raise PeError(f"not a PE32+ image (optional header magic {magic:#x})")
    (subsystem,) = unpack("<H", optional + 68)
    (directory_count,) = unpack("<I", optional + 108)
    import_rva = import_size = 0
    if directory_count > 1:
        import_rva, import_size = unpack("<II", optional + 112 + 8)
    sections = []
    table = optional + optional_size
    for index in range(section_count):
        _, virtual_size, virtual_address, raw_size, raw_pointer = unpack("<8sIIII", table + 40 * index)
        sections.append((virtual_address, max(virtual_size, raw_size), raw_pointer))

    def file_offset(rva: int) -> int:
        for virtual_address, size, raw_pointer in sections:
            if virtual_address <= rva < virtual_address + size:
                return raw_pointer + rva - virtual_address
        raise PeError(f"RVA {rva:#x} is outside every section")

    def c_string(rva: int) -> str:
        start = file_offset(rva)
        end = data.find(b"\0", start)
        if end < 0:
            raise PeError("unterminated import name")
        return data[start:end].decode("ascii")

    imports: list[str] = []
    if import_rva and import_size:
        descriptor = file_offset(import_rva)
        while True:
            lookup, _, _, name_rva, thunk = unpack("<IIIII", descriptor)
            if not (lookup or name_rva or thunk):
                break
            imports.append(c_string(name_rva))
            descriptor += 20
    return {"machine": machine, "subsystem": subsystem, "imports": imports}


def check_zip(path: Path, arch: str, findings: list[str]) -> dict[str, object]:
    report: dict[str, object] = {"path": str(path), "executables": {}}
    if not path.is_file():
        findings.append(f"missing ZIP: {path}")
        return report
    with zipfile.ZipFile(path) as archive:
        names = archive.namelist()
        files = {name for name in names if not name.endswith("/")}
        report["entries"] = sorted(names)
        for name in sorted(EXPECTED_FILES - files):
            findings.append(f"ZIP is missing {name}")
        for name in sorted(files - EXPECTED_FILES):
            findings.append(f"ZIP has unexpected file {name}")
        for name in names:
            if name.startswith(("/", "\\")) or ".." in Path(name).parts or "\\" in name:
                findings.append(f"ZIP has an unsafe or non-portable path {name}")
        for name in EXECUTABLES:
            if name not in files:
                continue
            try:
                facts = pe_facts(archive.read(name))
            except PeError as error:
                findings.append(f"{name}: {error}")
                continue
            report["executables"][name] = facts
            if facts["machine"] != MACHINES[arch]:
                findings.append(f"{name}: machine {facts['machine']:#x}, expected {MACHINES[arch]:#x} ({arch})")
            for dll in facts["imports"]:
                if dll.lower().startswith(FORBIDDEN_IMPORT_PREFIXES):
                    findings.append(f"{name}: imports the dynamic C runtime {dll}")
    return report


def check_installer(path: Path, arch: str, findings: list[str]) -> dict[str, object]:
    report: dict[str, object] = {"path": str(path)}
    if not path.is_file():
        findings.append(f"missing installer: {path}")
        return report
    data = path.read_bytes()
    report["size"] = len(data)
    if data[:2] != b"MZ":
        findings.append(f"{path.name}: not a Windows executable")
    elif b"Inno Setup" not in data:
        findings.append(f"{path.name}: no Inno Setup marker")
    return report


def launch_importer(zip_path: Path, findings: list[str]) -> dict[str, object]:
    with tempfile.TemporaryDirectory(prefix="hp2-package-") as work:
        with zipfile.ZipFile(zip_path) as archive:
            archive.extractall(work)
        result = subprocess.run([str(Path(work) / "hp2_import.exe")], capture_output=True,
                                timeout=120, check=False)
    stderr = result.stderr.decode("utf-8", "replace")
    if result.returncode != 2 or "--retail-root" not in stderr:
        findings.append(f"hp2_import.exe without arguments exited {result.returncode:#x}: {stderr.strip()!r}")
    return {"returncode": result.returncode, "stderr": stderr}


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--arch", required=True, choices=sorted(MACHINES))
    parser.add_argument("--zip", required=True, type=Path)
    parser.add_argument("--installer", type=Path)
    parser.add_argument("--launch", action="store_true", help="run hp2_import.exe from the ZIP (Windows only)")
    parser.add_argument("--output", type=Path,
                        help="report JSON (default: HP2_ARTIFACT_DIR/windows-package-<arch>.json)")
    args = parser.parse_args(argv)
    output = args.output
    if output is None and os.environ.get("HP2_ARTIFACT_DIR"):
        output = Path(os.environ["HP2_ARTIFACT_DIR"]) / f"windows-package-{args.arch}.json"
    if output is None:
        print("--output or HP2_ARTIFACT_DIR is required", file=sys.stderr)
        return 2
    if args.launch and os.name != "nt":
        print("--launch needs a Windows host", file=sys.stderr)
        return 2

    findings: list[str] = []
    report: dict[str, object] = {"version": 1, "arch": args.arch, "zip": check_zip(args.zip, args.arch, findings)}
    if args.installer:
        report["installer"] = check_installer(args.installer, args.arch, findings)
    if args.launch and args.zip.is_file():
        report["launch"] = launch_importer(args.zip, findings)
    report["findings"] = findings
    report["ok"] = not findings
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    for finding in findings:
        print("FAIL:", finding, file=sys.stderr)
    print("%s: %s" % ("PASS" if not findings else "FAIL", output))
    return 1 if findings else 0


if __name__ == "__main__":
    sys.exit(main())
