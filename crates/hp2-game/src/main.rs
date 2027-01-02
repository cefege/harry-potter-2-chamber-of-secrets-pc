// Players start the Windows game from Explorer or a shortcut: no console window. Console
// runs still see stderr (`windows_console`); unit tests keep the console subsystem.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(not(any(feature = "compiled-scripts", feature = "script-interpreter")))]
compile_error!("Enable either compiled-scripts or script-interpreter to build the game");

mod boot_services;
mod fire_probe;
mod first_run;
mod gate_reporters;
mod reporters;
mod runtime_trace;
#[cfg(any(windows, test))]
mod windows_dialogs;

mod entry;
#[cfg(target_os = "ios")]
mod ios_app;
mod main_loop_services;

fn main() {
    #[cfg(not(target_os = "ios"))]
    entry::run();
    #[cfg(target_os = "ios")]
    ios_app::run();
}
