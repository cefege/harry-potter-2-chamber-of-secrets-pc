#!/usr/bin/env python3
"""Frozen-input integrity and deterministic generation contracts (no retail data needed)."""
import contextlib
import gzip
import importlib.util
import io
import json
import os
from pathlib import Path
import tempfile
import unittest

REPO = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("script_aot", REPO / "Build/script_aot.py")
aot = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(aot)


class InputContracts(unittest.TestCase):
    def setUp(self):
        self.tree = tempfile.TemporaryDirectory(dir=os.environ.get("HP2_ARTIFACT_DIR"))
        self.addCleanup(self.tree.cleanup)
        self.root = Path(self.tree.name)
        self.audit = self.root / "audit.json"
        self.layouts = self.root / "layouts.json"
        self.registry = self.root / "registry"
        self.registry.mkdir()
        self.ownership = self.root / "ownership.json"
        self.ownership.write_text(json.dumps({"schema_version": 1, "functions": []}))
        self.audit.write_text(json.dumps({"units": []}))
        self.layouts.write_text(json.dumps({"classes": [], "types": []}))
        for package in ("core", "engine"):
            (self.registry / f"{package}-registry-reconciliation.json").write_text(
                json.dumps({"natives": [], "opcode_only": []}))

    def run_cli(self, *args):
        if args and args[0] == "generate":
            args = (*args, "--ownership", self.ownership)
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            return aot.main(list(map(str, args)))

    def freeze(self, leaf):
        output = self.root / leaf
        self.assertEqual(self.run_cli("freeze-inputs", "--audit", self.audit,
                                     "--layouts", self.layouts, "--registry", self.registry,
                                     "--output", output), 0)
        return output

    def test_freeze_is_byte_deterministic_and_refuses_overwrite(self):
        first, second = self.freeze("one"), self.freeze("two")
        for path in first.iterdir():
            self.assertEqual(path.read_bytes(), (second / path.name).read_bytes(), path.name)
        self.assertEqual((first / "audit.json.gz").read_bytes()[4:8], bytes(4))
        self.assertEqual(gzip.decompress((first / "audit.json.gz").read_bytes()), self.audit.read_bytes())
        self.assertEqual(self.run_cli("freeze-inputs", "--audit", self.audit,
                                     "--layouts", self.layouts, "--registry", self.registry,
                                     "--output", first), 2)

    def test_missing_and_corrupt_inputs_fail_before_generation(self):
        for role, (filename, _) in aot.SNAPSHOT_FILES.items():
            for damage in ("missing", "changed"):
                with self.subTest(role=role, damage=damage):
                    snapshot = self.freeze(f"{role}-{damage}")
                    path = snapshot / filename
                    if damage == "missing":
                        path.unlink()
                    else:
                        path.write_bytes(path.read_bytes() + b"damaged")
                    output = self.root / f"output-{role}-{damage}"
                    self.assertEqual(self.run_cli("generate", "--all", "--snapshot", snapshot,
                                                 "--out", output), 2)
                    self.assertFalse(output.exists())

    def test_decoded_digest_and_manifest_schema_are_checked(self):
        for key, value in (("decoded_sha256", "0" * 64), ("file", "../escape")):
            snapshot = self.freeze(key)
            path = snapshot / "manifest.json"
            manifest = json.loads(path.read_text())
            manifest["inputs"]["audit"][key] = value
            path.write_text(json.dumps(manifest))
            with self.assertRaises(ValueError):
                aot.read_snapshot(snapshot)
        snapshot = self.freeze("schema")
        path = snapshot / "manifest.json"
        manifest = json.loads(path.read_text())
        manifest["schema_version"] = 2
        path.write_text(json.dumps(manifest))
        with self.assertRaises(ValueError):
            aot.read_snapshot(snapshot)

    def test_frozen_generation_checks_changed_and_stale_outputs(self):
        snapshot = self.freeze("snapshot")
        output = self.root / "generated"
        args = ("generate", "--all", "--snapshot", snapshot, "--out", output)
        self.assertEqual(self.run_cli(*args), 0)
        self.assertEqual(self.run_cli(*args, "--check"), 0)
        (output / "stale.rs").write_text("obsolete")
        self.assertEqual(self.run_cli(*args, "--check"), 1)
        (output / "stale.rs").unlink()
        (output / "registry.rs").write_text("changed output")
        self.assertEqual(self.run_cli(*args, "--check"), 1)

    def test_partial_explicit_inputs_do_not_mix_with_snapshot(self):
        self.assertEqual(self.run_cli("generate", "--all", "--audit", self.audit,
                                     "--out", self.root / "unused"), 2)


if __name__ == "__main__":
    unittest.main()
