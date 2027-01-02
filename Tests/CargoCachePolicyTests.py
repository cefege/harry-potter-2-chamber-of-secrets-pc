#!/usr/bin/env python3
"""Exercise the real CMake policy in isolated script-mode fixtures."""

import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
ARTIFACTS = Path(os.environ["HP2_ARTIFACT_DIR"]).resolve()
HELPER = ROOT / "Build/CMake/HP2CargoTestCache.cmake"


def quote(value):
    # Bracket arguments do not expand variables, escapes, or encoded flags.
    marker = "="
    while "]" + marker + "]" in value:
        marker += "="
    return "[" + marker + "[" + value + "]" + marker + "]"


class CargoCachePolicyTests(unittest.TestCase):
    def check_command(self, enabled, args, expected, repeat=False):
        work = ARTIFACTS / self.id().split(".")[-1] / "build tree with spaces"
        work.mkdir(parents=True, exist_ok=True)
        shared = (work / "Testing/HP2/CargoCache").as_posix()
        args = [a.replace("@CMAKE@", "${CMAKE_COMMAND}") for a in args]
        expected = [a.replace("@SHARED@", shared) for a in expected]

        def cmake_arg(arg):
            if arg == "${CMAKE_COMMAND}":
                return '"${CMAKE_COMMAND}"'
            return quote(arg)

        expected = [a.replace("@CMAKE@", "${CMAKE_COMMAND}") for a in expected]
        lines = [
            "cmake_minimum_required(VERSION 3.20)",
            f"set(HP2_SHARED_TEST_CARGO_CACHE {'ON' if enabled else 'OFF'} CACHE BOOL \"\")",
            f"include({quote(str(HELPER))})",
            "hp2_prepare_cargo_test_command(result " + " ".join(map(cmake_arg, args)) + ")",
        ]
        if repeat:
            lines += [
                "hp2_prepare_cargo_test_command(again ${result})",
                'if(NOT "${result}" STREQUAL "${again}")',
                '  message(FATAL_ERROR "second application changed command")',
                "endif()",
            ]
        lines += [
            "list(LENGTH result actual_length)",
            f"if(NOT actual_length EQUAL {len(expected)})",
            '  message(FATAL_ERROR "argument count: ${actual_length}; result=${result}")',
            "endif()",
        ]
        for index, arg in enumerate(expected):
            lines += [
                f"list(GET result {index} actual)",
                f"set(expected {cmake_arg(arg)})",
                'if(NOT "${actual}" STREQUAL "${expected}")',
                f'  message(FATAL_ERROR "argument {index}: <${{actual}}> != <${{expected}}>")',
                "endif()",
            ]
        fixture = work / "fixture.cmake"
        fixture.write_text("\n".join(lines) + "\n", encoding="utf-8")
        result = subprocess.run(["cmake", "-P", str(fixture)], cwd=work,
                                text=True, capture_output=True, check=False)
        (work / "cmake.log").write_text(result.stdout + result.stderr, encoding="utf-8")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def check_rustup_home(self, explicit, expected):
        work = ARTIFACTS / self.id().split(".")[-1]
        work.mkdir(parents=True, exist_ok=True)
        lines = [
            "cmake_minimum_required(VERSION 3.20)",
            f"include({quote(str(HELPER))})",
            'set(ENV{HOME} "/configured home")',
            'set(ENV{USERPROFILE} "C:/configured profile")',
            f"set(ENV{{RUSTUP_HOME}} {quote(explicit)})",
            "hp2_test_rustup_home(result)",
            # A later isolated test HOME must not change the resolved build input.
            'set(ENV{HOME} "/isolated test home")',
            f"set(expected {quote(expected)})",
            'if(NOT "${result}" STREQUAL "${expected}")',
            '  message(FATAL_ERROR "toolchain home: <${result}> != <${expected}>")',
            "endif()",
        ]
        fixture = work / "fixture.cmake"
        fixture.write_text("\n".join(lines) + "\n", encoding="utf-8")
        result = subprocess.run(["cmake", "-P", str(fixture)], cwd=work,
                                text=True, capture_output=True, check=False)
        (work / "cmake.log").write_text(result.stdout + result.stderr, encoding="utf-8")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def plan(self, commands, logical="/logical dir"):
        """Run hp2_plan_cargo_prebuild on each command; return (key, command, targets, physical)."""
        work = ARTIFACTS / self.id().split(".")[-1]
        work.mkdir(parents=True, exist_ok=True)
        output = work / "plans.txt"
        lines = [
            "cmake_minimum_required(VERSION 3.20)",
            f"include({quote(str(HELPER))})",
            'set(HP2_CARGO_EXECUTABLE "/cargo path/cargo")',
            f"file(WRITE {quote(output.as_posix())} \"\")",
        ]
        for command in commands:
            args = " ".join('"${CMAKE_COMMAND}"' if a == "@CMAKE@" else quote(a) for a in command)
            lines += [
                f"hp2_plan_cargo_prebuild(p {quote(logical)} {args})",
                'list(JOIN p_COMMAND "|" p_COMMAND)',
                'list(JOIN p_TARGETS "|" p_TARGETS)',
                f'file(APPEND {quote(output.as_posix())} '
                '"${p_KEY}\\t${p_COMMAND}\\t${p_TARGETS}\\t${p_PHYSICAL}\\n")',
            ]
        fixture = work / "plan.cmake"
        fixture.write_text("\n".join(lines) + "\n", encoding="utf-8")
        result = subprocess.run(["cmake", "-P", str(fixture)], cwd=work,
                                text=True, capture_output=True, check=False)
        (work / "cmake.log").write_text(result.stdout + result.stderr, encoding="utf-8")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        plans = []
        for line in output.read_text(encoding="utf-8").splitlines():
            key, command, targets, physical = line.split("\t")
            plans.append((key, [a for a in command.split("|") if a],
                          [a for a in targets.split("|") if a], physical))
        self.assertEqual(len(plans), len(commands))
        return plans

    def test_prebuild_drops_filters_and_keeps_build_flags(self):
        env = ["@CMAKE@", "-E", "env", "CARGO_HOME=/home", "CARGO_TARGET_DIR=/shared cache",
               "HP2_CORE_DATA_ROOT=/data"]
        first = env + ["/cargo path/cargo", "test", "--locked", "--offline",
                       "--manifest-path=/src/Cargo.toml", "--package=hp2-engine",
                       "--features=b,a", "--config=profile.test.opt-level=1", "--lib",
                       "some::filter", "--", "--exact", "--ignored"]
        # Same build: other filter and harness flags, reordered features, split values.
        second = env[:-1] + ["/cargo path/cargo", "test", "--offline", "-p", "hp2-engine",
                             "--manifest-path=/src/Cargo.toml", "--features", "a",
                             "--features=b", "--config", "profile.test.opt-level=1",
                             "--lib", "other::filter", "--", "--test-threads=1"]
        (key1, command, targets, physical), (key2, _, _, _) = self.plan([first, second])
        self.assertTrue(key1.startswith("logical_dir_hp2_engine_"), key1)
        self.assertEqual(key1, key2)
        self.assertEqual(targets, ["--lib"])
        self.assertEqual(physical, "/shared cache")
        self.assertEqual(Path(command[0]).stem, "cmake")
        self.assertEqual(command[1:], ["-E", "env",
                                   "CARGO_HOME=/home", "CARGO_TARGET_DIR=/logical dir",
                                   "/cargo path/cargo", "test", "--no-run", "--locked", "--offline",
                                   "--manifest-path=/src/Cargo.toml", "--package=hp2-engine",
                                   "--features=b,a", "--config=profile.test.opt-level=1"])

    def test_prebuild_keys_separate_different_builds(self):
        base = ["@CMAKE@", "-E", "env", "CARGO_TARGET_DIR=/d", "/cargo path/cargo", "test",
                "--package=hp2-core", "--lib", "filter"]
        variants = [
            base,
            base[:6] + ["--features=x"] + base[6:],
            base[:6] + ["--config=profile.test.opt-level=1"] + base[6:],
            base[:4] + ["CARGO_ENCODED_RUSTFLAGS=-Cfoo"] + base[4:],
            base[:7] + ["--test=other"],
            base[:7],  # no target selection: every default target
        ]
        plans = self.plan(variants)
        keys = [p[0] for p in plans]
        self.assertTrue(all(keys), keys)
        self.assertEqual(len(set(keys)), len(keys), keys)
        self.assertEqual(plans[-1][2], ["<default>"])

    def test_prebuild_skips_unplannable_commands(self):
        plans = self.plan([
            ["@CMAKE@", "-E", "env", "CARGO_TARGET_DIR=/d", "python", "script.py"],
            ["@CMAKE@", "-E", "env", "HOME=/h", "/cargo path/cargo", "test", "--package=a"],
            ["@CMAKE@", "-E", "env", "CARGO_TARGET_DIR=/d", "/cargo path/cargo", "build", "--package=a"],
            ["@CMAKE@", "-E", "env", "CARGO_TARGET_DIR=/d", "/cargo path/cargo", "test",
             "--package=a", "--target-dir=/elsewhere"],
            ["@CMAKE@", "-E", "env", "CARGO_TARGET_DIR=/d", "/cargo path/cargo", "test", "--workspace"],
        ])
        self.assertEqual([p[0] for p in plans], [""] * 5)

    def test_workflows_seed_file_api_before_first_configure(self):
        cases = [
            ("ci.yml", {"macos-arm64", "linux-x64", "linux-arm64", "windows-x64", "windows-arm64"}),
            ("release.yml", {"macos-arm64", "windows-x64", "windows-arm64"}),
        ]
        work_root = ARTIFACTS / self.id().split(".")[-1]
        work_root.mkdir(parents=True, exist_ok=True)
        bash = "bash"
        if os.name == "nt":
            git_exec_path = subprocess.check_output(["git", "--exec-path"], text=True).strip()
            bash = str(Path(git_exec_path).parents[2] / "bin/bash.exe")
        for workflow, expected_presets in cases:
            text = (ROOT / ".github/workflows" / workflow).read_text(encoding="utf-8")
            blocks = re.findall(
                r"(?m)^      - name: Configure\n        run: \|\n((?:          [^\n]*\n)+)",
                text,
            )
            seen = set()
            for block in blocks:
                lines = [line[10:] for line in block.splitlines()]
                commands = [line for line in lines if line.startswith("cmake --preset ")]
                self.assertEqual(len(commands), 2, block)
                self.assertEqual(commands[0], commands[1], block)
                command = commands[0]
                preset = shlex.split(command)[2]
                self.assertNotIn(preset, seen)
                seen.add(preset)
                query = f"out/{preset}/.cmake/api/v1/query"
                seed = f'touch "{query}/codemodel-v2"'
                self.assertIn(seed, lines)
                self.assertLess(lines.index(seed), lines.index(command))
                work = Path(tempfile.mkdtemp(prefix=f"{workflow}-{preset}-", dir=work_root))
                source = work / "source"
                source.mkdir()
                # Include the real policy: its in-configure query write alone is too late.
                fixture = [
                    "cmake_minimum_required(VERSION 3.20)",
                    "project(FileApiFirstConfigure NONE)",
                    f"include({quote(str(ROOT / 'Build/CMake/HP2NativeFree.cmake'))})",
                ]
                (source / "CMakeLists.txt").write_text("\n".join(fixture) + "\n", encoding="utf-8")
                replacement = f"cmake -G Ninja -S source -B out/{preset}"
                script_lines = []
                configured = 0
                for line in lines:
                    if line == command:
                        configured += 1
                        script_lines.append(replacement)
                        if configured == 1:
                            script_lines.append(f'cp out/{preset}/.cmake/api/v1/reply/index-*.json first-index.json')
                    else:
                        script_lines.append(line)
                script = "\n".join(script_lines)
                (work / "configure.sh").write_text(script + "\n", encoding="utf-8")
                result = subprocess.run([bash, "-euo", "pipefail", "-c", script],
                                        cwd=work, text=True, capture_output=True, check=False)
                (work / "configure.log").write_text(result.stdout + result.stderr, encoding="utf-8")
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                reply = work / f"out/{preset}/.cmake/api/v1/reply"
                indices = list(reply.glob("index-*.json"))
                self.assertEqual(len(indices), 1, f"missing first-configure File API index: {work}")
                index = json.loads((work / "first-index.json").read_text(encoding="utf-8"))
                model = index["reply"]["codemodel-v2"]
                self.assertEqual(model["kind"], "codemodel")
                self.assertEqual(model["version"]["major"], 2)
                self.assertTrue((reply / model["jsonFile"]).is_file())
            self.assertEqual(seen, expected_presets, workflow)

    def check_generated_header_snapshot(self, scenario):
        root = ARTIFACTS / "ci-generated-headers"
        root.mkdir(parents=True, exist_ok=True)
        work = Path(tempfile.mkdtemp(prefix="lifecycle-", dir=root))
        source = work / "source"
        build = source / "out/synthetic"
        archive = build / "_deps/hp2_libarchive-src"
        for directory in (source / "Build/CMake", archive / "build/cmake", archive / "libarchive"):
            directory.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / "Build/CMake/HP2NativeFree.cmake", source / "Build/CMake/HP2NativeFree.cmake")
        shutil.copy2(ROOT / "Build/refresh_native_provenance.py", source / "Build/refresh_native_provenance.py")
        shutil.copy2(ROOT / "Build/native-free-allowlist.json", source / "Build/native-free-allowlist.json")
        (source / "CMakePresets.json").write_text(json.dumps({
            "version": 3,
            "configurePresets": [{"name": "synthetic", "generator": "Ninja",
                                  "environment": {"HP2_PRESET_TEST": "initial"},
                                  "binaryDir": "${sourceDir}/out/synthetic",
                                  "cacheVariables": {"CMAKE_BUILD_TYPE": "Debug",
                                                     "HP2_TEST_SECRET": "sentinel-secret-never-in-report"}}],
        }), encoding="utf-8")
        template = archive / "build/cmake/config.h.in"
        template.write_text("#define GENERATED_FIXTURE 1\n", encoding="utf-8")
        (archive / "CMakeLists.txt").write_text(
            'add_subdirectory(libarchive)\n'
            'file(GENERATE OUTPUT "${CMAKE_CURRENT_BINARY_DIR}/config.h" '
            'INPUT "${CMAKE_CURRENT_SOURCE_DIR}/build/cmake/config.h.in")\n', encoding="utf-8")
        (archive / "libarchive/CMakeLists.txt").write_text(
            'add_custom_target(archive_static ALL COMMAND "${CMAKE_COMMAND}" -E echo archive VERBATIM)\n',
            encoding="utf-8")
        (source / "CMakeLists.txt").write_text(
            'cmake_minimum_required(VERSION 3.20)\n'
            'project(GeneratedHeaderLifecycle LANGUAGES NONE)\n'
            'add_custom_target(graph_probe ALL COMMAND "${CMAKE_COMMAND}" -E echo "$ENV{HP2_GRAPH_VALUE}" VERBATIM)\n'
            'include("${CMAKE_SOURCE_DIR}/Build/CMake/HP2NativeFree.cmake")\n'
            'add_subdirectory("${CMAKE_BINARY_DIR}/_deps/hp2_libarchive-src" "${CMAKE_BINARY_DIR}/_deps/hp2_libarchive-build")\n'
            '_hp2_native_free_generated_headers(headers)\n'
            'file(WRITE "${CMAKE_BINARY_DIR}/hp2-native-free-manifest.json" "[${headers}]")\n',
            encoding="utf-8",
        )

        artifact_dir = work / "helper-artifacts"
        artifact_dir.mkdir()
        env = {**os.environ, "HP2_ARTIFACT_DIR": str(artifact_dir), "HP2_GRAPH_VALUE": "initial"}
        helper = [sys.executable, "-B", str(source / "Build/refresh_native_provenance.py"),
                  "--preset", "synthetic", "--build-dir", "out/synthetic"]

        def run(name, command):
            result = subprocess.run(command, cwd=source, env=env, text=True, capture_output=True, check=False)
            (work / f"{name}.log").write_text(result.stdout + result.stderr, encoding="utf-8")
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

        configure = ["cmake", "--preset", "synthetic"]
        run("initial-configure", configure)
        snapshot = build / "hp2-native-free-manifest.json"
        self.assertEqual(json.loads(snapshot.read_text(encoding="utf-8")), [])
        header_path = "_deps/hp2_libarchive-build/config.h"
        paths = {header_path: "archive_static"}
        self.assertTrue((build / header_path).is_file(), "archive output is generated after configure")
        if scenario == "prefix_symlink":
            policy_path = source / "Build/native-free-allowlist.json"
            policy = json.loads(policy_path.read_text(encoding="utf-8"))
            policy["generated_native_headers"].append({"path_prefix": "synthetic-includes"})
            policy_path.write_text(json.dumps(policy), encoding="utf-8")
        run("record-build-state", helper + ["--record-build-state"])
        self.assertTrue((artifact_dir / "native-build-state.json").is_file())
        run("build", ["cmake", "--build", str(build)])
        before = {path: (build / path).read_bytes() for path in paths}
        cache_before = (build / "CMakeCache.txt").read_bytes()
        commands_before = subprocess.run(["ninja", "-C", str(build), "-t", "commands"],
                                         check=True, capture_output=True).stdout
        if scenario == "regenerate":
            template.write_text("#define GENERATED_FIXTURE 2\n", encoding="utf-8")
        elif scenario == "cache":
            presets = source / "CMakePresets.json"
            config = json.loads(presets.read_text(encoding="utf-8"))
            config["configurePresets"][0]["cacheVariables"]["CMAKE_BUILD_TYPE"] = "Release"
            presets.write_text(json.dumps(config), encoding="utf-8")
        elif scenario == "preset_environment":
            presets = source / "CMakePresets.json"
            config = json.loads(presets.read_text(encoding="utf-8"))
            config["configurePresets"][0]["environment"]["HP2_PRESET_TEST"] = "changed"
            presets.write_text(json.dumps(config), encoding="utf-8")
        elif scenario == "ninja_environment":
            env["HP2_GRAPH_VALUE"] = "changed"
        elif scenario == "missing_state":
            (artifact_dir / "native-build-state.json").unlink()
        elif scenario == "header_symlink":
            header = build / header_path
            first = build / "identical-first.h"
            second = build / "identical-second.h"
            first.write_bytes(header.read_bytes())
            second.write_bytes(header.read_bytes())
            header.unlink()
            header.symlink_to(first)
            self.assertEqual(header.read_bytes(), before[next(iter(paths))])
            header.unlink()
            header.symlink_to(second)
            self.assertEqual(header.read_bytes(), before[next(iter(paths))])
        elif scenario == "prefix_symlink":
            prefix = build / "synthetic-includes"
            prefix.parent.mkdir(parents=True, exist_ok=True)
            first = build / "prefix-first"
            second = build / "prefix-second"
            for directory in (first, second):
                directory.mkdir()
                (directory / "same.h").write_bytes(b"identical header bytes\n")
            prefix.symlink_to(first, target_is_directory=True)
            original = (prefix / "same.h").read_bytes()
            prefix.unlink()
            prefix.symlink_to(second, target_is_directory=True)
            self.assertEqual((prefix / "same.h").read_bytes(), original)
        existing_evidence = set(artifact_dir.glob("refresh-native-provenance-*"))
        result = subprocess.run(helper, cwd=source, env=env, text=True, capture_output=True, check=False)
        (work / "refresh.log").write_text(result.stdout + result.stderr, encoding="utf-8")
        evidence = list(set(artifact_dir.glob("refresh-native-provenance-*")) - existing_evidence)
        self.assertEqual(len(evidence), 1, result.stdout + result.stderr)
        report_text = (evidence[0] / "report.json").read_text(encoding="utf-8")
        self.assertNotIn("sentinel-secret-never-in-report", report_text)
        report = json.loads(report_text)
        if scenario in ("cache", "preset_environment", "ninja_environment", "missing_state", "header_symlink", "prefix_symlink"):
            self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertFalse(report["ok"])
            diagnostic = report["error"].lower()
            expected = {"cache": ("cache", "preset"), "preset_environment": ("preset",),
                        "ninja_environment": ("ninja",), "missing_state": ("state",),
                        "header_symlink": ("symlink",), "prefix_symlink": ("symlink",)}
            self.assertTrue(any(word in diagnostic for word in expected[scenario]), diagnostic)
            if scenario in ("cache", "preset_environment", "ninja_environment"):
                for path, data in before.items():
                    self.assertEqual((build / path).read_bytes(), data, path)
            if scenario in ("preset_environment", "ninja_environment"):
                self.assertEqual((build / "CMakeCache.txt").read_bytes(), cache_before)
            if scenario == "ninja_environment":
                commands_after = subprocess.run(["ninja", "-C", str(build), "-t", "commands"],
                                                check=True, capture_output=True).stdout
                self.assertNotEqual(commands_before, commands_after)
            return
        old_hashes = json.loads((evidence[0] / "before.json").read_text(encoding="utf-8"))
        new_hashes = json.loads((evidence[0] / "after.json").read_text(encoding="utf-8"))
        self.assertEqual(report["configure_status"], 0, result.stdout + result.stderr)
        self.assertTrue((evidence[0] / "manifest-before.json").is_file())
        self.assertTrue((evidence[0] / "manifest-after.json").is_file())
        self.assertEqual(set(old_hashes), set(paths))
        if scenario == "regenerate":
            changed_path = header_path
            self.assertNotEqual(result.returncode, 0, "changed generated header must be rejected")
            self.assertFalse(report["ok"])
            self.assertEqual(report["changed"], [changed_path])
            self.assertEqual(report["added"], [])
            self.assertEqual(report["removed"], [])
            self.assertIn("generated headers changed", report["error"])
            self.assertNotEqual(old_hashes[changed_path], new_hashes[changed_path])
            self.assertNotEqual((build / changed_path).read_bytes(), before[changed_path])
            return
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue(report["ok"])
        self.assertEqual(old_hashes, new_hashes)
        records = json.loads(snapshot.read_text(encoding="utf-8"))
        self.assertEqual(len(records), len(paths))
        self.assertEqual({record["path"] for record in records}, set(paths))
        for record in records:
            path = record["path"]
            self.assertEqual(record["target"], paths[path])
            self.assertEqual((build / path).read_bytes(), before[path], path)
            self.assertEqual(record["sha256"], hashlib.sha256(before[path]).hexdigest())
            for source_key, hash_key in (("template_path", "template_sha256"),
                                         ("cmake_source", "cmake_sha256"),
                                         ("input_source", "input_sha256")):
                self.assertEqual(record[hash_key], hashlib.sha256(Path(record[source_key]).read_bytes()).hexdigest())

    def test_two_pass_preparation_stabilizes_archive_and_cache(self):
        root = ARTIFACTS / "ci-generated-headers"
        root.mkdir(parents=True, exist_ok=True)
        work = Path(tempfile.mkdtemp(prefix="two-pass-", dir=root))
        source = work / "source"
        build = source / "out/synthetic"
        archive = build / "_deps/hp2_libarchive-src"
        sdl = build / "_deps/hp2_sdl2-src"
        for directory in (source / "Build/CMake", archive / "build/cmake", archive / "libarchive", sdl):
            directory.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / "Build/CMake/HP2NativeFree.cmake", source / "Build/CMake/HP2NativeFree.cmake")
        shutil.copy2(ROOT / "Build/refresh_native_provenance.py", source / "Build/refresh_native_provenance.py")
        shutil.copy2(ROOT / "Build/native-free-allowlist.json", source / "Build/native-free-allowlist.json")
        (source / "CMakePresets.json").write_text(json.dumps({
            "version": 3,
            "configurePresets": [{"name": "synthetic", "generator": "Ninja",
                                  "binaryDir": "${sourceDir}/out/synthetic"}],
        }), encoding="utf-8")
        template = archive / "build/cmake/config.h.in"
        template.write_text("#cmakedefine HAVE_ICONV_H 1\n", encoding="utf-8")
        (archive / "CMakeLists.txt").write_text(
            'set(ENABLE_ICONV OFF CACHE BOOL "")\n'
            'if(ENABLE_ICONV)\n  set(HAVE_ICONV_H 1 CACHE INTERNAL "archive probe")\nendif()\n'
            'configure_file("${CMAKE_CURRENT_SOURCE_DIR}/build/cmake/config.h.in" "${CMAKE_CURRENT_BINARY_DIR}/config.h")\n'
            'add_subdirectory(libarchive)\n', encoding="utf-8")
        (archive / "libarchive/CMakeLists.txt").write_text(
            'add_custom_target(archive_static ALL COMMAND "${CMAKE_COMMAND}" -E echo archive VERBATIM)\n', encoding="utf-8")
        (sdl / "CMakeLists.txt").write_text('set(HAVE_ICONV_H 1 CACHE INTERNAL "SDL probe")\n', encoding="utf-8")
        (source / "CMakeLists.txt").write_text(
            'cmake_minimum_required(VERSION 3.20)\n'
            'project(TwoPassLifecycle LANGUAGES NONE)\n'
            'if(DEFINED CACHE{Rust_TOOLCHAIN})\n'
            '  set(Rust_TOOLCHAIN stable CACHE STRING "toolchain" FORCE)\n'
            'else()\n  set(Rust_TOOLCHAIN stable CACHE PATH "toolchain")\nendif()\n'
            'include("${CMAKE_SOURCE_DIR}/Build/CMake/HP2NativeFree.cmake")\n'
            'add_subdirectory("${CMAKE_BINARY_DIR}/_deps/hp2_libarchive-src" "${CMAKE_BINARY_DIR}/_deps/hp2_libarchive-build")\n'
            'add_subdirectory("${CMAKE_BINARY_DIR}/_deps/hp2_sdl2-src" "${CMAKE_BINARY_DIR}/_deps/hp2_sdl2-build")\n'
            '_hp2_native_free_generated_headers(headers)\n'
            'file(WRITE "${CMAKE_BINARY_DIR}/hp2-native-free-manifest.json" "[${headers}]")\n', encoding="utf-8")
        artifact_dir = work / "helper-artifacts"
        artifact_dir.mkdir()
        env = {**os.environ, "HP2_ARTIFACT_DIR": str(artifact_dir)}
        helper = [sys.executable, "-B", str(source / "Build/refresh_native_provenance.py"),
                  "--preset", "synthetic", "--build-dir", "out/synthetic"]

        def run(name, command, success=True):
            result = subprocess.run(command, cwd=source, env=env, text=True, capture_output=True, check=False)
            (work / f"{name}.log").write_text(result.stdout + result.stderr, encoding="utf-8")
            if success:
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            else:
                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
            return result

        configure = ["cmake", "--preset", "synthetic"]
        header = build / "_deps/hp2_libarchive-build/config.h"
        cache = build / "CMakeCache.txt"
        state = artifact_dir / "native-build-state.json"
        run("configure-first", configure)
        first_header = header.read_bytes()
        first_cache = cache.read_bytes()
        first_manifest = json.loads((build / "hp2-native-free-manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(len(first_manifest), 1)
        self.assertEqual(first_manifest[0]["path"], "_deps/hp2_libarchive-build/config.h")
        self.assertEqual(first_manifest[0]["sha256"], hashlib.sha256(first_header).hexdigest())
        self.assertIn(b"/* #undef HAVE_ICONV_H */", first_header)
        self.assertIn(b"HAVE_ICONV_H:INTERNAL=1", first_cache)
        self.assertIn(b"Rust_TOOLCHAIN:PATH=stable", first_cache)
        self.assertFalse(state.exists())
        run("configure-second", configure)
        prepared_header = header.read_bytes()
        prepared_cache = cache.read_bytes()
        self.assertIn(b"#define HAVE_ICONV_H 1", prepared_header)
        self.assertIn(b"Rust_TOOLCHAIN:STRING=stable", prepared_cache)
        self.assertNotEqual(first_header, prepared_header)
        self.assertNotEqual(first_cache, prepared_cache)
        manifest = json.loads((build / "hp2-native-free-manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(len(manifest), 1)
        self.assertEqual(manifest[0]["path"], "_deps/hp2_libarchive-build/config.h")
        self.assertEqual(manifest[0]["sha256"], hashlib.sha256(prepared_header).hexdigest())
        self.assertNotEqual(first_manifest[0]["sha256"], manifest[0]["sha256"])
        self.assertFalse(state.exists())
        run("record-prepared-state", helper + ["--record-build-state"])
        self.assertTrue(state.is_file())
        run("build", ["cmake", "--build", str(build)])
        self.assertEqual(header.read_bytes(), prepared_header)
        self.assertEqual(cache.read_bytes(), prepared_cache)
        run("refresh-third-configure", helper)
        self.assertEqual(header.read_bytes(), prepared_header)
        self.assertEqual(cache.read_bytes(), prepared_cache)
        template.write_text("#cmakedefine HAVE_ICONV_H 1\n#define POSTBUILD_DRIFT 1\n", encoding="utf-8")
        before_evidence = set(artifact_dir.glob("refresh-native-provenance-*"))
        run("refresh-reject-drift", helper, success=False)
        evidence = set(artifact_dir.glob("refresh-native-provenance-*")) - before_evidence
        self.assertEqual(len(evidence), 1)
        report = json.loads((evidence.pop() / "report.json").read_text(encoding="utf-8"))
        self.assertFalse(report["ok"])
        self.assertEqual(report["changed"], ["_deps/hp2_libarchive-build/config.h"])
        self.assertIn("generated headers changed", report["error"])

    def test_generated_header_snapshot_after_build_and_refresh(self):
        self.check_generated_header_snapshot("unchanged")

    def test_generated_header_refresh_rejects_regeneration(self):
        self.check_generated_header_snapshot("regenerate")

    def test_generated_header_refresh_rejects_cache_change(self):
        self.check_generated_header_snapshot("cache")

    def test_refresh_rejects_prebuild_preset_environment_change(self):
        self.check_generated_header_snapshot("preset_environment")

    def test_refresh_rejects_ninja_command_graph_environment_change(self):
        self.check_generated_header_snapshot("ninja_environment")

    def test_refresh_requires_recorded_build_state(self):
        self.check_generated_header_snapshot("missing_state")

    def test_generated_header_refresh_rejects_header_symlink_retarget(self):
        self.check_generated_header_snapshot("header_symlink")

    def test_generated_header_refresh_rejects_prefix_symlink_retarget(self):
        self.check_generated_header_snapshot("prefix_symlink")

    def test_workflows_refresh_after_build_before_tests_or_packaging(self):
        cases = [
            ("ci.yml", "build", "macos-arm64", "test"),
            ("ci.yml", "linux-x64", "linux-x64", "test"),
            ("ci.yml", "linux-arm64", "linux-arm64", "test"),
            ("release.yml", "publish", "macos-arm64", "package"),
        ]
        for workflow, job, preset, destination in cases:
            with self.subTest(workflow=workflow, job=job):
                text = (ROOT / ".github/workflows" / workflow).read_text(encoding="utf-8")
                match = re.search(rf"(?ms)^  {re.escape(job)}:\n(.*?)(?=^  [A-Za-z0-9_-]+:\n|\Z)", text)
                self.assertIsNotNone(match, f"missing {job} job in {workflow}")
                block = match.group(1)
                build = re.search(rf"(?m)^\s*(?:run:\s*)?cmake --build --preset {re.escape(preset)}(?:\s|$)", block)
                self.assertIsNotNone(build, f"missing {preset} build")
                record = re.search(rf"(?m)^\s*(?:run:\s*)?python3 -B Build/refresh_native_provenance\.py (?=[^\n]*--record-build-state)(?=[^\n]*--preset {re.escape(preset)}(?:\s|$))(?=[^\n]*--build-dir out/{re.escape(preset)}(?:\s|$))[^\n]*", block)
                self.assertIsNotNone(record, f"missing pre-build {preset} state recording")
                configures = list(re.finditer(rf"(?m)^[ \t]*(?:run:[ \t]*)?cmake --preset {re.escape(preset)}(?:[ \t]|$)[^\n]*", block))
                self.assertEqual(len(configures), 2, f"{preset} needs 2 preparation configures")
                self.assertEqual(configures[0].group().strip(), configures[1].group().strip())
                self.assertLess(configures[1].end(), record.start(), f"{preset} recorded before preparation")
                self.assertLess(record.start(), build.start(), f"{preset} state recorded after build")
                refresh = re.search(rf"(?m)^\s*(?:run:\s*)?python3 -B Build/refresh_native_provenance\.py --preset {re.escape(preset)} --build-dir out/{re.escape(preset)}(?:\s|$)", block[build.end():])
                self.assertIsNotNone(refresh, f"missing guarded post-build {preset} refresh")
                refresh_start = build.end() + refresh.start()
                if destination == "test":
                    end = re.search(rf"(?m)^\s*(?:run:\s*)?(?:xvfb-run -a )?ctest --preset {re.escape(preset)}[^\n]*-L data-none", block)
                else:
                    end = re.search(r"(?m)^\s*(?:run:\s*)?cmake --build out/macos-arm64 --target hp2_macos_dmg(?:\s|$)", block)
                self.assertIsNotNone(end, f"missing {destination} for {preset}")
                self.assertLess(refresh_start, end.start(), f"{preset} refresh follows {destination}")

    def test_explicit_rustup_home(self):
        self.check_rustup_home("/toolchain path", "/toolchain path")

    def test_default_rustup_home(self):
        home = "C:/configured profile" if os.name == "nt" else "/configured home"
        self.check_rustup_home("", f"{home}/.rustup")

    def test_off_equivalence(self):
        args = ["@CMAKE@", "-E", "env", "CARGO_TARGET_DIR=/old cache", "cargo", "test"]
        self.check_command(False, args, args)

    def test_on_environment_and_paths_flags(self):
        args = ["@CMAKE@", "-E", "env", "HOME=/isolated home",
                "CARGO_ENCODED_RUSTFLAGS=-C\x1ftarget-cpu=native\x1f--cfg=hello world",
                "CARGO_TARGET_DIR=/old cache", "TMPDIR=/tmp/test dir",
                "/cargo path/cargo", "test", "--features=one,two"]
        expected = args.copy()
        expected[5] = "CARGO_TARGET_DIR=@SHARED@"
        self.check_command(True, args, expected)

    def test_no_rewrite_after_executable(self):
        args = ["@CMAKE@", "-E", "env", "A=B", "cargo", "CARGO_TARGET_DIR=/argument"]
        self.check_command(True, args, args)

    def test_other_command(self):
        args = ["not-cmake", "-E", "env", "CARGO_TARGET_DIR=/old", "cargo"]
        self.check_command(True, args, args)

    def test_without_cargo_env(self):
        args = ["@CMAKE@", "-E", "env", "HOME=/isolated", "cargo", "test"]
        self.check_command(True, args, args)

    def test_idempotence(self):
        args = ["@CMAKE@", "-E", "env", "CARGO_TARGET_DIR=/old", "cargo", "test"]
        expected = args.copy()
        expected[3] = "CARGO_TARGET_DIR=@SHARED@"
        self.check_command(True, args, expected, repeat=True)

    def test_non_shell_environment_name(self):
        args = ["@CMAKE@", "-E", "env", "name-with-dash=value",
                "CARGO_TARGET_DIR=/old", "cargo"]
        expected = args.copy()
        expected[4] = "CARGO_TARGET_DIR=@SHARED@"
        self.check_command(True, args, expected)

    def test_missing_executable(self):
        args = ["@CMAKE@", "-E", "env", "CARGO_TARGET_DIR=/old"]
        self.check_command(True, args, args)

    def test_semicolon_argument(self):
        args = ["@CMAKE@", "-E", "env", "CARGO_TARGET_DIR=/old", "cargo", "a;b"]
        expected = args.copy()
        expected[3] = "CARGO_TARGET_DIR=@SHARED@"
        self.check_command(True, args, expected)


if __name__ == "__main__":
    unittest.main(verbosity=2)
