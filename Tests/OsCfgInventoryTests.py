#!/usr/bin/env python3
"""Contracts for Build/os_cfg_inventory.py: what counts as an OS conditional, what is
test-only, and the allow-list ratchet (`cargo xtask os-cfg`)."""

from __future__ import annotations

import importlib.util
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
SPEC = importlib.util.spec_from_file_location("os_cfg_inventory", REPO / "Build" / "os_cfg_inventory.py")
assert SPEC and SPEC.loader
inventory = importlib.util.module_from_spec(SPEC)
sys.modules["os_cfg_inventory"] = inventory
SPEC.loader.exec_module(inventory)


def write(root: Path, relative: str, text: str) -> None:
    path = root / relative
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(textwrap.dedent(text), encoding="utf-8")


class Fixture:
    """A throwaway repository with one portable crate and one platform crate."""

    def __init__(self) -> None:
        self._dir = tempfile.TemporaryDirectory()
        self.root = Path(self._dir.name)
        write(self.root, "crates/portable/Cargo.toml", "[package]\nname = \"portable\"\n")
        write(self.root, "crates/plat/Cargo.toml", "[package]\nname = \"plat\"\n")
        write(self.root, "crates/hp2-script-aot-x/Cargo.toml", "[package]\nname = \"gen\"\n")
        write(self.root, "crates/hp2-script-aot-x/src/lib.rs", "#[cfg(windows)]\nfn generated() {}\n")
        write(
            self.root,
            "crates/portable/src/lib.rs",
            """\
            // #[cfg(windows)] in a comment is not code
            const TEXT: &str = "#[cfg(unix)] in a string is not code";
            const RAW: &str = r#"cfg!(target_os = "macos")"#;
            #[cfg(feature = "windows-like")]
            fn feature_only() {}
            #[cfg(windows)]
            fn one() {}
            #[cfg(all(
                feature = "x",
                target_os = "macos"
            ))]
            fn two() {}
            fn three() -> bool { cfg!(target_family = "wasm") }
            #[cfg_attr(unix, inline)]
            fn four() {}
            #[cfg_attr(feature = "x", cfg(windows))]
            fn five() {}
            #[cfg(test)]
            mod tests {
                #[cfg(unix)]
                fn test_only() {}
            }
            #[cfg(all(test, windows))]
            fn test_predicate() {}
            #[cfg(all(test, any(unix, windows)))]
            mod declared_tests;
            """,
        )
        write(self.root, "crates/portable/src/declared_tests.rs", "#[cfg(unix)]\nfn t() {}\n")
        write(self.root, "crates/portable/tests/integration.rs", "#[cfg(windows)]\nfn t() {}\n")
        write(self.root, "crates/portable/src/seam.rs", "#[cfg(unix)]\npub const X: bool = true;\n")
        write(
            self.root,
            "crates/portable/build.rs",
            'fn main() { let _ = std::env::var("CARGO_CFG_TARGET_OS"); } // CARGO_CFG_TARGET_ENV\n',
        )
        write(self.root, "crates/plat/src/lib.rs", "#[cfg(windows)]\nfn p() {}\n")

    def allowlist(self, legacy: str) -> Path:
        path = self.root / "allow.toml"
        path.write_text(
            textwrap.dedent(
                """\
                [platform]
                crates = ["plat"]
                [seams]
                files = ["crates/portable/src/seam.rs", "crates/portable/build.rs"]
                [legacy]
                """
            )
            + legacy,
            encoding="utf-8",
        )
        return path

    def close(self) -> None:
        self._dir.cleanup()


class InventoryTests(unittest.TestCase):
    def setUp(self) -> None:
        self.fixture = Fixture()
        self.addCleanup(self.fixture.close)
        self.occurrences = inventory.scan(self.fixture.root)

    def in_file(self, relative: str, test_only: bool | None = None) -> list:
        return [
            o
            for o in self.occurrences
            if o.path == relative and (test_only is None or o.test_only == test_only)
        ]

    def test_counts_attributes_macros_and_cfg_attr_predicates_only(self) -> None:
        production = self.in_file("crates/portable/src/lib.rs", test_only=False)
        self.assertEqual([o.line for o in production], [6, 8, 13, 14, 16])
        self.assertEqual([o.kind for o in production], ["cfg", "cfg", "cfg!", "cfg_attr", "cfg_attr"])
        self.assertEqual(production[1].predicate, 'all(feature = "x", target_os = "macos")')
        self.assertEqual(production[3].predicate, "unix")

    def test_reports_test_only_code_separately(self) -> None:
        # `mod tests { #[cfg(unix)] }`, `all(test, windows)` and the `all(test, any(unix,
        # windows))` declaration of `declared_tests` itself.
        self.assertEqual(len(self.in_file("crates/portable/src/lib.rs", test_only=True)), 3)
        self.assertEqual(len(self.in_file("crates/portable/src/declared_tests.rs", test_only=True)), 1)
        self.assertEqual(len(self.in_file("crates/portable/tests/integration.rs", test_only=True)), 1)

    def test_skips_generated_crates_and_counts_build_script_target_reads(self) -> None:
        self.assertFalse([o for o in self.occurrences if o.crate.startswith("hp2-script-aot")])
        build = self.in_file("crates/portable/build.rs")
        self.assertEqual([o.predicate for o in build], ["CARGO_CFG_TARGET_OS"])

    def check(self, legacy: str) -> list[str]:
        return inventory.check(self.occurrences, self.fixture.allowlist(legacy), self.fixture.root)

    def test_exact_legacy_count_passes(self) -> None:
        self.assertEqual(self.check('"crates/portable/src/lib.rs" = 5\n'), [])

    def test_unlisted_file_fails(self) -> None:
        problems = self.check("")
        self.assertEqual(len(problems), 1)
        self.assertIn("crates/portable/src/lib.rs: 5 OS conditional(s) outside the allowed seams", problems[0])
        self.assertIn("lines 6, 8, 13, 14, 16", problems[0])

    def test_increased_count_fails(self) -> None:
        problems = self.check('"crates/portable/src/lib.rs" = 4\n')
        self.assertEqual(len(problems), 1)
        self.assertIn("more than the recorded 4", problems[0])

    def test_decreased_count_asks_for_a_lower_record(self) -> None:
        problems = self.check('"crates/portable/src/lib.rs" = 6\n')
        self.assertEqual(len(problems), 1)
        self.assertIn("fewer than the recorded 6: lower its [legacy] count", problems[0])

    def test_stale_and_overlapping_legacy_entries_fail(self) -> None:
        problems = self.check(
            '"crates/portable/src/lib.rs" = 5\n"crates/portable/src/gone.rs" = 1\n"crates/portable/src/seam.rs" = 1\n'
        )
        self.assertTrue(any("gone.rs: listed under [legacy] but the file no longer exists" in p for p in problems))
        self.assertTrue(any("seam.rs: listed under [legacy] but also allowed" in p for p in problems))


class RepositoryTests(unittest.TestCase):
    def test_repository_passes_its_allow_list(self) -> None:
        occurrences = inventory.scan(REPO)
        self.assertEqual(inventory.check(occurrences, inventory.DEFAULT_ALLOWLIST, REPO), [])


if __name__ == "__main__":
    unittest.main()
