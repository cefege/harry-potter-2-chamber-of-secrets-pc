#!/usr/bin/env python3
"""Contracts for the harness process owner (Build/hp2_proc.py) on every host.

Three layers:

* Real child processes through ``popen_group``/``killpg``/``release_group``.
  These run on every host; on Windows they exercise the real Job Object
  backend.
* The Windows policy (creation flags, job placement before resume, SIGTERM and
  SIGKILL mapping, reaping, evidence) and the ctypes layer, driven through
  fake kernel32/user32 objects so macOS and Linux CI cover them. These prove
  the harness's decisions and argument plumbing, NOT Windows behaviour.
* Windows-only real Job Object checks (skipped elsewhere).

Also covers the Windows branches of game_test/InputScriptSmoke/smoke_maps/
perf_baseline/retail_flow_smoke/verify_playable that only run on Windows.
"""

from __future__ import annotations

import contextlib
import ctypes
import io
import json
import os
from pathlib import Path, PurePosixPath, PureWindowsPath
import runpy
import struct
import subprocess
import sys
import tempfile
import time
import types
import unittest
from unittest.mock import patch

REPOSITORY_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPOSITORY_ROOT / "Build"))
sys.path.insert(0, str(REPOSITORY_ROOT / "Tests"))
import hp2_proc  # noqa: E402
import game_test  # noqa: E402
import InputScriptSmoke  # noqa: E402
import perf_baseline  # noqa: E402
import smoke_maps  # noqa: E402

ON_WINDOWS = sys.platform == "win32"
SPAWN_TREE = (
    "import pathlib, subprocess, sys, time; "
    "worker = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)']); "
    "pathlib.Path(sys.argv[1]).write_text(str(worker.pid)); "
    "time.sleep(60)"
)


def _pid_alive(pid: int) -> bool:
    if ON_WINDOWS:
        return hp2_proc._win32().process_alive(pid)
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


def _wait_until(predicate, seconds: float = 10.0) -> bool:
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(0.05)
    return predicate()


def _group_alive(process_group: int) -> bool:
    try:
        hp2_proc.killpg(process_group, 0)
    except ProcessLookupError:
        return False
    return True


class RealProcessGroupContracts(unittest.TestCase):
    """Real children; the platform backend in use is the host's own."""

    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory(prefix="hp2-harness-process-")
        self.root = Path(self.temporary.name)

    def tearDown(self) -> None:
        self.temporary.cleanup()

    def _start_tree(self) -> tuple[subprocess.Popen, int]:
        pid_file = self.root / "worker.pid"
        process = hp2_proc.popen_group(
            [sys.executable, "-c", SPAWN_TREE, str(pid_file)],
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        self.addCleanup(self._cleanup, process)
        self.assertTrue(_wait_until(pid_file.is_file), "child never spawned its worker")
        self.assertTrue(_wait_until(lambda: pid_file.read_text().strip() != ""))
        return process, int(pid_file.read_text())

    @staticmethod
    def _cleanup(process: subprocess.Popen) -> None:
        try:
            hp2_proc.killpg(process.pid, hp2_proc.SIGKILL)
        except OSError:
            pass
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            pass
        hp2_proc.release_group(process.pid)

    def test_probe_kill_and_reap_cover_the_whole_tree(self) -> None:
        process, worker = self._start_tree()
        hp2_proc.killpg(process.pid, 0)  # alive: no exception
        hp2_proc.killpg(process.pid, hp2_proc.SIGKILL)
        self.assertEqual(process.wait(timeout=10), hp2_proc.KILLED_RETURNCODE)
        self.assertTrue(_wait_until(lambda: not _pid_alive(worker)), "worker survived the group kill")
        self.assertTrue(_wait_until(lambda: not _group_alive(process.pid)))
        with self.assertRaises(ProcessLookupError):
            hp2_proc.killpg(process.pid, 0)

    def test_sigterm_stops_the_group(self) -> None:
        if ON_WINDOWS and not hp2_proc._win32().console_attached():
            self.skipTest("CTRL_BREAK_EVENT needs a console shared with the child")
        process, worker = self._start_tree()
        hp2_proc.killpg(process.pid, hp2_proc.SIGTERM)
        process.wait(timeout=10)
        self.assertTrue(_wait_until(lambda: not _pid_alive(worker)), "worker survived SIGTERM")

    def test_game_test_supervisor_records_platform_evidence_only_on_windows(self) -> None:
        result = game_test.run_command(
            [sys.executable, "-c", "print('ok')"], repo_root=self.root, timeout_seconds=30.0,
            log_path=self.root / "child.log",
        )
        self.assertTrue(result["passed"], result)
        if ON_WINDOWS:
            control = result["process_control"]
            self.assertEqual(control["mechanism"], "windows-job-object")
            self.assertEqual(control["members_alive_at_release"], 0)
        else:
            self.assertNotIn("process_control", result)


@unittest.skipIf(ON_WINDOWS, "POSIX-only identity of the unchanged path")
class PosixPathUnchanged(unittest.TestCase):
    def test_constants_are_the_real_signals(self) -> None:
        import signal
        self.assertIs(hp2_proc.SIGTERM, signal.SIGTERM)
        self.assertIs(hp2_proc.SIGKILL, signal.SIGKILL)
        self.assertEqual(hp2_proc.KILLED_RETURNCODE, -signal.SIGKILL)

    def test_popen_group_is_exactly_a_new_session(self) -> None:
        with patch.object(hp2_proc.subprocess, "Popen") as popen:
            hp2_proc.popen_group(["x"], cwd="/tmp", stdout=1)
        popen.assert_called_once_with(["x"], cwd="/tmp", stdout=1, start_new_session=True)

    def test_killpg_is_os_killpg_and_release_is_a_no_op(self) -> None:
        with patch.object(hp2_proc.os, "killpg") as killpg:
            hp2_proc.killpg(123, hp2_proc.SIGTERM)
        killpg.assert_called_once_with(123, hp2_proc.SIGTERM)
        self.assertIsNone(hp2_proc.release_group(123))

    def test_windows_only_environment_helpers_are_empty(self) -> None:
        self.assertEqual(hp2_proc.isolated_profile_environment(Path("/nonexistent")), {})
        self.assertEqual(hp2_proc.windows_system_environment({"SystemRoot": "C:\\Windows"}), {})


class FakePopen:
    """Stands in for subprocess.Popen inside the Windows backend."""

    next_pid = 4000
    instances: list["FakePopen"] = []

    def __init__(self, argv, **kw) -> None:
        FakePopen.next_pid += 1
        self.pid = FakePopen.next_pid
        self.argv = argv
        self.kw = kw
        self.returncode = None
        self.stdin = self.stdout = self.stderr = None
        self.killed = False
        FakePopen.instances.append(self)

    def wait(self, timeout=None):
        self.returncode = hp2_proc.WINDOWS_KILL_EXIT_CODE
        return self.returncode

    def kill(self) -> None:
        self.killed = True


class FakeApi:
    """The Win32 method surface hp2_proc's Windows policy calls."""

    JOB = 0x10
    LEADER = 0x20

    def __init__(self, *, console: bool = True, windows: int = 1) -> None:
        self.calls: list[tuple] = []
        self.console = console
        self.windows = windows
        self.alive: set[int] = set()
        self.fail: dict[str, BaseException] = {}
        self.ctrl_break_stops = True
        self.peak = 512 * 1024 * 1024

    def _call(self, name: str, *args) -> None:
        self.calls.append((name, *args))
        if name in self.fail:
            raise self.fail[name]

    def names(self) -> list[str]:
        return [call[0] for call in self.calls]

    def console_attached(self) -> bool:
        self._call("console_attached")
        return self.console

    def suppress_error_dialogs(self) -> int:
        self._call("suppress_error_dialogs")
        return hp2_proc.CHILD_ERROR_MODE

    def create_job(self) -> int:
        self._call("create_job")
        return self.JOB

    def open_process(self, pid: int, access: int) -> int:
        self._call("open_process", pid, access)
        return self.LEADER

    def assign(self, job: int, process: int) -> None:
        self._call("assign", job, process)

    def resume_process(self, pid: int) -> int:
        self._call("resume_process", pid)
        self.alive.add(pid)
        return 1

    def job_process_ids(self, job: int) -> list[int]:
        self._call("job_process_ids", job)
        return sorted(self.alive | {999})  # 999: a member that is already exiting

    def process_alive(self, pid: int) -> bool:
        return pid in self.alive

    def ctrl_break(self, process_group: int) -> None:
        self._call("ctrl_break", process_group)
        if self.ctrl_break_stops:
            self.alive.clear()

    def post_close(self, pids: set[int]) -> int:
        self._call("post_close", frozenset(pids))
        return self.windows

    def terminate_job(self, job: int, exit_code: int) -> None:
        self._call("terminate_job", job, exit_code)
        self.alive.clear()

    def terminate_process(self, process: int, exit_code: int) -> None:
        self._call("terminate_process", process, exit_code)

    def peak_working_set(self, process: int) -> int | None:
        self._call("peak_working_set", process)
        return self.peak

    def close(self, handle) -> None:
        self._call("close", handle)


class WindowsPolicyContracts(unittest.TestCase):
    """MOCK ONLY: the Windows decisions, with a fake Win32 layer."""

    def setUp(self) -> None:
        self.api = FakeApi()
        FakePopen.instances = []
        for context in (
            patch.object(hp2_proc, "IS_WINDOWS", True),
            patch.object(hp2_proc, "_win32", lambda: self.api),
            patch.object(hp2_proc.subprocess, "Popen", FakePopen),
            patch.dict(hp2_proc._GROUPS, clear=True),
            patch.object(hp2_proc, "_CHILD_PEAK_WORKING_SET", [0]),
        ):
            context.start()
            self.addCleanup(context.stop)

    def test_child_is_suspended_until_it_is_inside_its_job(self) -> None:
        process = hp2_proc.popen_group(["game.exe", "-log"], creationflags=0x10, stdout=-1)
        flags = process.kw["creationflags"]
        self.assertEqual(flags & hp2_proc.CREATE_NEW_PROCESS_GROUP, hp2_proc.CREATE_NEW_PROCESS_GROUP)
        self.assertEqual(flags & hp2_proc.CREATE_SUSPENDED, hp2_proc.CREATE_SUSPENDED)
        self.assertEqual(flags & 0x10, 0x10, "caller creation flags are kept")
        self.assertFalse(flags & hp2_proc.CREATE_NO_WINDOW, "a shared console needs no new window")
        self.assertNotIn("start_new_session", process.kw)
        self.assertEqual(process.kw["stdout"], -1)
        self.assertEqual(self.api.names(), [
            "suppress_error_dialogs", "console_attached", "create_job", "open_process", "assign",
            "resume_process",
        ])
        self.assertEqual(self.api.calls[3], ("open_process", process.pid, hp2_proc.LEADER_ACCESS))
        self.assertEqual(self.api.calls[4], ("assign", FakeApi.JOB, FakeApi.LEADER))
        self.assertIn(process.pid, hp2_proc._GROUPS)

    def test_without_a_console_the_child_gets_no_console_window(self) -> None:
        self.api.console = False
        process = hp2_proc.popen_group(["game.exe"])
        self.assertTrue(process.kw["creationflags"] & hp2_proc.CREATE_NO_WINDOW)

    def test_failed_job_assignment_kills_the_suspended_child(self) -> None:
        self.api.fail["assign"] = OSError("AssignProcessToJobObject failed (Windows error 5)")
        with self.assertRaisesRegex(OSError, "cannot place process .* in a job object"):
            hp2_proc.popen_group(["game.exe"])
        self.assertIn(("terminate_process", FakeApi.LEADER, hp2_proc.WINDOWS_KILL_EXIT_CODE), self.api.calls)
        self.assertNotIn("terminate_job", self.api.names())
        self.assertIn(("close", FakeApi.LEADER), self.api.calls)
        self.assertIn(("close", FakeApi.JOB), self.api.calls)
        self.assertEqual(hp2_proc._GROUPS, {})

    def test_failed_resume_kills_the_job(self) -> None:
        self.api.fail["resume_process"] = OSError("ResumeThread failed")
        with self.assertRaises(OSError):
            hp2_proc.popen_group(["game.exe"])
        self.assertIn(("terminate_job", FakeApi.JOB, hp2_proc.WINDOWS_KILL_EXIT_CODE), self.api.calls)
        self.assertEqual(hp2_proc._GROUPS, {})

    def test_failed_process_creation_closes_the_job(self) -> None:
        with patch.object(hp2_proc.subprocess, "Popen", side_effect=FileNotFoundError("no exe")):
            with self.assertRaises(FileNotFoundError):
                hp2_proc.popen_group(["missing.exe"])
        self.assertEqual(self.api.names(), ["suppress_error_dialogs", "console_attached", "create_job", "close"])

    def test_probe_counts_only_members_that_have_not_exited(self) -> None:
        process = hp2_proc.popen_group(["game.exe"])
        hp2_proc.killpg(process.pid, 0)
        self.api.alive.clear()  # 999 stays listed but is exiting
        with self.assertRaises(ProcessLookupError):
            hp2_proc.killpg(process.pid, 0)
        self.assertFalse(game_test._group_exists(process.pid))

    def test_sigterm_is_ctrl_break_plus_wm_close(self) -> None:
        process = hp2_proc.popen_group(["game.exe"])
        self.api.calls.clear()
        hp2_proc.killpg(process.pid, hp2_proc.SIGTERM)
        self.assertEqual(self.api.calls[-2:], [
            ("ctrl_break", process.pid), ("post_close", frozenset({process.pid})),
        ])
        self.assertEqual(hp2_proc._GROUPS[process.pid].stop_requests, ["CTRL_BREAK_EVENT+WM_CLOSE x1"])

    def test_sigterm_without_a_shared_console_uses_wm_close_only(self) -> None:
        self.api.console = False
        process = hp2_proc.popen_group(["game.exe"])
        hp2_proc.killpg(process.pid, hp2_proc.SIGTERM)
        self.assertNotIn("ctrl_break", self.api.names())
        self.assertEqual(hp2_proc._GROUPS[process.pid].stop_requests, ["WM_CLOSE x1"])

    def test_undeliverable_sigterm_is_an_os_error_like_posix(self) -> None:
        process = hp2_proc.popen_group(["game.exe"])
        self.api.fail["ctrl_break"] = OSError("GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT) failed (Windows error 6)")
        self.api.windows = 0
        with self.assertRaisesRegex(OSError, "Windows error 6.*no top-level window"):
            hp2_proc.killpg(process.pid, hp2_proc.SIGTERM)
        message = game_test._signal_group(process.pid, hp2_proc.SIGTERM)
        self.assertRegex(message, r"^cannot send SIGTERM to process group: ")

    def test_sigkill_is_terminate_job_object(self) -> None:
        process = hp2_proc.popen_group(["game.exe"])
        hp2_proc.killpg(process.pid, hp2_proc.SIGKILL)
        self.assertIn(("terminate_job", FakeApi.JOB, hp2_proc.WINDOWS_KILL_EXIT_CODE), self.api.calls)
        self.assertEqual(hp2_proc.WINDOWS_KILL_EXIT_CODE, 137)
        with self.assertRaises(ProcessLookupError):
            hp2_proc.killpg(process.pid, hp2_proc.SIGKILL)

    def test_unsupported_signals_are_rejected(self) -> None:
        process = hp2_proc.popen_group(["game.exe"])
        with self.assertRaises(ValueError):
            hp2_proc.killpg(process.pid, 2)

    def test_stop_ladder_escalates_when_sigterm_is_ignored(self) -> None:
        process = hp2_proc.popen_group(["game.exe"])
        self.api.ctrl_break_stops = False
        with patch.object(game_test, "TERMINATION_GRACE_SECONDS", 0.1), \
                patch.object(game_test, "KILL_GRACE_SECONDS", 0.5):
            self.assertEqual(game_test._stop_remaining_group(process.pid), ("sigkill", None))
        self.assertEqual(hp2_proc._GROUPS[process.pid].stop_requests,
                         ["CTRL_BREAK_EVENT+WM_CLOSE x1", "TerminateJobObject"])

    def test_stop_ladder_stops_at_sigterm_when_it_works(self) -> None:
        process = hp2_proc.popen_group(["game.exe"])
        with patch.object(game_test, "TERMINATION_GRACE_SECONDS", 0.5):
            self.assertEqual(game_test._stop_remaining_group(process.pid), ("sigterm", None))
        self.assertNotIn("terminate_job", self.api.names())

    def test_release_closes_the_job_and_returns_evidence(self) -> None:
        process = hp2_proc.popen_group(["game.exe"])
        hp2_proc.killpg(process.pid, hp2_proc.SIGTERM)
        record = hp2_proc.release_group(process.pid)
        self.assertEqual(record, {
            "mechanism": "windows-job-object",
            "job_limits": ["KILL_ON_JOB_CLOSE", "DIE_ON_UNHANDLED_EXCEPTION"],
            "creation_flags": ["CREATE_NEW_PROCESS_GROUP", "CREATE_SUSPENDED"],
            "inherited_error_mode": ["SEM_FAILCRITICALERRORS", "SEM_NOGPFAULTERRORBOX", "SEM_NOOPENFILEERRORBOX"],
            "console_shared": True,
            "sigterm": "CTRL_BREAK_EVENT and WM_CLOSE",
            "sigkill": "TerminateJobObject",
            "stop_requests": ["CTRL_BREAK_EVENT+WM_CLOSE x1"],
            "members_alive_at_release": 0,
            "leader_peak_working_set_bytes": self.api.peak,
        })
        self.assertEqual(self.api.calls[-2:], [("close", FakeApi.JOB), ("close", FakeApi.LEADER)])
        self.assertEqual(hp2_proc.children_peak_rss_bytes(), self.api.peak)
        self.assertIsNone(hp2_proc.release_group(process.pid))

    def test_release_reports_survivors_that_kill_on_close_ends(self) -> None:
        process = hp2_proc.popen_group(["game.exe"])
        record = hp2_proc.release_group(process.pid)
        self.assertEqual(record["members_alive_at_release"], 1)
        self.assertNotIn("release_probe_error", record)

    def test_release_does_not_invent_a_survivor_count(self) -> None:
        process = hp2_proc.popen_group(["game.exe"])
        self.api.fail["job_process_ids"] = OSError("QueryInformationJobObject failed (Windows error 6)")
        record = hp2_proc.release_group(process.pid)
        self.assertIsNone(record["members_alive_at_release"])
        self.assertEqual(record["release_probe_error"], "QueryInformationJobObject failed (Windows error 6)")
        self.assertIn(("close", FakeApi.JOB), self.api.calls, "the job is still closed, so KILL_ON_JOB_CLOSE applies")

    def test_unregistered_pids_fall_back_to_the_single_process(self) -> None:
        with self.assertRaises(ProcessLookupError):
            hp2_proc.killpg(77, 0)
        self.api.alive.add(77)
        hp2_proc.killpg(77, hp2_proc.SIGKILL)
        self.assertIn(("open_process", 77, hp2_proc.PROCESS_TERMINATE), self.api.calls)
        self.assertIn(("terminate_process", FakeApi.LEADER, hp2_proc.WINDOWS_KILL_EXIT_CODE), self.api.calls)


class FakeKernel32:
    def __init__(self) -> None:
        self.error = 0
        self.closed: list[int] = []
        self.threads: list[tuple[int, int]] = []
        self.resumed: list[int] = []
        self.pids: list[int] = []
        self.query_capacities: list[int] = []
        self.limit: tuple | None = None
        self.set_information_result = 1
        self.open_process_error = 0
        self.wait_result = hp2_proc.WAIT_TIMEOUT
        self.console_processes = 2
        self.error_mode = 0x0001
        self.error_modes_set: list[int] = []

    def GetConsoleProcessList(self, buffer, count):
        return self.console_processes

    def GetErrorMode(self):
        return self.error_mode

    def SetErrorMode(self, mode):
        self.error_modes_set.append(mode)
        previous, self.error_mode = self.error_mode, mode
        return previous

    def CreateJobObjectW(self, attributes, name):
        return 0x111

    def SetInformationJobObject(self, job, information_class, reference, size):
        self.limit = (job, information_class, reference._obj.BasicLimitInformation.LimitFlags, size)
        self.error = 0 if self.set_information_result else 87
        return self.set_information_result

    def CloseHandle(self, handle):
        self.closed.append(handle)
        return 1

    def CreateToolhelp32Snapshot(self, flags, pid):
        self.snapshot_flags = flags
        self._threads = iter(self.threads)
        return 0x222

    def _next_thread(self, reference):
        try:
            thread_id, owner = next(self._threads)
        except StopIteration:
            self.error = hp2_proc.ERROR_NO_MORE_FILES
            return 0
        reference._obj.th32ThreadID = thread_id
        reference._obj.th32OwnerProcessID = owner
        return 1

    def Thread32First(self, snapshot, reference):
        assert reference._obj.dwSize == ctypes.sizeof(hp2_proc.THREADENTRY32)
        return self._next_thread(reference)

    def Thread32Next(self, snapshot, reference):
        return self._next_thread(reference)

    def OpenThread(self, access, inherit, thread_id):
        assert access == hp2_proc.THREAD_SUSPEND_RESUME
        return 0x1000 + thread_id

    def ResumeThread(self, thread):
        self.resumed.append(thread)
        return 1

    def QueryInformationJobObject(self, job, information_class, reference, size, returned):
        assert information_class == hp2_proc.JOB_OBJECT_BASIC_PROCESS_ID_LIST_CLASS
        listing = reference._obj
        capacity = len(listing.ProcessIdList)
        self.query_capacities.append(capacity)
        if capacity < len(self.pids):
            self.error = hp2_proc.ERROR_MORE_DATA
            return 0
        listing.NumberOfAssignedProcesses = len(self.pids)
        listing.NumberOfProcessIdsInList = len(self.pids)
        for index, pid in enumerate(self.pids):
            listing.ProcessIdList[index] = pid
        return 1

    def OpenProcess(self, access, inherit, pid):
        if self.open_process_error:
            self.error = self.open_process_error
            return 0
        return 0x3000 + pid

    def WaitForSingleObject(self, handle, milliseconds):
        assert milliseconds == 0
        return self.wait_result

    def GetCurrentProcess(self):
        return ctypes.c_void_p(-1).value

    def IsWow64Process2(self, process, process_machine, native_machine):
        process_machine._obj.value = hp2_proc.IMAGE_FILE_MACHINE_AMD64
        native_machine._obj.value = hp2_proc.IMAGE_FILE_MACHINE_ARM64
        return 1


class FakeUser32:
    def __init__(self, windows: list[tuple[int, int, str]]) -> None:
        self.windows = windows
        self.posted: list[tuple[int, int]] = []

    def EnumWindows(self, callback, parameter):
        for window, _pid, _name in self.windows:
            if not callback(window, parameter):
                break
        return 1

    def GetWindowThreadProcessId(self, window, reference):
        reference._obj.value = next(pid for handle, pid, _ in self.windows if handle == window)
        return 1

    def GetClassNameW(self, window, buffer, size):
        buffer.value = next(name for handle, _, name in self.windows if handle == window)
        return len(buffer.value)

    def PostMessageW(self, window, message, wparam, lparam):
        self.posted.append((window, message))
        return 1


@unittest.skipUnless(ctypes.sizeof(ctypes.c_void_p) == 8, "layouts are the 64-bit Windows ABI")
class Win32LayerContracts(unittest.TestCase):
    """MOCK ONLY: ctypes structures and call plumbing against fake DLLs."""

    def setUp(self) -> None:
        self.kernel32 = FakeKernel32()
        self.user32 = FakeUser32([
            (0x51, 4242, "winit_window"), (0x52, 4242, "IME"), (0x53, 4242, "MSCTFIME UI"),
            (0x54, 7, "Shell_TrayWnd"), (0x55, 4343, "winit_window"),
        ])
        self.api = hp2_proc.Win32(self.kernel32, self.user32, ctypes.CFUNCTYPE, lambda: self.kernel32.error)

    def test_structures_match_the_64_bit_windows_layouts(self) -> None:
        self.assertEqual(ctypes.sizeof(hp2_proc.JOBOBJECT_BASIC_LIMIT_INFORMATION), 64)
        self.assertEqual(ctypes.sizeof(hp2_proc.IO_COUNTERS), 48)
        self.assertEqual(ctypes.sizeof(hp2_proc.JOBOBJECT_EXTENDED_LIMIT_INFORMATION), 144)
        self.assertEqual(hp2_proc.JOBOBJECT_BASIC_LIMIT_INFORMATION.LimitFlags.offset, 16)
        self.assertEqual(ctypes.sizeof(hp2_proc.THREADENTRY32), 28)
        self.assertEqual(ctypes.sizeof(hp2_proc.PROCESS_MEMORY_COUNTERS), 72)
        self.assertEqual(hp2_proc.PROCESS_MEMORY_COUNTERS.PeakWorkingSetSize.offset, 8)
        self.assertEqual(hp2_proc.process_id_list_type(4).ProcessIdList.offset, 8)

    def test_job_limits_are_kill_on_close_and_die_on_unhandled_exception(self) -> None:
        self.assertEqual(self.api.create_job(), 0x111)
        self.assertEqual(self.kernel32.limit, (0x111, 9, 0x2400, 144))
        self.kernel32.set_information_result = 0
        with self.assertRaisesRegex(OSError, "SetInformationJobObject failed"):
            self.api.create_job()
        self.assertEqual(self.kernel32.closed, [0x111])

    def test_resume_touches_only_the_new_process_threads(self) -> None:
        self.kernel32.threads = [(10, 99), (11, 4242), (12, 4242), (13, 5)]
        self.assertEqual(self.api.resume_process(4242), 2)
        self.assertEqual(self.kernel32.snapshot_flags, hp2_proc.TH32CS_SNAPTHREAD)
        self.assertEqual(self.kernel32.resumed, [0x1000 + 11, 0x1000 + 12])
        self.assertEqual(self.kernel32.closed, [0x1000 + 11, 0x1000 + 12, 0x222])
        with self.assertRaisesRegex(OSError, "no thread of suspended process"):
            self.api.resume_process(31337)

    def test_job_process_ids_grow_the_buffer_on_more_data(self) -> None:
        self.kernel32.pids = list(range(100, 170))
        self.assertEqual(self.api.job_process_ids(0x111), list(range(100, 170)))
        self.assertEqual(self.kernel32.query_capacities, [64, 256])

    def test_member_liveness_mirrors_posix_probe_errors(self) -> None:
        self.assertTrue(self.api.process_alive(5))
        self.kernel32.wait_result = 0
        self.assertFalse(self.api.process_alive(5))
        self.kernel32.open_process_error = hp2_proc.ERROR_INVALID_PARAMETER
        self.assertFalse(self.api.process_alive(5))
        self.kernel32.open_process_error = hp2_proc.ERROR_ACCESS_DENIED
        self.assertTrue(self.api.process_alive(5))
        self.kernel32.open_process_error = 6
        with self.assertRaises(OSError):
            self.api.process_alive(5)

    def test_wm_close_goes_to_member_windows_but_not_ime_windows(self) -> None:
        self.assertEqual(self.api.post_close({4242, 4343}), 2)
        self.assertEqual(self.user32.posted, [(0x51, hp2_proc.WM_CLOSE), (0x55, hp2_proc.WM_CLOSE)])

    def test_native_machine_sees_through_x64_emulation(self) -> None:
        self.assertEqual(self.api.native_machine(), hp2_proc.IMAGE_FILE_MACHINE_ARM64)
        with patch.object(hp2_proc, "_win32", return_value=self.api):
            self.assertEqual(hp2_proc.windows_native_machine(), hp2_proc.IMAGE_FILE_MACHINE_ARM64)

    def test_console_detection(self) -> None:
        self.assertTrue(self.api.console_attached())
        self.kernel32.console_processes = 0
        self.assertFalse(self.api.console_attached())

    def test_error_dialogs_are_suppressed_without_dropping_existing_bits(self) -> None:
        self.kernel32.error_mode = 0x0004  # SEM_NOALIGNMENTFAULTEXCEPT, already set
        self.assertEqual(self.api.suppress_error_dialogs(), 0x8007)
        self.assertEqual(self.kernel32.error_modes_set, [0x8007])


def _pe_image(machine: int, *, magic: int = 0x20B, subsystem: int = 3,
              characteristics: int = 0x0022) -> bytes:
    image = bytearray(0x200)
    image[:2] = b"MZ"
    struct.pack_into("<I", image, 0x3C, 0x80)
    image[0x80:0x84] = b"PE\0\0"
    struct.pack_into("<HHIIIHH", image, 0x84, machine, 1, 0, 0, 0, 0xF0, characteristics)
    struct.pack_into("<H", image, 0x98, magic)
    struct.pack_into("<H", image, 0x98 + 68, subsystem)
    return bytes(image)


class WindowsHarnessBranchContracts(unittest.TestCase):
    """MOCK ONLY: Windows branches of the harness scripts on any host."""

    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory(prefix="hp2-harness-windows-")
        self.root = Path(self.temporary.name)

    def tearDown(self) -> None:
        self.temporary.cleanup()

    def _validate(self, image: bytes, host: int | None) -> dict:
        executable = self.root / "hp2_game_rust.exe"
        executable.write_bytes(image)
        with patch.object(game_test.sys, "platform", "win32"), \
                patch.object(game_test.hp2_proc, "windows_native_machine", return_value=host):
            return game_test._validate_native_executable(executable)

    def test_pe_identity_reports_machine_subsystem_and_emulation(self) -> None:
        arm64, x64 = hp2_proc.IMAGE_FILE_MACHINE_ARM64, hp2_proc.IMAGE_FILE_MACHINE_AMD64
        self.assertEqual(self._validate(_pe_image(arm64), arm64), {
            "format": "PE32+", "machine": "arm64", "machine_code": "0xaa64",
            "subsystem": "console", "host_machine": "arm64", "execution": "native",
        })
        self.assertEqual(self._validate(_pe_image(x64, subsystem=2), x64)["subsystem"], "windows")
        emulated = self._validate(_pe_image(x64), arm64)
        self.assertEqual(emulated["execution"], "x64-emulation-on-arm64")
        self.assertEqual(emulated["machine"], "x64")
        self.assertIn("not native arm64 evidence", emulated["note"])

    def test_pe_validation_rejects_images_the_host_cannot_run(self) -> None:
        arm64, x64 = hp2_proc.IMAGE_FILE_MACHINE_ARM64, hp2_proc.IMAGE_FILE_MACHINE_AMD64
        for image, host, message in (
            (_pe_image(arm64), x64, "does not match x64 host"),
            (_pe_image(hp2_proc.IMAGE_FILE_MACHINE_I386, magic=0x10B), x64, "not a 64-bit PE32"),
            (_pe_image(0x01C4), arm64, "not an x64 or arm64 PE image"),
            (_pe_image(x64, characteristics=0x2022), x64, "not an executable PE image"),
            (_pe_image(x64, characteristics=0x0020), x64, "not an executable PE image"),
            (b"\x7fELF" + bytes(60), x64, "not a PE"),
            (b"\xcf\xfa\xed\xfe" + bytes(60), arm64, "not a PE"),
            (_pe_image(x64)[:0x90], x64, "past the end"),
        ):
            with self.subTest(message=message), self.assertRaisesRegex(game_test.GameTestError, message):
                self._validate(image, host)

    def test_posix_hosts_keep_their_executable_rules_for_pe_images(self) -> None:
        executable = self.root / "hp2_game_rust.exe"
        executable.write_bytes(_pe_image(hp2_proc.IMAGE_FILE_MACHINE_ARM64))
        with patch.object(game_test.sys, "platform", "darwin"), \
                self.assertRaisesRegex(game_test.GameTestError, "not a recognized Mach-O"):
            game_test._validate_native_executable(executable)

    def test_isolated_environment_redirects_every_windows_profile_directory(self) -> None:
        home = self.root / "home"
        with patch.object(hp2_proc, "IS_WINDOWS", True):
            environment = game_test._isolated_environment(home)
        expected = {
            "USERPROFILE": home, "APPDATA": home / "AppData" / "Roaming",
            "LOCALAPPDATA": home / "AppData" / "Local", "TEMP": home / "tmp", "TMP": home / "tmp",
            "HOME": home, "XDG_DATA_HOME": home / ".local/share",
        }
        for name, path in expected.items():
            with self.subTest(name=name):
                self.assertEqual(Path(environment[name]), path)
                self.assertTrue(path.is_dir())
        windows_home = PureWindowsPath(home)
        self.assertEqual(environment["HOMEDRIVE"], windows_home.drive)
        self.assertEqual(environment["HOMEPATH"], str(home)[len(windows_home.drive):])
        # The replay staging directory is where the game resolves %APPDATA%.
        self.assertEqual(
            home / game_test._replay_user_directory("win32"),
            Path(environment["APPDATA"]) / "harry-potter-2" / "User",
        )

    def test_windows_home_drive_split(self) -> None:
        with patch.object(Path, "mkdir"):
            environment = hp2_proc.windows_profile_environment(Path("C:\\Users\\hp2\\Home"))
        self.assertEqual(environment["HOMEDRIVE"], "C:")
        self.assertEqual(environment["HOMEPATH"], "\\Users\\hp2\\Home")

    def test_system_environment_keeps_only_named_system_variables(self) -> None:
        with patch.object(hp2_proc, "IS_WINDOWS", True):
            kept = hp2_proc.windows_system_environment(
                {"SystemRoot": "C:\\Windows", "APPDATA": "C:\\leak", "PATHEXT": ".EXE"},
            )
        self.assertEqual(kept, {"SystemRoot": "C:\\Windows", "PATHEXT": ".EXE"})

    def test_user_directories_per_platform(self) -> None:
        self.assertEqual(game_test._replay_user_directory("darwin"),
                         Path("Library/Application Support/Harry Potter 2/User"))
        self.assertEqual(game_test._replay_user_directory("linux"),
                         Path(".local/share/harry-potter-2/User"))
        self.assertEqual(game_test._replay_user_directory("win32"),
                         Path("AppData/Roaming/harry-potter-2/User"))

    def test_windows_data_profiles_classify_like_posix_paths(self) -> None:
        classify = InputScriptSmoke.classify_data_profile
        self.assertEqual(classify(PureWindowsPath("C:\\src\\hp2\\out\\retail-data")), "data-retail")
        self.assertEqual(classify(PureWindowsPath("C:\\src\\hp2\\HarryPotter2\\Unreal")), "data-prototype")
        self.assertEqual(classify(PurePosixPath("/src/hp2/out/retail-data")), "data-retail")

    def test_supervised_run_merges_windows_evidence(self) -> None:
        record = {"mechanism": "windows-job-object", "members_alive_at_release": 0}
        control: dict = {}
        with patch.object(InputScriptSmoke.hp2_proc, "release_group", return_value=record) as release:
            output, status, timed_out, error = InputScriptSmoke._supervised_run(
                [sys.executable, "-c", "print('ok')"], home=self.root / "home", cwd=self.root,
                timeout_seconds=30, process_control=control,
            )
        self.assertEqual((status, timed_out, error), (0, False, None), output)
        release.assert_called_once()
        self.assertEqual(control, record)

    def test_run_command_attaches_windows_evidence(self) -> None:
        record = {"mechanism": "windows-job-object"}
        with patch.object(game_test.hp2_proc, "release_group", return_value=record):
            result = game_test.run_command(
                [sys.executable, "-c", "print('ok')"], repo_root=self.root, timeout_seconds=30.0,
                log_path=self.root / "child.log",
            )
        self.assertEqual(result["process_control"], record)
        self.assertTrue(result["passed"])

    def test_smoke_maps_windows_default_prefers_the_staged_package_for_the_host_cpu(self) -> None:
        for machine, architecture in (
            (hp2_proc.IMAGE_FILE_MACHINE_ARM64, "arm64"),
            (hp2_proc.IMAGE_FILE_MACHINE_AMD64, "x64"),
            (None, "x64"),  # unknown host: x64
        ):
            package = Path(f"dist/windows-{architecture}/HP2-Windows-{architecture}/hp2_game_rust.exe")
            build_tree = Path(f"out/windows-{architecture}/hp2_game_rust.exe")
            with self.subTest(architecture=architecture, machine=machine), \
                    tempfile.TemporaryDirectory(prefix="hp2-windows-layout-") as directory, \
                    patch.object(hp2_proc, "windows_native_machine", return_value=machine):
                root = Path(directory)
                # Nothing staged or built: the build-tree path (the error names it).
                self.assertEqual(smoke_maps._windows_default_app(root), build_tree)
                (root / build_tree).parent.mkdir(parents=True)
                (root / build_tree).write_bytes(b"MZ")
                self.assertEqual(smoke_maps._windows_default_app(root), build_tree)
                (root / package).parent.mkdir(parents=True)
                (root / package).write_bytes(b"MZ")
                self.assertEqual(smoke_maps._windows_default_app(root), package)
                # A directory with the executable's name is not a staged package.
                (root / package).unlink()
                (root / package).mkdir()
                self.assertEqual(smoke_maps._windows_default_app(root), build_tree)

    def test_smoke_maps_windows_default_never_crosses_architectures(self) -> None:
        with tempfile.TemporaryDirectory(prefix="hp2-windows-layout-") as directory, \
                patch.object(hp2_proc, "windows_native_machine",
                             return_value=hp2_proc.IMAGE_FILE_MACHINE_ARM64):
            root = Path(directory)
            x64_package = root / "dist/windows-x64/HP2-Windows-x64/hp2_game_rust.exe"
            x64_package.parent.mkdir(parents=True)
            x64_package.write_bytes(b"MZ")
            self.assertEqual(smoke_maps._windows_default_app(root),
                             Path("out/windows-arm64/hp2_game_rust.exe"))

    def test_smoke_maps_windows_default_is_repository_relative(self) -> None:
        with patch.object(hp2_proc, "windows_native_machine",
                          return_value=hp2_proc.IMAGE_FILE_MACHINE_ARM64), \
                patch.object(smoke_maps.game_test, "_repo_root", return_value=self.root):
            self.assertEqual(smoke_maps._windows_default_app(),
                             Path("out/windows-arm64/hp2_game_rust.exe"))
            staged = self.root / "dist/windows-arm64/HP2-Windows-arm64/hp2_game_rust.exe"
            staged.parent.mkdir(parents=True)
            staged.write_bytes(b"MZ")
            self.assertEqual(smoke_maps._windows_default_app(),
                             Path("dist/windows-arm64/HP2-Windows-arm64/hp2_game_rust.exe"))

    def test_perf_cpu_brand_reads_the_windows_registry(self) -> None:
        winreg = types.ModuleType("winreg")
        winreg.HKEY_LOCAL_MACHINE = 1
        winreg.OpenKey = lambda root, key: contextlib.nullcontext((root, key))
        winreg.QueryValueEx = lambda key, name: ("  Snapdragon X Elite  ", 1)
        with patch.dict(sys.modules, {"winreg": winreg}), patch.object(perf_baseline.sys, "platform", "win32"):
            self.assertEqual(perf_baseline.cpu_brand(), "Snapdragon X Elite")

    def test_retail_flow_defaults_follow_windows_profile_variables(self) -> None:
        environment = {"LOCALAPPDATA": "C:\\Users\\p\\AppData\\Local", "APPDATA": "C:\\Users\\p\\AppData\\Roaming"}
        with patch.object(sys, "platform", "win32"), patch.dict(os.environ, environment):
            module = runpy.run_path(str(REPOSITORY_ROOT / "Build" / "retail_flow_smoke.py"), run_name="retail_flow_probe")
        self.assertEqual(module["DEFAULT_DATA_ROOT"],
                         Path("C:\\Users\\p\\AppData\\Local", "Harry Potter 2", "Data", "Retail"))
        self.assertEqual(module["USER_SAVE_DIRECTORY"],
                         Path("C:\\Users\\p\\AppData\\Roaming", "harry-potter-2", "User", "Save"))

    def test_verify_playable_is_blocked_on_windows(self) -> None:
        output = io.StringIO()
        with patch.object(sys, "platform", "win32"), contextlib.redirect_stdout(output), \
                self.assertRaises(SystemExit) as stopped:
            runpy.run_path(str(REPOSITORY_ROOT / "Build" / "verify_playable.py"), run_name="verify_probe")
        self.assertEqual(stopped.exception.code, 3)
        self.assertEqual(json.loads(output.getvalue())["status"], "blocked")


@unittest.skipUnless(ON_WINDOWS, "real Windows job objects")
class RealWindowsJobContracts(unittest.TestCase):
    """Run on the Windows VM: the real Job Object backend."""

    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory(prefix="hp2-harness-job-")
        self.root = Path(self.temporary.name)

    def tearDown(self) -> None:
        self.temporary.cleanup()

    def test_release_kills_survivors_through_kill_on_job_close(self) -> None:
        pid_file = self.root / "worker.pid"
        process = hp2_proc.popen_group(
            [sys.executable, "-c", SPAWN_TREE, str(pid_file)],
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        self.assertTrue(_wait_until(lambda: pid_file.is_file() and pid_file.read_text().strip() != ""))
        worker = int(pid_file.read_text())
        record = hp2_proc.release_group(process.pid)
        # Child + worker, plus launcher shims when sys.executable is a venv redirector.
        self.assertGreaterEqual(record["members_alive_at_release"], 2)
        process.wait(timeout=10)
        self.assertTrue(_wait_until(lambda: not _pid_alive(worker)))

    def test_host_machine_is_known(self) -> None:
        self.assertIn(hp2_proc.windows_native_machine(),
                      (hp2_proc.IMAGE_FILE_MACHINE_ARM64, hp2_proc.IMAGE_FILE_MACHINE_AMD64))

    def test_python_interpreter_identity_is_a_pe32_plus_image(self) -> None:
        identity = game_test._validate_native_executable(Path(sys.executable))
        self.assertEqual(identity["format"], "PE32+")
        self.assertIn(identity["execution"], ("native", "x64-emulation-on-arm64"))


if __name__ == "__main__":
    unittest.main(verbosity=2)
