#!/usr/bin/env python3
"""Contracts for Build/extern_c_inventory.py: how each `extern "C" fn` is put in a
family, and the per-crate Rust-to-Rust ratchet (`cargo xtask extern-c`)."""

from __future__ import annotations

import importlib.util
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
SPEC = importlib.util.spec_from_file_location("extern_c_inventory", REPO / "Build" / "extern_c_inventory.py")
assert SPEC and SPEC.loader
inventory = importlib.util.module_from_spec(SPEC)
sys.modules["extern_c_inventory"] = inventory
SPEC.loader.exec_module(inventory)


def write(root: Path, relative: str, text: str) -> None:
    path = root / relative
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(textwrap.dedent(text), encoding="utf-8")


class Fixture:
    """A throwaway repository: one crate owns a table, another fills and calls it."""

    def __init__(self) -> None:
        self._dir = tempfile.TemporaryDirectory()
        self.root = Path(self._dir.name)
        for name in ("owner", "user", "hp2-script-aot-x"):
            write(self.root, f"crates/{name}/Cargo.toml", f'[package]\nname = "{name}"\n')
        write(
            self.root,
            "crates/hp2-script-aot-x/src/lib.rs",
            'pub extern "C" fn generated() {}\nstruct Named;\n// Services in a comment is prose, not a use\n',
        )
        write(
            self.root,
            "crates/owner/src/lib.rs",
            """\
            use std::ffi::c_void;
            // extern "C" fn in_a_comment() {}
            const TEXT: &str = "extern \\"C\\" fn in_a_string()";
            pub type Leaf = unsafe extern "C" fn(*mut c_void) -> i32;
            pub type Hp2VmNativeHandler = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;
            #[repr(C)]
            pub struct Services {
                pub context: *mut c_void,
                pub read: unsafe extern "C" fn(*mut c_void, *mut i32) -> i32,
                pub write: Option<unsafe extern "C" fn(*mut c_void, i32) -> i32>,
                pub leaf: Leaf,
            }
            pub unsafe fn run(services: &Services) -> i32 {
                let mut value = 0;
                unsafe { (services.read)(services.context, &mut value) };
                value
            }
            pub unsafe fn visit(callback: unsafe extern "C" fn(*mut c_void)) {
                unsafe { callback(std::ptr::null_mut()) }
            }
            unsafe extern "C" {
                fn qsort(base: *mut c_void, n: usize, w: usize, cmp: unsafe extern "C" fn(*const c_void, *const c_void) -> i32);
            }
            unsafe extern "C" fn compare(_: *const c_void, _: *const c_void) -> i32 { 0 }
            pub unsafe fn sort() { unsafe { qsort(std::ptr::null_mut(), 0, 0, compare) } }
            #[unsafe(no_mangle)]
            pub extern "C" fn exported() {}
            pub unsafe extern "C" fn direct() -> i32 { 1 }
            #[cfg(test)]
            mod tests {
                unsafe extern "C" fn fake(_: *mut std::ffi::c_void) -> i32 { 0 }
            }
            """,
        )
        write(
            self.root,
            "crates/user/src/lib.rs",
            """\
            use owner::{Services, Leaf};
            use std::ffi::c_void;
            unsafe extern "C" fn read(_: *mut c_void, out: *mut i32) -> i32 { 0 }
            unsafe extern "C" fn write_value(_: *mut c_void, _: i32) -> i32 { 0 }
            unsafe extern "C" fn leaf(_: *mut c_void) -> i32 { 0 }
            unsafe extern "C" fn visitor(_: *mut c_void) {}
            pub fn services(context: *mut c_void) -> Services {
                Services { context, read, write: Some(write_value), leaf }
            }
            pub unsafe fn go() { unsafe { owner::visit(visitor); owner::direct(); } }
            """,
        )
        write(self.root, "crates/user/tests/fixture.rs", 'unsafe extern "C" fn fake_read() {}\n')

    def baseline(self, body: str) -> Path:
        path = self.root / "baseline.toml"
        path.write_text("[crates]\n" + body, encoding="utf-8")
        return path

    def close(self) -> None:
        self._dir.cleanup()


class InventoryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.fixture = Fixture()
        cls.result = inventory.scan(cls.fixture.root)

    @classmethod
    def tearDownClass(cls) -> None:
        cls.fixture.close()

    def family(self, path: str, line: int) -> str:
        found = [o.family for o in self.result.occurrences if o.path == path and o.line == line]
        self.assertEqual(len(found), 1, f"{path}:{line}: {found}")
        return found[0]

    def test_comments_strings_and_generated_crates_are_not_scanned(self) -> None:
        self.assertFalse([o for o in self.result.occurrences if o.crate.startswith("hp2-script-aot")])
        self.assertFalse([o for o in self.result.occurrences if o.line in (2, 3) and o.crate == "owner"])

    def test_table_fields_and_their_functions(self) -> None:
        owner = "crates/owner/src/lib.rs"
        user = "crates/user/src/lib.rs"
        self.assertEqual(self.family(owner, 4), "a")  # alias used by `leaf`
        self.assertEqual(self.family(owner, 9), "a")
        self.assertEqual(self.family(owner, 10), "a")
        for line in (3, 4, 5):
            self.assertEqual(self.family(user, line), "b")
        table = self.result.tables["Services"]
        self.assertEqual(table.fn_fields, ["read", "write", "leaf"])
        self.assertEqual(table.fields, 4)
        self.assertTrue(table.repr_c)
        self.assertEqual(table.constructions, [f"{user}:8"])
        self.assertEqual(table.calls, 1)
        self.assertEqual(table.crates, ["user"])
        self.assertEqual(table.functions, 3)

    def test_native_foreign_exported_test_and_other(self) -> None:
        owner = "crates/owner/src/lib.rs"
        self.assertEqual(self.family(owner, 5), "c")
        self.assertEqual(self.family(owner, 22), "d")  # type inside the extern block
        self.assertEqual(self.family(owner, 24), "d")  # handed to qsort
        self.assertEqual(self.family(owner, 27), "e")
        self.assertEqual(self.family(owner, 28), "g")  # only called directly
        self.assertEqual(self.family(owner, 31), "f")
        self.assertEqual(self.family(owner, 18), "g")  # callback parameter
        self.assertEqual(self.family("crates/user/src/lib.rs", 6), "g")  # argument of owner::visit
        self.assertEqual(self.family("crates/user/tests/fixture.rs", 1), "f")

    def test_generated_sources_put_a_table_out_of_scope(self) -> None:
        self.assertEqual(self.result.tables["Services"].generated_refs, [])
        write(self.fixture.root, "crates/hp2-script-aot-x/src/more.rs", "fn f(_: Services) {}\n")
        try:
            result = inventory.scan(self.fixture.root)
            self.assertEqual(result.tables["Services"].generated_refs, ["crates/hp2-script-aot-x"])
        finally:
            (self.fixture.root / "crates/hp2-script-aot-x/src/more.rs").unlink()

    def test_ratchet_counts_families_a_b_and_g(self) -> None:
        counts = inventory.crate_counts(self.result.occurrences)
        self.assertEqual(sum(counts["owner"][f] for f in "abg"), 5)
        self.assertEqual(sum(counts["user"][f] for f in "abg"), 4)
        ok = self.fixture.baseline("owner = 5\nuser = 4\n")
        self.assertEqual(inventory.check(self.result.occurrences, ok), [])
        rise = inventory.check(self.result.occurrences, self.fixture.baseline("owner = 4\nuser = 4\n"))
        self.assertEqual(len(rise), 1)
        self.assertIn("owner: 5 Rust-to-Rust", rise[0])
        self.assertIn("more than the recorded 4", rise[0])
        fall = inventory.check(self.result.occurrences, self.fixture.baseline("owner = 6\nuser = 4\nold = 1\n"))
        self.assertEqual(len(fall), 2)
        self.assertTrue(any("fewer than the recorded 6: lower it" in p for p in fall))
        self.assertTrue(any(p.startswith("old: 0") and "remove the entry" in p for p in fall))


class RepositoryTests(unittest.TestCase):
    def test_repository_matches_its_baseline(self) -> None:
        result = inventory.scan(REPO, with_tables=False)
        self.assertEqual(inventory.check(result.occurrences, inventory.DEFAULT_BASELINE), [])


if __name__ == "__main__":
    unittest.main()
