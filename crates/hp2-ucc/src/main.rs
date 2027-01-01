use std::ffi::OsString;

#[cfg(not(any(feature = "script-interpreter", feature = "compiled-scripts")))]
compile_error!("hp2-ucc needs the script-interpreter (default) or compiled-scripts feature");

fn main() {
    let args = std::env::args_os().collect::<Vec<OsString>>();
    // The interpreter is the default, exactly as in hp2-game; the generated catalog
    // runs only when it is the sole backend built in.
    #[cfg(feature = "script-interpreter")]
    let status = hp2_engine::ucc_owner::run(args);
    #[cfg(all(feature = "compiled-scripts", not(feature = "script-interpreter")))]
    let status = hp2_engine::ucc_owner::run_compiled(args);
    std::process::exit(status);
}
