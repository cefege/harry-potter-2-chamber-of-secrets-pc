// Players start the Windows game from Explorer or a shortcut: no console window. Console
// runs still see stderr (`windows_console`); unit tests keep the console subsystem.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(not(any(feature = "compiled-scripts", feature = "script-interpreter")))]
compile_error!("Enable either compiled-scripts or script-interpreter to build the game");

mod first_run;
mod boot_services;
mod fire_probe;
mod gate_reporters;
mod reporters;
mod runtime_trace;
#[cfg(any(windows, test))]
mod windows_dialogs;

mod main_loop_services;
use boot_services::BootHost;
use hp2_launcher::boot;
use std::ffi::OsString;

fn arguments_without_seed() -> Vec<OsString> {
    let mut args = std::env::args_os();
    let mut retained = Vec::new();
    if let Some(program) = args.next() {
        retained.push(program);
    }
    for argument in args {
        if let Some(text) = argument.to_str() {
            if let Some(seed) = text.strip_prefix("--rng-seed=") {
                unsafe {
                    std::env::set_var("HP2_RNG_SEED", seed);
                }
                continue;
            }
        }
        retained.push(argument);
    }
    retained
}

struct BootEventContext {
    host: *mut BootHost,
    error: Option<hp2_core::core_access::RuntimeError>,
}

unsafe fn boot_event(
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

fn main() {
    #[cfg(windows)]
    hp2_platform::windows_console::attach_parent_console();
    let trace_boot = std::env::var_os("HP2_BOOT_TRACE").is_some();
    if trace_boot {
        eprintln!("HP2_BOOT_TRACE entered main");
    }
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
    std::process::exit(boot::finish(teardown_failed, exit_code));
}
