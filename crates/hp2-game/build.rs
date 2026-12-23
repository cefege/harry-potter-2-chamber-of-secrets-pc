fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        // The game loads retail maps on the main thread. The default MSVC
        // reserve is only 1 MiB; Startup.unr overflows it during level loading.
        println!("cargo::rustc-link-arg-bin=hp2_game_rust=/STACK:16777216");
    }
}
