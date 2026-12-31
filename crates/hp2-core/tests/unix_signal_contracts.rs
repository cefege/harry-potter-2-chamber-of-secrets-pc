use hp2_core::unix_signal::{exit_requested, initialize, set_exit_requested};
#[cfg(unix)]
use std::os::{
    fd::{AsRawFd, FromRawFd, OwnedFd},
    unix::process::ExitStatusExt,
};
use std::{
    cell::Cell,
    process::{Command, Output},
};

fn child(mode: &str) -> Output {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "signal_child",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("HP2_SIGNAL_CONTRACT_CHILD", mode)
        .env_remove("HP2_RNG_SEED");
    // Console events must reach only the child, never the test runner. A new
    // console also works when the runner itself was started without a console.
    #[cfg(windows)]
    if matches!(mode, "ctrl-c" | "ctrl-break" | "second-different") {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
        command.creation_flags(CREATE_NEW_CONSOLE);
    }
    let output = command.output().unwrap();
    if let Some(directory) = std::env::var_os("HP2_ARTIFACT_DIR") {
        let path = std::path::PathBuf::from(directory);
        let mut log = output.stdout.clone();
        log.extend_from_slice(&output.stderr);
        std::fs::write(path.join(format!("unix-signal-{mode}.log")), log).unwrap();
    }
    output
}

/// Exit requests: SIGTERM, SIGHUP and SIGQUIT on Unix; on Windows the CRT's SIGTERM
/// and the console's Ctrl+C and Ctrl+Break events.
#[cfg(unix)]
const EXIT_MODES: [&str; 3] = ["term", "hup", "quit"];
#[cfg(windows)]
const EXIT_MODES: [&str; 3] = ["term", "ctrl-c", "ctrl-break"];

#[test]
fn exit_signals_return_through_live_rust_cleanup() {
    for mode in EXIT_MODES {
        let output = child(mode);
        assert!(output.status.success(), "{mode}: {output:?}");
    }
}

#[test]
fn repeated_exit_signals_preserve_forced_and_default_termination() {
    let different = child("second-different");
    assert_eq!(different.status.code(), Some(1), "{different:?}");
    let same = child("second-same");
    // The handler is reset before it runs, so the second identical signal takes the
    // default action: termination by SIGTERM, or the Windows CRT's `_exit(3)`.
    #[cfg(unix)]
    assert_eq!(same.status.signal(), Some(libc::SIGTERM), "{same:?}");
    #[cfg(windows)]
    assert_eq!(same.status.code(), Some(3), "{same:?}");
}

/// A fatal signal raised in the child: SIGTRAP on Unix; Windows has no SIGTRAP, and
/// its handler covers SIGABRT instead.
#[cfg(unix)]
const FATAL_MODE: &str = "fatal-trap";
#[cfg(windows)]
const FATAL_MODE: &str = "fatal-abort";

#[test]
fn fatal_signal_terminates_instead_of_recovering() {
    let output = child(FATAL_MODE);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
}

#[test]
fn closed_pipe_reports_epipe_without_requesting_exit() {
    let output = child("broken-pipe");
    assert!(output.status.success(), "{output:?}");
}

struct Cleanup<'a>(&'a Cell<u32>);
impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

#[test]
#[ignore = "fresh-process helper invoked by the signal contracts"]
fn signal_child() {
    let mode = std::env::var("HP2_SIGNAL_CONTRACT_CHILD").unwrap();
    // Observe the engine initializer's behavior, not dispositions this process
    // inherited from the test harness or its parents. Rust itself ignores SIGPIPE
    // on startup; Windows children inherit an "ignore Ctrl+C" flag.
    #[cfg(windows)]
    if matches!(mode.as_str(), "ctrl-c" | "ctrl-break" | "second-different") {
        console::process_ctrl_c();
    }
    unsafe {
        #[cfg(unix)]
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        initialize(libc::RAND_MAX as u32);
    }
    assert!(!exit_requested());
    match mode.as_str() {
        "term" | "hup" | "quit" | "ctrl-c" | "ctrl-break" => {
            let drops = Cell::new(0);
            {
                let _cleanup = Cleanup(&drops);
                request_exit(&mode);
                assert!(exit_requested());
            }
            assert_eq!(drops.get(), 1, "a signal skipped live Rust cleanup");
            set_exit_requested(false);
            assert!(
                !exit_requested(),
                "explicit session reset did not clear exit state"
            );
            println!("Rust cleanup count={} exit request reset", drops.get());
        }
        "second-different" => {
            #[cfg(unix)]
            unsafe {
                libc::raise(libc::SIGHUP);
                libc::raise(libc::SIGTERM);
            }
            #[cfg(windows)]
            {
                assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0);
                assert!(exit_requested());
                // The handler thread terminates the process; this wait never ends normally.
                console::generate(console::CTRL_BREAK_EVENT);
                console::wait_for(|| false);
            }
            panic!("second distinct exit signal returned");
        }
        "second-same" => unsafe {
            libc::raise(libc::SIGTERM);
            libc::raise(libc::SIGTERM);
            panic!("second identical exit signal returned");
        },
        #[cfg(unix)]
        "fatal-trap" => unsafe {
            libc::raise(libc::SIGTRAP);
            panic!("fatal signal returned");
        },
        #[cfg(windows)]
        "fatal-abort" => unsafe {
            libc::raise(libc::SIGABRT);
            panic!("fatal signal returned");
        },
        "broken-pipe" => broken_pipe_write(),
        _ => panic!("unknown signal contract child mode: {mode}"),
    }
}

/// Delivers the exit request named by `mode` and returns once it has been handled.
fn request_exit(mode: &str) {
    #[cfg(unix)]
    {
        let signal = match mode {
            "term" => libc::SIGTERM,
            "hup" => libc::SIGHUP,
            "quit" => libc::SIGQUIT,
            _ => panic!("not a Unix exit mode: {mode}"),
        };
        assert_eq!(unsafe { libc::raise(signal) }, 0);
    }
    #[cfg(windows)]
    {
        let event = match mode {
            "term" => {
                assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0);
                return;
            }
            "ctrl-c" => console::CTRL_C_EVENT,
            "ctrl-break" => console::CTRL_BREAK_EVENT,
            _ => panic!("not a Windows exit mode: {mode}"),
        };
        // Console handlers run on a thread the system creates; wait for the request.
        console::generate(event);
        console::wait_for(exit_requested);
    }
}

/// A write to a pipe whose reader is gone fails with the broken-pipe error; the
/// process keeps running and no exit is requested.
fn broken_pipe_write() {
    #[cfg(unix)]
    {
        let mut fds = [0; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let reader = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let writer = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        drop(reader);
        assert_eq!(
            unsafe { libc::write(writer.as_raw_fd(), b"x".as_ptr().cast(), 1) },
            -1
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::EPIPE)
        );
    }
    #[cfg(windows)]
    {
        use std::io::Write;
        let (reader, mut writer) = std::io::pipe().unwrap();
        drop(reader);
        let error = writer.write(b"x").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe, "{error:?}");
    }
    assert!(!exit_requested());
}

#[cfg(windows)]
mod console {
    use std::time::{Duration, Instant};

    pub const CTRL_C_EVENT: u32 = 0;
    pub const CTRL_BREAK_EVENT: u32 = 1;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
        fn GenerateConsoleCtrlEvent(event: u32, process_group: u32) -> i32;
    }

    /// Clears an inherited "ignore Ctrl+C" flag, the Windows counterpart of
    /// resetting an inherited signal disposition.
    pub fn process_ctrl_c() {
        // SAFETY: a null handler with FALSE only changes this process's Ctrl+C flag.
        assert_ne!(
            unsafe { SetConsoleCtrlHandler(None, 0) },
            0,
            "{}",
            std::io::Error::last_os_error()
        );
    }

    /// Sends `event` to every process attached to this child's own console.
    pub fn generate(event: u32) {
        // SAFETY: plain value arguments; group 0 is this console's processes.
        assert_ne!(
            unsafe { GenerateConsoleCtrlEvent(event, 0) },
            0,
            "{}",
            std::io::Error::last_os_error()
        );
    }

    pub fn wait_for(done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "console event was not handled");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
