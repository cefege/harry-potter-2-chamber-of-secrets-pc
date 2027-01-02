//! iOS and Android entry symbols for the game; empty on every other target.
//!
//! The game itself is `hp2-game`'s library (the same modules as `hp2_game_rust`).
//! This crate only gives the phone build systems the artifact kind they load.

/// Called by android-activity's NativeActivity glue on its game thread.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: hp2_game::AndroidApp) {
    hp2_game::android_main(app)
}

/// Called from the Xcode app's `main` (`int main(void) { hp2_ios_main(); }`) on the
/// main thread. Never returns: UIKit owns the thread until the process exits.
#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn hp2_ios_main() -> ! {
    hp2_game::ios_main()
}
