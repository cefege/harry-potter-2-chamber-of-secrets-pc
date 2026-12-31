"""Start, signal and reap harness subprocesses as one process group.

Every harness that launches the game goes through this module, so a run that
times out or leaks descendants can always be stopped as a whole tree:

``popen_group(argv, **kw)``
    Start *argv* as the leader of a new process group.
``killpg(process_group, sig)``
    ``os.killpg`` semantics on every host: ``0`` probes, ``SIGTERM`` asks the
    group to stop, ``SIGKILL`` kills it. Raises ``ProcessLookupError`` when no
    member is alive and ``OSError`` when the request cannot be delivered.
``release_group(process_group)``
    Drop the harness's hold on a reaped group. Returns the platform evidence
    record on Windows and ``None`` on POSIX.

POSIX (macOS, Linux) is unchanged: ``start_new_session=True`` and
``os.killpg`` with the real ``signal`` constants.

Windows has no process groups that can be signalled, so each launch gets:

* ``CREATE_NEW_PROCESS_GROUP | CREATE_SUSPENDED``. The child's pid is its
  console process-group id. It is assigned to a fresh Job Object before its
  first instruction runs and only then resumed, so every descendant is born
  inside the job.
* ``JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE``: when the harness releases the group
  or dies, Windows kills whatever is left. ``JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_
  EXCEPTION`` plus an inherited ``SetErrorMode`` (no fault or critical-error
  dialogs) turn a crash into a prompt exit carrying the exception code, like a
  POSIX fatal signal, instead of a dialog that holds the run until its timeout.
* ``SIGTERM``: ``CTRL_BREAK_EVENT`` to the console process group (the game's
  console handler treats it exactly like SIGTERM) when the harness shares its
  console with the child, plus ``WM_CLOSE`` to the top-level windows of every
  live job member (GUI-subsystem builds, or no shared console). Either
  delivery counts; when neither can be delivered ``killpg`` raises
  ``OSError``, as an undeliverable SIGTERM does on POSIX.
* ``SIGKILL``: ``TerminateJobObject`` with exit status ``KILLED_RETURNCODE``.
* probe: some job member has not exited. The job's process-id list is checked
  process by process, so a member that is already exiting is not counted.
  An unopenable live member counts as alive, as ``EPERM`` does on POSIX.

When the harness has no console (``pythonw``, a service) the child gets
``CREATE_NO_WINDOW`` so a console-subsystem game cannot pop up a console
window, and SIGTERM relies on ``WM_CLOSE``.
"""

from __future__ import annotations

import ctypes
import dataclasses
import enum
import ntpath
import os
import signal
import subprocess
import sys
import threading
from pathlib import Path

IS_WINDOWS = sys.platform == "win32"

# Windows process-creation and job-object constants (winbase.h, winnt.h).
CREATE_SUSPENDED = 0x00000004
CREATE_NEW_PROCESS_GROUP = 0x00000200
CREATE_NO_WINDOW = 0x08000000
JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION = 0x00000400
JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE = 0x00002000
JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS = 9
JOB_OBJECT_BASIC_PROCESS_ID_LIST_CLASS = 3
JOB_LIMIT_FLAGS = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION
PROCESS_TERMINATE = 0x0001
PROCESS_SET_QUOTA = 0x0100
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
SYNCHRONIZE = 0x00100000
LEADER_ACCESS = PROCESS_TERMINATE | PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE
MEMBER_ACCESS = PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE
THREAD_SUSPEND_RESUME = 0x0002
TH32CS_SNAPTHREAD = 0x00000004
CTRL_BREAK_EVENT = 1
SEM_FAILCRITICALERRORS = 0x0001
SEM_NOGPFAULTERRORBOX = 0x0002
SEM_NOOPENFILEERRORBOX = 0x8000
CHILD_ERROR_MODE = SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX
WM_CLOSE = 0x0010
WAIT_TIMEOUT = 0x00000102
ERROR_ACCESS_DENIED = 5
ERROR_INVALID_PARAMETER = 87
ERROR_MORE_DATA = 234
ERROR_NO_MORE_FILES = 18
IME_WINDOW_CLASSES = frozenset(("IME", "MSCTFIME UI"))
# PE machine codes (winnt.h IMAGE_FILE_MACHINE_*).
IMAGE_FILE_MACHINE_I386 = 0x014C
IMAGE_FILE_MACHINE_AMD64 = 0x8664
IMAGE_FILE_MACHINE_ARM64 = 0xAA64
MACHINE_NAMES = {IMAGE_FILE_MACHINE_AMD64: "x64", IMAGE_FILE_MACHINE_ARM64: "arm64"}
# Exit status a SIGKILL-equivalent TerminateJobObject leaves on every member:
# 128 + SIGKILL, the shell convention, so it reads as "killed" in reports.
WINDOWS_KILL_EXIT_CODE = 137


class GroupSignal(enum.IntEnum):
    """Windows stand-ins for the POSIX group requests (``.name`` reads the same)."""

    SIGKILL = 9
    SIGTERM = 15


if IS_WINDOWS:
    SIGTERM: int = GroupSignal.SIGTERM
    SIGKILL: int = GroupSignal.SIGKILL
    KILLED_RETURNCODE = WINDOWS_KILL_EXIT_CODE
else:
    SIGTERM = signal.SIGTERM
    SIGKILL = signal.SIGKILL
    KILLED_RETURNCODE = -signal.SIGKILL


def popen_group(argv, **kw):
    """Launch *argv* in a new process group/session."""
    if IS_WINDOWS:
        return _windows_popen_group(argv, **kw)
    kw["start_new_session"] = True
    return subprocess.Popen(argv, **kw)


def killpg(process_group: int, sig: int) -> None:
    """``os.killpg`` for a group started by :func:`popen_group`, on every host."""
    if IS_WINDOWS:
        _windows_killpg(process_group, sig)
        return
    os.killpg(process_group, sig)


def release_group(process_group: int) -> dict[str, object] | None:
    """Close the harness's hold on a finished group; Windows returns evidence."""
    if not IS_WINDOWS:
        return None
    return _windows_release_group(process_group)


def children_peak_rss_bytes() -> int:
    """Largest released Windows group leader's peak working set, in bytes.

    The ``ru_maxrss`` analogue for ``resource.getrusage(RUSAGE_CHILDREN)``,
    which Windows lacks. POSIX callers keep using ``resource``.
    """
    return _CHILD_PEAK_WORKING_SET[0]


def isolated_profile_environment(home: Path) -> dict[str, str]:
    """Windows per-user directory variables rooted in *home*; empty on POSIX."""
    if not IS_WINDOWS:
        return {}
    return windows_profile_environment(home)


def windows_profile_environment(home: Path) -> dict[str, str]:
    """Point every Windows per-user location the game reads inside *home*.

    The game keeps its user/config tree (INIs, saves, replays) under
    ``%APPDATA%\\harry-potter-2`` and only its imported game data under
    ``%LOCALAPPDATA%\\Harry Potter 2\\Data\\Retail``; temporary files follow
    ``TEMP``/``TMP``. Shell known-folder lookups (``SHGetKnownFolderPath``)
    read the registry, not these variables, so drivers and OS components that
    use them are not redirected; the game itself only reads the variables.
    """
    roaming = home / "AppData" / "Roaming"
    local = home / "AppData" / "Local"
    temporary = home / "tmp"
    for directory in (roaming, local, temporary):
        directory.mkdir(parents=True, exist_ok=True)
    drive, rest = ntpath.splitdrive(str(home))
    return {
        "USERPROFILE": str(home), "APPDATA": str(roaming), "LOCALAPPDATA": str(local),
        "TEMP": str(temporary), "TMP": str(temporary),
        "HOMEDRIVE": drive, "HOMEPATH": rest or "\\",
    }


# Variables a Windows process needs even in a minimal environment: without
# SystemRoot, DLL and Winsock/graphics-stack initialisation fail.
WINDOWS_SYSTEM_VARIABLES = (
    "SystemRoot", "windir", "SystemDrive", "ComSpec", "PATHEXT", "OS",
    "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE", "PROCESSOR_ARCHITEW6432",
    "PROCESSOR_IDENTIFIER", "ProgramData", "ProgramFiles", "ProgramFiles(x86)",
    "ProgramW6432", "CommonProgramFiles", "CommonProgramW6432",
)


def windows_system_environment(environ=None) -> dict[str, str]:
    """System variables to keep when a harness builds an environment from scratch."""
    if not IS_WINDOWS:
        return {}
    source = os.environ if environ is None else environ
    return {name: source[name] for name in WINDOWS_SYSTEM_VARIABLES if name in source}


def machine_name(code: int | None) -> str:
    if code is None:
        return "unknown"
    return MACHINE_NAMES.get(code, f"0x{code:04x}")


def windows_native_machine() -> int | None:
    """The host's native PE machine code, even from an emulated x64 Python."""
    try:
        native = _win32().native_machine()
    except (OSError, AttributeError):
        native = None
    if native:
        return native
    architecture = (
        os.environ.get("PROCESSOR_ARCHITEW6432") or os.environ.get("PROCESSOR_ARCHITECTURE") or ""
    ).upper()
    return {"ARM64": IMAGE_FILE_MACHINE_ARM64, "AMD64": IMAGE_FILE_MACHINE_AMD64,
            "X86": IMAGE_FILE_MACHINE_I386}.get(architecture)


# --------------------------------------------------------------- Windows layer

c_dword = ctypes.c_uint32
c_handle = ctypes.c_void_p
c_ulong_ptr = ctypes.c_size_t


class IO_COUNTERS(ctypes.Structure):
    _fields_ = [(name, ctypes.c_uint64) for name in (
        "ReadOperationCount", "WriteOperationCount", "OtherOperationCount",
        "ReadTransferCount", "WriteTransferCount", "OtherTransferCount",
    )]


class JOBOBJECT_BASIC_LIMIT_INFORMATION(ctypes.Structure):
    _fields_ = [
        ("PerProcessUserTimeLimit", ctypes.c_int64),
        ("PerJobUserTimeLimit", ctypes.c_int64),
        ("LimitFlags", c_dword),
        ("MinimumWorkingSetSize", ctypes.c_size_t),
        ("MaximumWorkingSetSize", ctypes.c_size_t),
        ("ActiveProcessLimit", c_dword),
        ("Affinity", c_ulong_ptr),
        ("PriorityClass", c_dword),
        ("SchedulingClass", c_dword),
    ]


class JOBOBJECT_EXTENDED_LIMIT_INFORMATION(ctypes.Structure):
    _fields_ = [
        ("BasicLimitInformation", JOBOBJECT_BASIC_LIMIT_INFORMATION),
        ("IoInfo", IO_COUNTERS),
        ("ProcessMemoryLimit", ctypes.c_size_t),
        ("JobMemoryLimit", ctypes.c_size_t),
        ("PeakProcessMemoryUsed", ctypes.c_size_t),
        ("PeakJobMemoryUsed", ctypes.c_size_t),
    ]


class THREADENTRY32(ctypes.Structure):
    _fields_ = [
        ("dwSize", c_dword), ("cntUsage", c_dword), ("th32ThreadID", c_dword),
        ("th32OwnerProcessID", c_dword), ("tpBasePri", ctypes.c_int32),
        ("tpDeltaPri", ctypes.c_int32), ("dwFlags", c_dword),
    ]


class PROCESS_MEMORY_COUNTERS(ctypes.Structure):
    _fields_ = [
        ("cb", c_dword), ("PageFaultCount", c_dword),
        ("PeakWorkingSetSize", ctypes.c_size_t), ("WorkingSetSize", ctypes.c_size_t),
        ("QuotaPeakPagedPoolUsage", ctypes.c_size_t), ("QuotaPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t), ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
        ("PagefileUsage", ctypes.c_size_t), ("PeakPagefileUsage", ctypes.c_size_t),
    ]


def process_id_list_type(capacity: int) -> type[ctypes.Structure]:
    """JOBOBJECT_BASIC_PROCESS_ID_LIST with room for *capacity* ids."""
    return type("JOBOBJECT_BASIC_PROCESS_ID_LIST", (ctypes.Structure,), {"_fields_": [
        ("NumberOfAssignedProcesses", c_dword),
        ("NumberOfProcessIdsInList", c_dword),
        ("ProcessIdList", c_ulong_ptr * capacity),
    ]})


INVALID_HANDLE_VALUE = ctypes.c_void_p(-1).value


class Win32:
    """Thin kernel32/user32 calls; policy lives in the module functions."""

    def __init__(self, kernel32, user32, functype, last_error) -> None:
        self.kernel32 = kernel32
        self.user32 = user32
        self.last_error = last_error
        self.enum_windows_proc = functype(ctypes.c_int, ctypes.c_void_p, ctypes.c_void_p)

    def _error(self, call: str) -> OSError:
        code = self.last_error()
        return OSError(f"{call} failed (Windows error {code})")

    def console_attached(self) -> bool:
        processes = (c_dword * 1)()
        return self.kernel32.GetConsoleProcessList(processes, 1) > 0

    def suppress_error_dialogs(self) -> int:
        """Add CHILD_ERROR_MODE to this process's error mode (children inherit it)."""
        mode = self.kernel32.GetErrorMode() | CHILD_ERROR_MODE
        self.kernel32.SetErrorMode(mode)
        return mode

    def create_job(self) -> int:
        job = self.kernel32.CreateJobObjectW(None, None)
        if not job:
            raise self._error("CreateJobObjectW")
        info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION()
        info.BasicLimitInformation.LimitFlags = JOB_LIMIT_FLAGS
        if not self.kernel32.SetInformationJobObject(
            job, JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS, ctypes.byref(info), ctypes.sizeof(info),
        ):
            error = self._error("SetInformationJobObject")
            self.kernel32.CloseHandle(job)
            raise error
        return job

    def open_process(self, pid: int, access: int) -> int:
        handle = self.kernel32.OpenProcess(access, False, pid)
        if not handle:
            raise self._error(f"OpenProcess({pid})")
        return handle

    def assign(self, job: int, process: int) -> None:
        if not self.kernel32.AssignProcessToJobObject(job, process):
            raise self._error("AssignProcessToJobObject")

    def resume_process(self, pid: int) -> int:
        """Resume every thread of a CREATE_SUSPENDED process; returns the count."""
        snapshot = self.kernel32.CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)
        if not snapshot or snapshot == INVALID_HANDLE_VALUE:
            raise self._error("CreateToolhelp32Snapshot")
        resumed = 0
        try:
            entry = THREADENTRY32()
            entry.dwSize = ctypes.sizeof(THREADENTRY32)
            more = self.kernel32.Thread32First(snapshot, ctypes.byref(entry))
            while more:
                if entry.th32OwnerProcessID == pid:
                    thread = self.kernel32.OpenThread(THREAD_SUSPEND_RESUME, False, entry.th32ThreadID)
                    if not thread:
                        raise self._error(f"OpenThread({entry.th32ThreadID})")
                    try:
                        if self.kernel32.ResumeThread(thread) == 0xFFFFFFFF:
                            raise self._error("ResumeThread")
                    finally:
                        self.kernel32.CloseHandle(thread)
                    resumed += 1
                more = self.kernel32.Thread32Next(snapshot, ctypes.byref(entry))
        finally:
            self.kernel32.CloseHandle(snapshot)
        if not resumed:
            raise OSError(f"no thread of suspended process {pid} could be resumed")
        return resumed

    def job_process_ids(self, job: int) -> list[int]:
        capacity = 64
        while True:
            listing = process_id_list_type(capacity)()
            if self.kernel32.QueryInformationJobObject(
                job, JOB_OBJECT_BASIC_PROCESS_ID_LIST_CLASS, ctypes.byref(listing),
                ctypes.sizeof(listing), None,
            ):
                count = min(listing.NumberOfProcessIdsInList, capacity)
                return [int(listing.ProcessIdList[index]) for index in range(count)]
            code = self.last_error()
            if code != ERROR_MORE_DATA or capacity >= 1 << 16:
                raise OSError(f"QueryInformationJobObject failed (Windows error {code})")
            capacity *= 4

    def process_alive(self, pid: int) -> bool:
        handle = self.kernel32.OpenProcess(MEMBER_ACCESS, False, pid)
        if not handle:
            code = self.last_error()
            if code == ERROR_INVALID_PARAMETER:
                return False
            if code == ERROR_ACCESS_DENIED:
                return True
            raise OSError(f"OpenProcess({pid}) failed (Windows error {code})")
        try:
            return self.kernel32.WaitForSingleObject(handle, 0) == WAIT_TIMEOUT
        finally:
            self.kernel32.CloseHandle(handle)

    def ctrl_break(self, process_group: int) -> None:
        if not self.kernel32.GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, process_group):
            raise self._error("GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT)")

    def post_close(self, pids: set[int]) -> int:
        """Post WM_CLOSE to top-level windows owned by *pids*; returns the count."""
        posted = [0]
        class_name = ctypes.create_unicode_buffer(64)

        def visit(window, _parameter):
            owner = c_dword(0)
            self.user32.GetWindowThreadProcessId(window, ctypes.byref(owner))
            if owner.value in pids:
                self.user32.GetClassNameW(window, class_name, len(class_name))
                if class_name.value not in IME_WINDOW_CLASSES and self.user32.PostMessageW(
                    window, WM_CLOSE, 0, 0,
                ):
                    posted[0] += 1
            return 1

        callback = self.enum_windows_proc(visit)
        self.user32.EnumWindows(callback, 0)
        return posted[0]

    def terminate_job(self, job: int, exit_code: int) -> None:
        if not self.kernel32.TerminateJobObject(job, exit_code):
            raise self._error("TerminateJobObject")

    def terminate_process(self, process: int, exit_code: int) -> None:
        if not self.kernel32.TerminateProcess(process, exit_code):
            raise self._error("TerminateProcess")

    def peak_working_set(self, process: int) -> int | None:
        counters = PROCESS_MEMORY_COUNTERS()
        counters.cb = ctypes.sizeof(counters)
        if not self.kernel32.K32GetProcessMemoryInfo(process, ctypes.byref(counters), counters.cb):
            return None
        return int(counters.PeakWorkingSetSize)

    def native_machine(self) -> int | None:
        process_machine = ctypes.c_uint16(0)
        native_machine = ctypes.c_uint16(0)
        if not self.kernel32.IsWow64Process2(
            self.kernel32.GetCurrentProcess(), ctypes.byref(process_machine), ctypes.byref(native_machine),
        ):
            return None
        return int(native_machine.value) or None

    def close(self, handle: int | None) -> None:
        if handle:
            self.kernel32.CloseHandle(handle)


def _load_win32() -> Win32:
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)  # type: ignore[attr-defined]
    user32 = ctypes.WinDLL("user32", use_last_error=True)  # type: ignore[attr-defined]
    p, d, b, i = ctypes.c_void_p, c_dword, ctypes.c_int, ctypes.c_int
    for name, restype, argtypes in (
        ("GetConsoleProcessList", d, (p, d)),
        ("GetErrorMode", ctypes.c_uint, ()),
        ("SetErrorMode", ctypes.c_uint, (ctypes.c_uint,)),
        ("CreateJobObjectW", p, (p, p)),
        ("SetInformationJobObject", b, (p, i, p, d)),
        ("QueryInformationJobObject", b, (p, i, p, d, p)),
        ("AssignProcessToJobObject", b, (p, p)),
        ("TerminateJobObject", b, (p, ctypes.c_uint)),
        ("OpenProcess", p, (d, b, d)),
        ("TerminateProcess", b, (p, ctypes.c_uint)),
        ("WaitForSingleObject", d, (p, d)),
        ("CreateToolhelp32Snapshot", p, (d, d)),
        ("Thread32First", b, (p, p)),
        ("Thread32Next", b, (p, p)),
        ("OpenThread", p, (d, b, d)),
        ("ResumeThread", d, (p,)),
        ("GenerateConsoleCtrlEvent", b, (d, d)),
        ("K32GetProcessMemoryInfo", b, (p, p, d)),
        ("GetCurrentProcess", p, ()),
        ("IsWow64Process2", b, (p, p, p)),
        ("CloseHandle", b, (p,)),
    ):
        function = getattr(kernel32, name)
        function.restype, function.argtypes = restype, argtypes
    for name, restype, argtypes in (
        ("EnumWindows", b, (p, p)),
        ("GetWindowThreadProcessId", d, (p, p)),
        ("GetClassNameW", i, (p, ctypes.c_wchar_p, i)),
        ("PostMessageW", b, (p, ctypes.c_uint, p, p)),
    ):
        function = getattr(user32, name)
        function.restype, function.argtypes = restype, argtypes
    return Win32(kernel32, user32, ctypes.WINFUNCTYPE, ctypes.get_last_error)  # type: ignore[attr-defined]


_WIN32: list[Win32] = []
_WIN32_LOCK = threading.Lock()


def _win32() -> Win32:
    with _WIN32_LOCK:
        if not _WIN32:
            _WIN32.append(_load_win32())
        return _WIN32[0]


@dataclasses.dataclass
class _Group:
    job: int
    leader: int
    pid: int
    console_shared: bool
    stop_requests: list[str] = dataclasses.field(default_factory=list)


_GROUPS: dict[int, _Group] = {}
_GROUPS_LOCK = threading.Lock()
_CHILD_PEAK_WORKING_SET = [0]


def _windows_popen_group(argv, **kw):
    api = _win32()
    api.suppress_error_dialogs()
    console_shared = api.console_attached()
    flags = kw.pop("creationflags", 0) | CREATE_NEW_PROCESS_GROUP | CREATE_SUSPENDED
    if not console_shared:
        flags |= CREATE_NO_WINDOW
    job = api.create_job()
    try:
        process = subprocess.Popen(argv, creationflags=flags, **kw)
    except BaseException:
        api.close(job)
        raise
    leader = None
    assigned = False
    try:
        leader = api.open_process(process.pid, LEADER_ACCESS)
        api.assign(job, leader)
        assigned = True
        api.resume_process(process.pid)
    except BaseException as error:
        _abandon_launch(api, process, job, leader, assigned)
        if isinstance(error, OSError):
            raise OSError(f"cannot place process {process.pid} in a job object: {error}") from error
        raise
    group = _Group(job=job, leader=leader, pid=process.pid, console_shared=console_shared)
    with _GROUPS_LOCK:
        replaced = _GROUPS.pop(process.pid, None)
        _GROUPS[process.pid] = group
    if replaced is not None:
        api.close(replaced.job)
        api.close(replaced.leader)
    return process


def _abandon_launch(api: Win32, process, job: int, leader: int | None, assigned: bool) -> None:
    """Kill a suspended child that never joined (or never left) its job."""
    try:
        if assigned:
            api.terminate_job(job, WINDOWS_KILL_EXIT_CODE)
        elif leader is not None:
            api.terminate_process(leader, WINDOWS_KILL_EXIT_CODE)
        else:
            process.kill()
    except OSError:
        pass
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        pass
    for stream in (process.stdin, process.stdout, process.stderr):
        if stream is not None:
            stream.close()
    api.close(leader)
    api.close(job)


def _live_members(api: Win32, group: _Group) -> list[int]:
    return [pid for pid in api.job_process_ids(group.job) if api.process_alive(pid)]


def _windows_killpg(process_group: int, sig: int) -> None:
    api = _win32()
    request = int(sig)
    if request not in (0, int(GroupSignal.SIGTERM), int(GroupSignal.SIGKILL)):
        raise ValueError(f"unsupported process-group signal on Windows: {sig!r}")
    with _GROUPS_LOCK:
        group = _GROUPS.get(process_group)
    if group is None:
        _windows_kill_single(api, process_group, request)
        return
    members = _live_members(api, group)
    if not members:
        raise ProcessLookupError(f"no live process in the job of group {process_group}")
    if request == 0:
        return
    if request == GroupSignal.SIGKILL:
        api.terminate_job(group.job, WINDOWS_KILL_EXIT_CODE)
        group.stop_requests.append("TerminateJobObject")
        return
    _graceful_stop(api, group, process_group, set(members))


def _graceful_stop(api: Win32, group: _Group | None, process_group: int, members: set[int]) -> None:
    delivered: list[str] = []
    problems: list[str] = []
    if group is None or group.console_shared:
        try:
            api.ctrl_break(process_group)
            delivered.append("CTRL_BREAK_EVENT")
        except OSError as error:
            problems.append(str(error))
    else:
        problems.append("harness has no console to share; CTRL_BREAK_EVENT not sent")
    closed = api.post_close(members)
    if closed:
        delivered.append(f"WM_CLOSE x{closed}")
    else:
        problems.append("no top-level window to send WM_CLOSE")
    if group is not None:
        group.stop_requests.append("+".join(delivered) if delivered else "undelivered")
    if not delivered:
        raise OSError("; ".join(problems))


def _windows_kill_single(api: Win32, pid: int, request: int) -> None:
    """A pid that :func:`popen_group` did not start (or already released)."""
    if not api.process_alive(pid):
        raise ProcessLookupError(f"no live process {pid}")
    if request == 0:
        return
    if request == GroupSignal.SIGKILL:
        handle = api.open_process(pid, PROCESS_TERMINATE)
        try:
            api.terminate_process(handle, WINDOWS_KILL_EXIT_CODE)
        finally:
            api.close(handle)
        return
    _graceful_stop(api, None, pid, {pid})


def _windows_release_group(process_group: int) -> dict[str, object] | None:
    with _GROUPS_LOCK:
        group = _GROUPS.pop(process_group, None)
    if group is None:
        return None
    api = _win32()
    survivors: int | None
    probe_error: str | None = None
    try:
        survivors = len(_live_members(api, group))
    except OSError as error:
        survivors, probe_error = None, str(error)
    try:
        peak = api.peak_working_set(group.leader)
    except OSError:
        peak = None
    if peak is not None:
        _CHILD_PEAK_WORKING_SET[0] = max(_CHILD_PEAK_WORKING_SET[0], peak)
    # KILL_ON_JOB_CLOSE: closing the last job handle kills any survivor.
    api.close(group.job)
    api.close(group.leader)
    record: dict[str, object] = {
        "mechanism": "windows-job-object",
        "job_limits": ["KILL_ON_JOB_CLOSE", "DIE_ON_UNHANDLED_EXCEPTION"],
        "creation_flags": ["CREATE_NEW_PROCESS_GROUP", "CREATE_SUSPENDED"]
        + ([] if group.console_shared else ["CREATE_NO_WINDOW"]),
        "inherited_error_mode": ["SEM_FAILCRITICALERRORS", "SEM_NOGPFAULTERRORBOX", "SEM_NOOPENFILEERRORBOX"],
        "console_shared": group.console_shared,
        "sigterm": "CTRL_BREAK_EVENT and WM_CLOSE",
        "sigkill": "TerminateJobObject",
        "stop_requests": list(group.stop_requests),
        # None (with release_probe_error) when the member list could not be read.
        "members_alive_at_release": survivors,
        "leader_peak_working_set_bytes": peak,
    }
    if probe_error is not None:
        record["release_probe_error"] = probe_error
    return record
