//! Player-facing dialogs for Windows startup and fatal errors.
//!
//! The Windows game is a GUI-subsystem program, so its stderr diagnostics are invisible to a
//! player who started it from Explorer or a shortcut. These dialogs say the same things in
//! plain words. Automated runs (`HP2_BACKGROUND=1` or `HP2_ARTIFACT_DIR` set) skip them and
//! read stderr and the crash logs instead. The texts are built and tested on every platform.
use std::path::Path;

/// Whether a person is likely watching: not a background or artifact-collecting run.
#[cfg(windows)]
fn interactive() -> bool {
    !hp2_platform::background_mode()
        && std::env::var_os("HP2_ARTIFACT_DIR").is_none_or(|dir| dir.is_empty())
}

#[cfg(windows)]
const TITLE: &[u8] = b"Harry Potter and the Chamber of Secrets";

/// Explains a fatal error, naming the crash log when one was written.
#[cfg(windows)]
pub(crate) fn fatal_error(message: &str, log: Option<&Path>) {
    if interactive() {
        hp2_platform::message_box::show_simple_error(
            TITLE,
            fatal_error_text(message, log).as_bytes(),
        );
    }
}

/// Explains that no usable game data was found and how to import it.
#[cfg(windows)]
pub(crate) fn missing_data(args: &[&[u8]]) {
    if interactive() {
        let explicit = args
            .iter()
            .any(|arg| arg.to_ascii_lowercase().starts_with(b"-datadir"));
        let install = hp2_bootstrap_paths::bootstrap_paths::retail_install_dir();
        hp2_platform::message_box::show_simple_error(
            TITLE,
            missing_data_text(explicit, install.as_deref()).as_bytes(),
        );
    }
}

/// A path as Windows users write it.
fn display(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\")
}

fn fatal_error_text(message: &str, log: Option<&Path>) -> String {
    let mut text = format!("The game had to stop because of an error:\n\n{message}");
    if let Some(log) = log {
        text.push_str(&format!(
            "\n\nA crash log was saved to:\n{}\n\nPlease include it when you report the problem.",
            display(log)
        ));
    }
    text
}

fn missing_data_text(explicit_data_dir: bool, install: Option<&Path>) -> String {
    let opening = if explicit_data_dir {
        "The folder given with -datadir does not contain usable game data."
    } else {
        "Your copy of the game has not been imported yet."
    };
    let output = install.map_or_else(|| "<data folder>".to_owned(), display);
    format!(
        "{opening}\n\nImport the original PC game with hp2_import, which comes with this game. \
         Your game folder is the one containing Maps, System and Textures:\n\n\
         hp2_import --retail-root \"<your game folder>\" --profile retail-only --output \"{output}\""
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fatal_errors_name_the_crash_log_in_windows_spelling() {
        let text = fatal_error_text(
            "could not open game log: Access is denied.",
            Some(Path::new(
                "C:/Users/Zoë/AppData/Roaming/harry-potter-2/Logs/crash-1.log",
            )),
        );
        assert!(text.contains("could not open game log: Access is denied."));
        assert!(
            text.contains("C:\\Users\\Zoë\\AppData\\Roaming\\harry-potter-2\\Logs\\crash-1.log")
        );
        assert!(!fatal_error_text("boom", None).contains("crash log"));
    }

    #[test]
    fn missing_data_gives_the_import_command_for_the_install_folder() {
        let install = Path::new("C:\\Users\\Zoë\\AppData\\Local/Harry Potter 2/Data/Retail");
        let text = missing_data_text(false, Some(install));
        assert!(text.starts_with("Your copy of the game has not been imported yet."));
        assert!(text.ends_with(
            "--profile retail-only --output \"C:\\Users\\Zoë\\AppData\\Local\\Harry Potter 2\\Data\\Retail\""
        ));
        assert!(missing_data_text(true, None).starts_with("The folder given with -datadir"));
    }
}
