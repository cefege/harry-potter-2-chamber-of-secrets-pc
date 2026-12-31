#!/usr/bin/env python3
"""Contract tests for Build/check_windows_package.py with synthetic PE32+ images.

The checker gates every Windows ZIP on its file list, PE machine and the absence of
dynamic C runtime imports. These tests build minimal images in memory, so they run on
every host without a Windows toolchain.
"""
from __future__ import annotations

import contextlib
import io
import json
import os
import struct
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

REPOSITORY_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPOSITORY_ROOT / "Build"))
import check_windows_package as checker  # noqa: E402

AMD64, ARM64 = 0x8664, 0xAA64


def fixed_file_info(file_version: tuple[int, int, int, int], product_version: tuple[int, int, int, int]) -> bytes:
    """A VS_FIXEDFILEINFO (signature, structure version, file and product versions, zeros)."""
    def split(version: tuple[int, int, int, int]) -> tuple[int, int]:
        return (version[0] << 16) | version[1], (version[2] << 16) | version[3]
    return struct.pack("<IIIIII", 0xFEEF04BD, 0x00010000, *split(file_version), *split(product_version)) + bytes(28)


def pe_image(machine: int, imports: list[str], *, magic: int = 0x20B,
             version: tuple[int, int, int, int] | None = None,
             product: tuple[int, int, int, int] | None = None) -> bytes:
    """A PE image whose import directory names `imports`, with a .rsrc VERSIONINFO if `version`."""
    section_rva, section_offset = 0x1000, 0x400
    names = bytearray()
    name_rvas = []
    descriptors_size = 20 * (len(imports) + 1)
    for name in imports:
        name_rvas.append(section_rva + descriptors_size + len(names))
        names += name.encode("ascii") + b"\0"
    section = bytearray()
    for name_rva in name_rvas:
        section += struct.pack("<IIIII", 0, 0, 0, name_rva, 0)
    section += bytes(20) + names
    section += bytes(-len(section) % 0x200)
    resources = b""
    if version is not None:
        # Stand-in VS_VERSIONINFO header before the fixed block, as resource compilers write it.
        resources = "VS_VERSION_INFO".encode("utf-16-le") + bytes(4) + fixed_file_info(version, product or version)
        resources += bytes(-len(resources) % 0x200)

    image = bytearray(section_offset)
    image[0:2] = b"MZ"
    struct.pack_into("<I", image, 0x3C, 0x40)
    image[0x40:0x44] = b"PE\0\0"
    struct.pack_into("<HHIIIHH", image, 0x44, machine, 2 if resources else 1, 0, 0, 0, 240, 0x22)
    optional = 0x58
    struct.pack_into("<H", image, optional, magic)
    struct.pack_into("<H", image, optional + 68, 3)
    struct.pack_into("<I", image, optional + 108, 16)
    struct.pack_into("<II", image, optional + 112 + 8, section_rva, descriptors_size)
    struct.pack_into("<8sIIII", image, optional + 240, b".idata", len(section), section_rva,
                     len(section), section_offset)
    if resources:
        struct.pack_into("<8sIIII", image, optional + 280, b".rsrc", len(resources), 0x2000,
                         len(resources), section_offset + len(section))
    return bytes(image + section + resources)


class WindowsPackageContracts(unittest.TestCase):
    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory(prefix="hp2-windows-package-")
        self.root = Path(self.temporary.name)

    def tearDown(self) -> None:
        self.temporary.cleanup()

    def make_zip(self, *, machine: int = AMD64, game_imports=("KERNEL32.dll", "USER32.dll"),
                 omit: tuple[str, ...] = (), extra: dict[str, bytes] | None = None, magic: int = 0x20B,
                 version: tuple[int, int, int, int] | None = (0, 2, 2, 0),
                 product: tuple[int, int, int, int] | None = None) -> Path:
        files = {name: b"text\n" for name in checker.EXPECTED_FILES}
        files["hp2_game_rust.exe"] = pe_image(machine, list(game_imports), magic=magic,
                                              version=version, product=product)
        files["hp2_import.exe"] = pe_image(machine, ["KERNEL32.dll", "bcryptprimitives.dll"], magic=magic)
        for name in omit:
            del files[name]
        files.update(extra or {})
        path = self.root / "HP2-Windows.zip"
        with zipfile.ZipFile(path, "w") as archive:
            archive.writestr("licenses/", b"")
            for name, data in sorted(files.items()):
                archive.writestr(name, data)
        return path

    def run_checker(self, *arguments: str) -> int:
        # The checker prints its verdict; the report file is what these tests assert.
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            return checker.main(list(arguments))

    def check(self, arch: str, package: Path, *extra: str) -> tuple[int, dict]:
        output = self.root / "report.json"
        code = self.run_checker("--arch", arch, "--zip", str(package), "--output", str(output), *extra)
        return code, json.loads(output.read_text(encoding="utf-8"))

    def test_static_runtime_package_passes_and_reports_imports(self) -> None:
        code, report = self.check("x64", self.make_zip())
        self.assertEqual(code, 0, report["findings"])
        self.assertTrue(report["ok"])
        game = report["zip"]["executables"]["hp2_game_rust.exe"]
        self.assertEqual(game["machine"], AMD64)
        self.assertEqual(game["imports"], ["KERNEL32.dll", "USER32.dll"])

    def test_arm64_package_passes_for_arm64_only(self) -> None:
        package = self.make_zip(machine=ARM64)
        self.assertEqual(self.check("arm64", package)[0], 0)
        code, report = self.check("x64", package)
        self.assertEqual(code, 1)
        self.assertIn("hp2_game_rust.exe: machine 0xaa64, expected 0x8664 (x64)", report["findings"])

    def test_dynamic_c_runtime_imports_fail(self) -> None:
        for dll in ("VCRUNTIME140.dll", "vcruntime140_1.dll", "MSVCP140.dll", "ucrtbase.dll",
                    "api-ms-win-crt-runtime-l1-1-0.dll"):
            with self.subTest(dll=dll):
                code, report = self.check("x64", self.make_zip(game_imports=("KERNEL32.dll", dll)))
                self.assertEqual(code, 1)
                self.assertEqual(report["findings"], [f"hp2_game_rust.exe: imports the dynamic C runtime {dll}"])

    def test_system_api_sets_are_not_runtime_imports(self) -> None:
        code, report = self.check("x64", self.make_zip(game_imports=("api-ms-win-core-synch-l1-2-0.dll",)))
        self.assertEqual(code, 0, report["findings"])

    def test_file_list_is_exact(self) -> None:
        package = self.make_zip(omit=("licenses/RUNTIME-LICENSES-WINDOWS.txt",),
                                extra={"hp2_game_rust.pdb": b"symbols"})
        code, report = self.check("x64", package)
        self.assertEqual(code, 1)
        self.assertEqual(report["findings"], ["ZIP is missing licenses/RUNTIME-LICENSES-WINDOWS.txt",
                                              "ZIP has unexpected file hp2_game_rust.pdb"])

    def test_unsafe_paths_fail(self) -> None:
        code, report = self.check("x64", self.make_zip(extra={"../evil.txt": b"x"}))
        self.assertEqual(code, 1)
        self.assertIn("ZIP has an unsafe or non-portable path ../evil.txt", report["findings"])

    def test_pe32_image_fails(self) -> None:
        code, report = self.check("x64", self.make_zip(magic=0x10B))
        self.assertEqual(code, 1)
        self.assertIn("hp2_game_rust.exe: not a PE32+ image (optional header magic 0x10b)", report["findings"])

    def test_installer_needs_inno_setup_marker(self) -> None:
        package = self.make_zip()
        installer = self.root / "Setup.exe"
        installer.write_bytes(pe_image(AMD64, ["KERNEL32.dll"]))
        code, report = self.check("x64", package, "--installer", str(installer))
        self.assertEqual(code, 1)
        self.assertEqual(report["findings"], ["Setup.exe: no Inno Setup marker"])
        installer.write_bytes(pe_image(AMD64, ["KERNEL32.dll"]) + b"Inno Setup Setup Data (6.4.0)")
        self.assertEqual(self.check("x64", package, "--installer", str(installer))[0], 0)

    def test_game_version_must_match_the_release(self) -> None:
        self.assertEqual(self.check("x64", self.make_zip(), "--expect-version", "0.2.2")[0], 0)
        code, report = self.check("x64", self.make_zip(version=(0, 1, 0, 0)), "--expect-version", "0.2.2")
        self.assertEqual(code, 1)
        self.assertEqual(report["findings"], ["hp2_game_rust.exe: file version 0.1.0.0, expected 0.2.2.0",
                                              "hp2_game_rust.exe: product version 0.1.0.0, expected 0.2.2.0"])
        code, report = self.check("x64", self.make_zip(product=(0, 1, 0, 0)), "--expect-version", "0.2.2")
        self.assertEqual(report["findings"], ["hp2_game_rust.exe: product version 0.1.0.0, expected 0.2.2.0"])
        code, report = self.check("x64", self.make_zip(version=None), "--expect-version", "0.2.2")
        self.assertEqual(report["findings"], ["hp2_game_rust.exe: no VERSIONINFO, expected 0.2.2.0"])
        # Without --expect-version the version is reported, not required.
        code, report = self.check("x64", self.make_zip(version=None))
        self.assertEqual(code, 0, report["findings"])
        self.assertIsNone(report["zip"]["executables"]["hp2_game_rust.exe"]["version"])

    def test_installer_version_must_match_the_release(self) -> None:
        package = self.make_zip()
        installer = self.root / "Setup.exe"
        # Inno Setup's setup program may be a 32-bit (PE32) image; its version is still read.
        installer.write_bytes(pe_image(0x14C, ["KERNEL32.dll"], magic=0x10B, version=(0, 2, 2, 0))
                              + b"Inno Setup Setup Data (6.4.0)")
        code, report = self.check("x64", package, "--installer", str(installer), "--expect-version", "0.2.2")
        self.assertEqual(code, 0, report["findings"])
        self.assertEqual(report["installer"]["version"], {"file": "0.2.2.0", "product": "0.2.2.0"})
        code, report = self.check("x64", package, "--installer", str(installer), "--expect-version", "0.2.3")
        self.assertEqual(code, 1)
        self.assertIn("Setup.exe: file version 0.2.2.0, expected 0.2.3.0", report["findings"])

    def test_expect_version_must_be_numeric(self) -> None:
        output = self.root / "report.json"
        code = self.run_checker("--arch", "x64", "--zip", str(self.make_zip()), "--output", str(output),
                                "--expect-version", "v0.2.2")
        self.assertEqual(code, 2)
        self.assertFalse(output.exists())

    @unittest.skipIf(os.name == "nt", "--launch runs the importer on Windows")
    def test_launch_requires_windows(self) -> None:
        output = self.root / "report.json"
        code = self.run_checker("--arch", "x64", "--zip", str(self.make_zip()), "--output", str(output), "--launch")
        self.assertEqual(code, 2)
        self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
