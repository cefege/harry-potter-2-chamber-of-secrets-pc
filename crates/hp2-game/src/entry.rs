//! The game process: argument filtering, boot phases, the boot-time event bridge and
//! the exit code. `main` (desktop), `android_main` and the iOS driver enter here.
use crate::boot_services::BootHost;
#[cfg(not(target_os = "ios"))]
use hp2_launcher::boot;
use std::ffi::OsString;

pub(crate) fn arguments_without_seed() -> Vec<OsString> {
    let mut args = std::env::args_os();
    let mut retained = Vec::new();
    if let Some(program) = args.next() {
        retained.push(program);
    }
    for argument in args {
        if let Some(text) = argument.to_str()
            && let Some(seed) = text.strip_prefix("--rng-seed=")
        {
            unsafe {
                std::env::set_var("HP2_RNG_SEED", seed);
            }
            continue;
        }
        retained.push(argument);
    }
    retained
}

pub(crate) struct BootEventContext {
    pub(crate) host: *mut BootHost,
    pub(crate) error: Option<hp2_core::core_access::RuntimeError>,
}

pub(crate) unsafe fn boot_event(
    raw: *mut std::ffi::c_void,
    event: &hp2_platform::native_window::NativeEvent<()>,
) -> i32 {
    let context = raw.cast::<BootEventContext>();
    let host = unsafe { (*context).host };
    let result = match unsafe { (*host).owner.as_ref() } {
        Some(owner) => unsafe { hp2_engine::platform_owner::dispatch_native_event(owner.access(), event) },
        None => Ok(()),
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            unsafe { (*context).error = Some(error) };
            1
        }
    }
}

#[cfg(not(target_os = "ios"))]
fn run_boot_with_events(host: *mut BootHost, services: &boot::Hp2LauncherBootServices) -> Result<i32, i32> {
    let mut context = BootEventContext { host, error: None };
    // SAFETY: the host and context remain live for this synchronous scope.
    let (result, event_error) = unsafe {
        hp2_platform::native_window::with_event_callback(
            (&mut context as *mut BootEventContext).cast(),
            boot_event,
            || boot::run_after_launcher(services),
        )
    };
    if let Some(error) = context.error {
        unsafe { (*host).first_error = Some(error) };
    }
    result.and_then(|code| event_error.map_or(Ok(code), Err))
}

/// The desktop and Android process: `main`'s former body, ending in
/// `std::process::exit` with the boot host still alive (it is never dropped).
/// iOS runs the same phases from `ios_app` instead.
#[cfg(not(target_os = "ios"))]
pub(crate) fn run() -> ! {
    #[cfg(windows)]
    hp2_platform::windows_console::attach_parent_console();
    let trace_boot = std::env::var_os("HP2_BOOT_TRACE").is_some();
    if trace_boot {
        eprintln!("HP2_BOOT_TRACE entered main");
    }
    let args = arguments_without_seed();
    let Some(args) =
        args.iter().map(|argument| argument.to_str().map(str::to_owned)).collect::<Option<Vec<_>>>()
    else {
        eprintln!("hp2_game: command-line arguments must be valid UTF-8");
        std::process::exit(2);
    };
    let mut host = Box::new(BootHost::new(args));
    let services = host.services();
    if trace_boot {
        eprintln!("HP2_BOOT_TRACE initializing retail paths");
    }
    let initial = unsafe { boot::run_main(&services) };
    if trace_boot {
        eprintln!("HP2_BOOT_TRACE initial boot returned {initial:?}");
    }
    let (exit_code, run_finish_process) = match initial {
        Ok(Some(code)) => (code, false),
        Err(status) => (host.fail_status(status), false),
        Ok(None) => {
            if let Err(status) = unsafe { boot::run_boot_pre_try(&services) } {
                (host.fail_status(status), false)
            } else {
                let result = run_boot_with_events(&mut *host, &services);
                let code = result.unwrap_or_else(|status| host.fail_status(status));
                (code, true)
            }
        }
    };
    let teardown_failed = if run_finish_process {
        host.end_loop_scope();
        host.finish()
    } else {
        false
    };
    #[cfg(windows)]
    hp2_platform::game_controller::shutdown();
    #[cfg(target_os = "android")]
    hp2_platform::native_window::exit_process(boot::finish(teardown_failed, exit_code));
    #[cfg(not(target_os = "android"))]
    std::process::exit(boot::finish(teardown_failed, exit_code));
}
