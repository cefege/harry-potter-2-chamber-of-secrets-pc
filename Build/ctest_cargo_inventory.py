#!/usr/bin/env python3
"""Inventory the Cargo builds behind the registered CTests.

Reads the resolved registrations (``ctest --show-only=json-v1``) and prints, per
test, what Cargo is asked to build: packages, features, profile/``--config``
flags, build-affecting environment, target selection and ``CARGO_TARGET_DIR``.
``--groups`` folds the tests into build configurations: tests whose
configuration key is equal compile exactly the same units, so they can share a
target directory and one up-front ``cargo test --no-run``.

The configuration key is everything that changes Cargo's fingerprint or unit
set: packages (feature unification follows them), features, ``--config`` /
``--profile`` / ``--release`` / ``--target``, RUSTFLAGS-style environment and
the toolchain. ``--locked``/``--offline``, test-name filters and arguments
after ``--`` do not count, and neither does the target selection: it only picks
which units are built, not how.

Only the standard library is used. Examples::

    ctest --preset macos-arm64 --show-only=json-v1 > ctest.json
    python3 -B Build/ctest_cargo_inventory.py --ctest-json ctest.json
    python3 -B Build/ctest_cargo_inventory.py --preset macos-arm64 --groups
    python3 -B Build/ctest_cargo_inventory.py --preset macos-arm64 --json
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from collections import defaultdict
from dataclasses import asdict, dataclass, field
from pathlib import PurePath

# Environment that reaches rustc/build scripts and therefore the fingerprint.
# HOME/TMPDIR/XDG_*/HP2_* data roots are runtime-only in this workspace (no
# build script or env!/option_env! reads them: re-check with
# `grep -rE 'option_env!|env!\(|rerun-if-env-changed' crates` when that changes).
BUILD_ENV = re.compile(
    r"^(RUSTFLAGS|CARGO_ENCODED_RUSTFLAGS|RUSTDOCFLAGS|CARGO_ENCODED_RUSTDOCFLAGS|"
    r"RUSTC|RUSTC_WRAPPER|RUSTC_WORKSPACE_WRAPPER|RUSTUP_TOOLCHAIN|CARGO_INCREMENTAL|"
    r"CARGO_BUILD_.*|CARGO_PROFILE_.*|CARGO_TARGET_(?!DIR$).*|CC|CXX|CFLAGS|CXXFLAGS|"
    r"LDFLAGS|SDKROOT|MACOSX_DEPLOYMENT_TARGET|HP2_PRODUCT_VERSION|PATH)$"
)
# Flags that never change what Cargo compiles.
NEUTRAL_FLAGS = {"--locked", "--offline", "--frozen", "--no-fail-fast", "-q", "--quiet",
                 "-v", "--verbose", "--keep-going"}
TARGET_FLAGS = {"--lib", "--bins", "--tests", "--examples", "--benches", "--all-targets", "--doc"}
TARGET_VALUE_FLAGS = {"--bin", "--test", "--example", "--bench"}
PACKAGE_VALUE_FLAGS = {"-p", "--package", "--exclude"}
CONFIG_VALUE_FLAGS = {"--config", "--profile", "--target", "-Z"}


@dataclass
class CargoTest:
    name: str
    labels: list[str]
    target_dir: str | None = None
    cargo: str | None = None
    subcommand: str | None = None
    manifest: str | None = None
    packages: list[str] = field(default_factory=list)
    features: list[str] = field(default_factory=list)
    config: list[str] = field(default_factory=list)
    build_env: list[str] = field(default_factory=list)
    targets: list[str] = field(default_factory=list)
    filters: list[str] = field(default_factory=list)
    harness_args: list[str] = field(default_factory=list)
    neutral: list[str] = field(default_factory=list)
    properties: dict = field(default_factory=dict)
    fixtures_required: list[str] = field(default_factory=list)
    fixtures_setup: list[str] = field(default_factory=list)

    def key(self) -> tuple:
        """Everything that changes the compiled units (not which are selected)."""
        features = sorted(f for spec in self.features for f in split_features(spec))
        return (self.cargo, self.subcommand, self.manifest, tuple(sorted(self.packages)),
                tuple(features), tuple(self.config), tuple(sorted(self.build_env)))


def split_features(spec: str) -> list[str]:
    if spec.startswith("--"):
        return [spec]
    return [f for f in re.split(r"[ ,]+", spec) if f]


def props(test: dict) -> dict:
    return {p["name"]: p["value"] for p in test.get("properties", [])}


def as_list(value) -> list[str]:
    if value is None:
        return []
    return value if isinstance(value, list) else [value]


def parse(test: dict) -> CargoTest | None:
    cmd = list(test.get("command") or [])
    p = props(test)
    info = CargoTest(test["name"], sorted(as_list(p.get("LABELS"))), properties={
        k: v for k, v in p.items() if k not in ("ENVIRONMENT", "LABELS", "WORKING_DIRECTORY")})
    info.fixtures_required = as_list(p.get("FIXTURES_REQUIRED"))
    info.fixtures_setup = as_list(p.get("FIXTURES_SETUP"))
    env: dict[str, str] = {}
    if len(cmd) > 3 and PurePath(cmd[0]).stem == "cmake" and cmd[1:3] == ["-E", "env"]:
        i = 3
        while i < len(cmd) and re.match(r"^[^-=][^=]*=", cmd[i]):
            name, _, value = cmd[i].partition("=")
            env[name] = value
            i += 1
        cmd = cmd[i:]
    if not cmd or PurePath(cmd[0]).stem != "cargo" or len(cmd) < 2:
        return None if not env.get("CARGO_TARGET_DIR") else info
    info.cargo = cmd[0]
    info.subcommand = cmd[1]
    info.target_dir = env.get("CARGO_TARGET_DIR")
    info.build_env = [f"{k}={v}" for k, v in env.items() if BUILD_ENV.match(k)]
    args = cmd[2:]
    i = 0
    while i < len(args):
        arg = args[i]
        if arg == "--":
            info.harness_args = args[i + 1:]
            break
        name, eq, value = arg.partition("=")
        takes_value = name in (TARGET_VALUE_FLAGS | PACKAGE_VALUE_FLAGS | CONFIG_VALUE_FLAGS
                               | {"--features", "-F", "--manifest-path", "-j", "--jobs",
                                  "--message-format", "--color"})
        if takes_value and not eq:
            if name.startswith("-p") and len(name) > 2:
                value = name[2:]
            else:
                i += 1
                value = args[i] if i < len(args) else ""
        if name.startswith("-p") and len(name) > 2 and name != "--package":
            info.packages.append(name[2:])
        elif name in PACKAGE_VALUE_FLAGS:
            info.packages.append(("!" if name == "--exclude" else "") + value)
        elif arg == "--workspace":
            info.packages.append("--workspace")
        elif name in ("--features", "-F"):
            info.features.append(value)
        elif arg in ("--all-features", "--no-default-features"):
            info.features.append(arg)
        elif name in CONFIG_VALUE_FLAGS:
            info.config.append(f"{name}={value}")
        elif arg == "--release":
            info.config.append(arg)
        elif name == "--manifest-path":
            info.manifest = value
        elif arg in TARGET_FLAGS:
            info.targets.append(arg)
        elif name in TARGET_VALUE_FLAGS:
            info.targets.append(f"{name}={value}")
        elif arg in NEUTRAL_FLAGS or name in ("-j", "--jobs", "--message-format", "--color"):
            info.neutral.append(arg)
        elif arg == "--no-run":
            info.neutral.append(arg)
        elif arg.startswith("-"):
            info.config.append(arg)  # unknown flag: assume it matters
        else:
            info.filters.append(arg)
        i += 1
    return info


def load(args) -> dict:
    if args.ctest_json:
        with open(args.ctest_json, encoding="utf-8") as handle:
            return json.load(handle)
    command = ["ctest", "--show-only=json-v1"]
    command += ["--preset", args.preset] if args.preset else ["--test-dir", args.test_dir]
    return json.loads(subprocess.run(command, check=True, capture_output=True, text=True).stdout)


def short(path: str | None, root: str | None) -> str:
    if not path:
        return "-"
    if root and path.startswith(root):
        return "<build>" + path[len(root):]
    return path


def describe_key(key: tuple) -> str:
    _cargo, sub, _manifest, packages, features, config, env = key
    parts = [sub or "?", ",".join(packages) or "(default members)"]
    parts.append("features=" + (",".join(features) or "default"))
    if config:
        parts.append(" ".join(config))
    if env:
        parts.append("env:" + " ".join(e.split("=", 1)[0] for e in env))
    return " ".join(parts)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--ctest-json", help="saved ctest --show-only=json-v1 output")
    source.add_argument("--preset", help="run ctest --preset NAME --show-only=json-v1")
    source.add_argument("--test-dir", help="run ctest --test-dir DIR --show-only=json-v1")
    parser.add_argument("--groups", action="store_true",
                        help="group by target directory and build configuration")
    parser.add_argument("--json", action="store_true", help="machine-readable per-test output")
    parser.add_argument("--build-root", help="abbreviate this prefix as <build>")
    args = parser.parse_args()

    data = load(args)
    tests = [t for t in (parse(test) for test in data["tests"]) if t is not None]
    root = args.build_root
    if root is None:
        dirs = [t.target_dir for t in tests if t.target_dir and "/Testing/HP2/" in t.target_dir]
        root = dirs[0].split("/Testing/HP2/")[0] if dirs else None

    if args.json:
        json.dump([asdict(t) | {"key": describe_key(t.key())} for t in tests], sys.stdout, indent=1)
        print()
        return 0

    if not args.groups:
        for t in tests:
            print(t.name)
            print(f"  target-dir: {short(t.target_dir, root)}")
            print(f"  build:      {describe_key(t.key())}")
            print(f"  targets:    {' '.join(t.targets) or '(default targets)'}"
                  f"  filters: {' '.join(t.filters) or '-'}")
            if t.fixtures_required or t.fixtures_setup:
                print(f"  fixtures:   setup={t.fixtures_setup} required={t.fixtures_required}")
        print(f"\n{len(tests)} Cargo-backed tests of {len(data['tests'])} registered")
        return 0

    # cargo_build_* fixtures (`cargo test --no-run`) are listed under their build.
    fixtures = {t.name for t in tests if "--no-run" in t.neutral}
    by_dir: dict[str, dict[tuple, list[CargoTest]]] = defaultdict(lambda: defaultdict(list))
    for t in tests:
        by_dir[t.target_dir or "-"][t.key()].append(t)
    distinct = set()
    members_total = 0
    for directory in sorted(by_dir, key=lambda d: (-sum(map(len, by_dir[d].values())), d)):
        configs = by_dir[directory]
        count = sum(1 for v in configs.values() for m in v if m.name not in fixtures)
        members_total += count
        print(f"{short(directory, root)}  ({count} tests, {len(configs)} configurations)")
        for key, group in sorted(configs.items(), key=lambda kv: -len(kv[1])):
            distinct.add(key)
            members = [m for m in group if m.name not in fixtures]
            targets = sorted({x for m in members for x in (m.targets or ["(default)"])})
            setup = sorted({f for m in members for f in m.fixtures_required if f in fixtures})
            print(f"  [{len(members):3d}] {describe_key(key)}")
            print(f"        targets: {' '.join(targets)}")
            if setup:
                print(f"        fixtures ({len(setup)}): {' '.join(setup)}")
    compiles = sum(len(c) for c in by_dir.values())
    print(f"\n{members_total} Cargo-backed tests and {len(fixtures)} cargo_build fixtures; "
          f"{len(by_dir)} target directories; {len(distinct)} distinct build configurations; "
          f"{compiles} (directory, configuration) builds")
    return 0


if __name__ == "__main__":
    sys.exit(main())
