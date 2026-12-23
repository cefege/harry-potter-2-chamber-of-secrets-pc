#!/usr/bin/env python3
"""Authored gameplay ownership and frozen descriptor contracts."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import tempfile
import unittest

REPO = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("script_aot", REPO / "Build/script_aot.py")
aot = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(aot)
IDENTITY = "HGame.HChar.HandleSpellFlipendo"


class GameplayOwnershipContracts(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.model = aot.load(argparse.Namespace(audit=None, layouts=None, registry=None,
                                                 snapshot=aot.DEFAULT_SNAPSHOT))

    def manifest(self, data):
        with tempfile.TemporaryDirectory(dir=os.environ.get("HP2_ARTIFACT_DIR")) as directory:
            path = Path(directory) / "ownership.json"
            path.write_text(json.dumps(data))
            return aot.load_gameplay_ownership(path, self.model)

    def test_manifest_validates_model_and_duplicates(self):
        self.assertEqual(self.manifest({"schema_version": 1, "functions": [IDENTITY]}),
                         {IDENTITY.lower()})
        state = next(u["identity"] for u in self.model.units if u["kind"] == "state")
        for value in (
            {"schema_version": 2, "functions": [IDENTITY]},
            {"schema_version": 1, "functions": [IDENTITY, IDENTITY.lower()]},
            {"schema_version": 1, "functions": ["HGame.HChar.Missing"]},
            {"schema_version": 1, "functions": [state]},
            {"schema_version": 1, "functions": [IDENTITY], "extra": True},
        ):
            with self.subTest(value=value), self.assertRaises(ValueError):
                self.manifest(value)



if __name__ == "__main__":
    unittest.main()
