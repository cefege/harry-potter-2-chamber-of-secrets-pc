//! iOS: the desktop process (`entry::run`) split across winit `run_app` callbacks.
//!
//! winit's iOS backend cannot pump events from a blocking loop, so the platform's
//! `native_window::run_app` owns the `ApplicationHandler` (it must feed the same
//! private event registry and queue the desktop pump feeds) and calls this
//! `AppLifecycle`:
//!
//! * `start` (first `resumed`): `entry::run` up to the main loop — arguments, boot
//!   host, `run_main`, `run_boot_pre_try`, the boot event bridge,
//!   `boot::run_before_main_loop` — then the `RunMainLoop` leaf's
//!   `main_loop_services::run` up to its first loop condition (`SteppedLoop::begin`).
//! * `step` (each `about_to_wait`): one loop condition and NativeFrame
//!   (`SteppedLoop::step`). When the loop is over it completes the leaf
//!   (`SteppedLoop::end`, `BootHost::leaf_status`), `boot::run_after_main_loop` and
//!   the end of `run_boot_with_events`, in that order.
//! * `finish`: `entry::run`'s teardown; the platform then calls `std::process::exit`
//!   with the code, as `entry::run` does.
use crate::boot_services::BootHost;
use crate::entry::{arguments_without_seed, boot_event, BootEventContext};
use crate::main_loop_services::SteppedLoop;
use hp2_core::core_access::RuntimeResult;
use hp2_launcher::boot::{self, Hp2LauncherBootServices};
use hp2_platform::native_window::{self, AppLifecycle, EventCallbackScope, StepOutcome};

/// Starts UIKit. Never returns: the process ends in `std::process::exit`.
pub(crate) fn run() -> ! {
    match native_window::run_app(IosGame::default()) {
        Ok(never) => match never {},
        Err(error) => {
            eprintln!("hp2_game: {error}");
            std::process::exit(1);
        }
    }
}

/// The state `entry::run` keeps in locals and nested scopes.
///
/// It is never dropped once `start` has run: like `entry::run`, the process exits
/// with the boot host alive. The event-bridge guards are still declared before what
/// they point at so an unexpected drop restores a bridge before freeing its context:
/// the main loop's bridge (inside `main_loop`) nests inside the boot bridge.
#[derive(Default)]
struct IosGame {
    main_loop: Option<SteppedLoop>,
    boot_events: Option<EventCallbackScope>,
    boot_context: Option<Box<BootEventContext>>,
    services: Option<Hp2LauncherBootServices>,
    host: Option<Box<BootHost>>,
    /// `entry::run`'s `(exit_code, run_finish_process)`, once boot is over.
    outcome: Option<(i32, bool)>,
}

impl IosGame {
    fn host(&mut self) -> *mut BootHost {
        let host = self.host.as_mut().expect("boot host exists after start");
        &mut **host
    }

    fn services(&self) -> Hp2LauncherBootServices {
        self.services.expect("boot services exist after start")
    }

    /// `run_boot_with_events` up to its `RunMainLoop` leaf.
    fn boot_with_events(&mut self) {
        let host = self.host();
        let mut context = Box::new(BootEventContext { host, error: None });
        // SAFETY: the host and the boxed context stay alive, at fixed addresses,
        // until `complete_boot` drops this guard.
        let scope = unsafe { EventCallbackScope::enter((&mut *context as *mut BootEventContext).cast(), boot_event) };
        self.boot_context = Some(context);
        self.boot_events = Some(scope);
        let services = self.services();
        match unsafe { boot::run_before_main_loop(&services) } {
            Err(status) => self.complete_boot(Err(status)),
            Ok(None) => {
                let result = unsafe { boot::run_after_main_loop(&services) };
                self.complete_boot(result);
            }
            Ok(Some(arguments)) => {
                // `invoke` runs the RunMainLoop leaf under catch_unwind.
                let begun = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    SteppedLoop::begin(host, arguments.test_ticks, arguments.fixed_delta_seconds)
                }));
                match begun {
                    Ok(main_loop) => self.main_loop = Some(main_loop),
                    Err(panic) => self.complete_main_loop_leaf(Err(panic)),
                }
            }
        }
    }

    /// The RunMainLoop leaf's return through `invoke` and `checked`, then the rest of
    /// `run_after_launcher`.
    fn complete_main_loop_leaf(&mut self, result: std::thread::Result<RuntimeResult<()>>) {
        let status = unsafe { BootHost::leaf_status(self.host(), result) };
        let services = self.services();
        let result = if status != 0 { Err(status) } else { unsafe { boot::run_after_main_loop(&services) } };
        self.complete_boot(result);
    }

    /// The end of `run_boot_with_events` and of `entry::run`'s boot `match`.
    fn complete_boot(&mut self, result: Result<i32, i32>) {
        let event_error = self.boot_events.as_ref().and_then(EventCallbackScope::error);
        drop(self.boot_events.take());
        let context = self.boot_context.take().expect("boot event context exists while booting");
        let host = self.host();
        if let Some(error) = context.error {
            unsafe { (*host).first_error = Some(error) };
        }
        let result = result.and_then(|code| event_error.map_or(Ok(code), Err));
        let code = result.unwrap_or_else(|status| unsafe { (*host).fail_status(status) });
        self.outcome = Some((code, true));
    }
}

impl AppLifecycle for IosGame {
    fn start(&mut self) -> StepOutcome {
        let trace_boot = std::env::var_os("HP2_BOOT_TRACE").is_some();
        if trace_boot {
            eprintln!("HP2_BOOT_TRACE entered main");
        }
        // MOBILE: an app launched from the home screen has no arguments; TESTTICKS,
        // fixed-dt, --mod and the data-directory override need another source.
        let args = arguments_without_seed();
        let Some(args) = args
            .iter()
            .map(|argument| argument.to_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
        else {
            eprintln!("hp2_game: command-line arguments must be valid UTF-8");
            std::process::exit(2);
        };
        let mut host = Box::new(BootHost::new(args));
        let services = host.services();
        self.services = Some(services);
        self.host = Some(host);
        if trace_boot {
            eprintln!("HP2_BOOT_TRACE initializing retail paths");
        }
        let initial = unsafe { boot::run_main(&services) };
        if trace_boot {
            eprintln!("HP2_BOOT_TRACE initial boot returned {initial:?}");
        }
        let host = self.host();
        match initial {
            Ok(Some(code)) => self.outcome = Some((code, false)),
            Err(status) => self.outcome = Some((unsafe { (*host).fail_status(status) }, false)),
            Ok(None) => {
                if let Err(status) = unsafe { boot::run_boot_pre_try(&services) } {
                    self.outcome = Some((unsafe { (*host).fail_status(status) }, false));
                } else {
                    self.boot_with_events();
                }
            }
        }
        if self.outcome.is_some() { StepOutcome::Exit } else { StepOutcome::Continue }
    }

    /// A panic here is not caught: on desktop the frame runs inside the extern "C"
    /// NativeState scope, where a panic aborts the process, and the same holds for
    /// winit's Objective-C callback frames.
    fn step(&mut self) -> StepOutcome {
        let Some(main_loop) = self.main_loop.as_mut() else { return StepOutcome::Exit };
        if main_loop.step() {
            return StepOutcome::Continue;
        }
        let main_loop = self.main_loop.take().expect("main loop checked above");
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| main_loop.end()));
        self.complete_main_loop_leaf(ended);
        StepOutcome::Exit
    }

    /// iOS terminating the app is the desktop SIGTERM: the loop's IsRequestingExit
    /// read sees it and the next step ends the loop normally.
    fn request_exit(&mut self) {
        hp2_core::unix_signal::set_exit_requested(true);
    }

    fn finish(&mut self) -> i32 {
        let (exit_code, run_finish_process) = self.outcome.expect("finish follows a completed boot");
        let teardown_failed = if run_finish_process {
            let host = self.host();
            unsafe {
                (*host).end_loop_scope();
                (*host).finish()
            }
        } else {
            false
        };
        boot::finish(teardown_failed, exit_code)
    }
}
