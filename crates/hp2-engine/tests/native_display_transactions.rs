//! Main-thread native window regression tests. Each case gets its own event loop process.
use hp2_engine::camera_owner::sdl_display_exec::tests as display;
use hp2_engine::stock_resolution_transaction::tests as transaction;

fn main() {
    let mut args = std::env::args().skip(1);
    if let Some(case) = args.next() {
        match case.as_str() {
            "menu" => display::player_console_command_reaches_sdl_menu_queries(),
            "failure" => display::preview_failure_keeps_confirmed_client_and_disk_and_queues_rollback(),
            "confirmation" => display::preview_confirmation_atomically_commits_config_only_on_yes(),
            "resize" => display::resize_before_yes_schedules_restore_and_preserves_confirmed_settings(),
            "fullscreen" => {
                display::fullscreen_conflict_is_blocked_and_external_change_restores_original_mode()
            }
            "retail" => transaction::retail_timeout_scope_restores_deferred_request_after_script_error(),
            _ => panic!("unknown native display test: {case}"),
        }
        return;
    }
    let executable = std::env::current_exe().expect("native display test executable");
    for case in ["menu", "failure", "confirmation", "resize", "fullscreen"] {
        let status =
            std::process::Command::new(&executable).arg(case).status().expect("starting native display test");
        assert!(status.success(), "native display test {case} failed: {status}");
    }
}
