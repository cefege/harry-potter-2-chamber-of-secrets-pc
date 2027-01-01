//! First run: the player has not imported their copy of the game yet.
//!
//! Instead of an error, the game welcomes them, lets them pick their installed game folder (or an
//! archive of it) with the system's standard chooser, imports it with the `hp2_import` shipped
//! beside the game (the same importer and options the old launcher used: `retail-only` into the
//! folder the game reads), explains a wrong choice in plain words, and then continues straight
//! into the game.
//!
//! The flow is shared; each platform supplies the dialogs ([`Host`]):
//! - macOS: only inside `*.app/Contents/MacOS`, with AppKit alerts, the Finder chooser
//!   (`osascript`) and notifications while importing.
//! - Windows: when `hp2_import.exe` sits beside the game executable, with task dialogs, the
//!   standard Open dialog and a progress dialog (Cancel stops the importer). The importer runs
//!   without a console window and installs into `%LOCALAPPDATA%\Harry Potter 2\Data\Retail`.
//!
//! Elsewhere, and for command-line runs with `-datadir`, nothing changes. `HP2_FIRST_RUN_SOURCE`
//! stands in for the folder chooser in automated checks on every platform.
// Other platforms have no first-run host; the shared flow stays compiled and tested there.
#![cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
};

const TITLE: &str = "Harry Potter and the Chamber of Secrets";
const WELCOME: &str = "Welcome! To play, show the game where your copy of the original PC game is installed.\n\n\
                       It is copied once, into the game’s own folder, and you won’t be asked again.";
const BUTTONS: [&str; 3] = ["Choose Game Folder…", "Choose Archive…", "Quit"];
/// Index of "Quit" in [`BUTTONS`], also the answer to Esc or closing the dialog.
const QUIT: usize = 2;
/// File-name patterns for the archive chooser: every format `hp2_import --archive` accepts.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const ARCHIVE_PATTERNS: &str = "*.zip;*.7z;*.tar;*.tar.gz;*.tgz;*.tar.bz2;*.tbz2;*.tar.xz;*.txz";

/// What the player picked.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    Folder(PathBuf),
    Archive(PathBuf),
}

/// How an import attempt ended.
#[derive(Debug, PartialEq, Eq)]
enum Imported {
    Done,
    /// The player stopped it; back to the welcome.
    #[cfg_attr(
        not(windows),
        allow(dead_code, reason = "only the Windows progress dialog can cancel")
    )]
    Cancelled,
    /// The importer refused the source; carries its message.
    Failed(String),
}

/// The platform's dialogs and importer process.
trait Host {
    /// Shows `message` with [`BUTTONS`]; `None` when no dialog can be shown.
    fn choose(&mut self, message: &str) -> Option<usize>;
    /// The folder chooser; `None` when cancelled.
    fn pick_folder(&mut self) -> Option<PathBuf>;
    /// The archive chooser; `None` when cancelled.
    fn pick_archive(&mut self) -> Option<PathBuf>;
    /// Runs the importer with the platform's progress feedback.
    fn import(&mut self, source: &Source) -> Imported;
}

/// Whether startup should offer the import: no verified retail data was found and the player
/// did not name a data directory (`-datadir`, any case) on the command line.
pub(crate) fn wanted(data_ready: bool, args: &[&[u8]]) -> bool {
    !data_ready
        && !args
            .iter()
            .any(|arg| arg.to_ascii_lowercase().starts_with(b"-datadir"))
}

/// Walks the player through importing their game: `Some(true)` once data is installed,
/// `Some(false)` when they quit, `None` when this platform or installation has no first-run
/// import.
pub(crate) fn run() -> Option<bool> {
    platform::host().map(|mut host| walk(&mut host, || std::env::var_os("HP2_FIRST_RUN_SOURCE")))
}

/// The shared flow. `scripted` is read each time the player asks for the folder chooser.
fn walk(host: &mut impl Host, scripted: impl Fn() -> Option<OsString>) -> bool {
    let mut message = WELCOME.to_owned();
    loop {
        let choice = host.choose(&message);
        // `HP2_FIRST_RUN_SOURCE` stands in for the folder chooser in automated checks.
        let scripted = scripted().map(PathBuf::from);
        let source = match choice {
            Some(0) if scripted.is_some() => scripted.map(Source::Folder),
            Some(0) => host.pick_folder().map(Source::Folder),
            Some(1) => host.pick_archive().map(Source::Archive),
            _ => return false,
        };
        // Cancelled in the chooser: back to the welcome.
        let Some(source) = source else {
            message = WELCOME.to_owned();
            continue;
        };
        match host.import(&source) {
            Imported::Done => return true,
            Imported::Cancelled => message = WELCOME.to_owned(),
            Imported::Failed(error) => message = explain(&source, &error),
        }
    }
}

/// A friendly sentence for an importer failure; the importer's own reason follows as a detail.
fn explain(source: &Source, stderr: &str) -> String {
    let detail = stderr.trim().trim_start_matches("hp2_import:").trim();
    let what = match source {
        Source::Folder(path) => {
            format!("“{}” doesn’t look like the installed game.", path.display())
        }
        Source::Archive(path) => format!(
            "“{}” doesn’t look like an archive of the installed game.",
            path.display()
        ),
    };
    format!(
        "{what}\n\nChoose the folder where the game is installed: it contains the folders Maps, System and Textures. \
         The game CD or its installer will not work.\n\nDetails: {detail}"
    )
}

/// The importer shipped in `dir` (`hp2_import`, or `hp2_import.exe` on Windows).
fn importer_in(dir: &Path) -> PathBuf {
    dir.join(format!("hp2_import{}", std::env::consts::EXE_SUFFIX))
}

/// The pinned `hp2_import` command line for `source`, installing into `output`.
fn importer_command(importer: &Path, source: &Source, output: &Path) -> Command {
    let (flag, path) = match source {
        Source::Folder(path) => ("--retail-root", path),
        Source::Archive(path) => ("--archive", path),
    };
    let mut command = Command::new(importer);
    command
        .arg(flag)
        .arg(path)
        .args(["--profile", "retail-only", "--output"])
        .arg(output);
    command
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{BUTTONS, Host, Imported, QUIT, Source, TITLE, importer_command, importer_in};
    use std::{path::PathBuf, process::Command};

    /// The executable's folder when running from an app bundle.
    fn bundle_dir() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?.to_path_buf();
        dir.to_string_lossy()
            .contains(".app/Contents/MacOS")
            .then_some(dir)
    }

    /// Where the game looks for imported data (`hp2-bootstrap-paths`).
    fn data_dir() -> Option<PathBuf> {
        Some(
            PathBuf::from(std::env::var_os("HOME")?)
                .join("Library/Application Support/Harry Potter 2/Data/Retail"),
        )
    }

    /// Runs an AppleScript and returns its trimmed output, or `None` if it failed or was cancelled.
    fn osascript(script: &str) -> Option<String> {
        let output = Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(script)
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    fn notify(text: &str) {
        let _ = osascript(&format!(
            "display notification {} with title {}",
            quoted(text),
            quoted(TITLE)
        ));
    }

    pub(super) fn quoted(text: &str) -> String {
        format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
    }

    pub(super) struct AppBundle {
        dir: PathBuf,
        output: PathBuf,
    }

    pub(super) fn host() -> Option<AppBundle> {
        Some(AppBundle {
            dir: bundle_dir()?,
            output: data_dir()?,
        })
    }

    impl Host for AppBundle {
        fn choose(&mut self, message: &str) -> Option<usize> {
            hp2_platform::message_box::choose(TITLE, message, &BUTTONS, QUIT)
        }

        fn pick_folder(&mut self) -> Option<PathBuf> {
            osascript("POSIX path of (choose folder with prompt \"Choose your installed Harry Potter and the Chamber of Secrets folder (the one containing Maps, System and Textures)\")")
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
        }

        fn pick_archive(&mut self) -> Option<PathBuf> {
            osascript("POSIX path of (choose file with prompt \"Choose a .zip, .7z or .tar archive of your installed game folder\")")
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
        }

        fn import(&mut self, source: &Source) -> Imported {
            notify("Importing your game. This can take a minute…");
            let result = match importer_command(&importer_in(&self.dir), source, &self.output)
                .output()
            {
                Ok(result) => result,
                Err(e) => return Imported::Failed(format!("the importer could not start: {e}")),
            };
            if result.status.success() {
                notify("Your game is ready. Enjoy!");
                Imported::Done
            } else {
                Imported::Failed(String::from_utf8_lossy(&result.stderr).into_owned())
            }
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::{
        ARCHIVE_PATTERNS, BUTTONS, Host, Imported, QUIT, Source, TITLE, importer_command,
        importer_in,
    };
    use hp2_platform::file_dialog::{self, FileType};
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::Stdio;
    use std::thread::JoinHandle;

    /// `CREATE_NO_WINDOW`: the console importer must not flash a console window.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const FOLDER_PROMPT: &str = "Choose your installed Harry Potter and the Chamber of Secrets folder (the one containing Maps, System and Textures)";
    const ARCHIVE_PROMPT: &str = "Choose a .zip, .7z or .tar archive of your installed game folder";
    const IMPORTING: &str = "Importing your game. This can take a minute…";

    pub(super) struct Installation {
        importer: PathBuf,
        output: PathBuf,
    }

    /// Offered when the importer ships beside the game executable.
    pub(super) fn host() -> Option<Installation> {
        let exe = std::env::current_exe().ok()?;
        let importer = importer_in(exe.parent()?);
        let output = hp2_bootstrap_paths::bootstrap_paths::retail_install_dir()?;
        importer
            .is_file()
            .then_some(Installation { importer, output })
    }

    /// A chooser that cannot open is reported and treated like Cancel.
    fn chosen(result: Result<Option<PathBuf>, String>) -> Option<PathBuf> {
        result.unwrap_or_else(|error| {
            eprintln!("hp2_game: {error}");
            None
        })
    }

    fn drain(pipe: Option<impl Read + Send + 'static>) -> Option<JoinHandle<Vec<u8>>> {
        let mut pipe = pipe?;
        std::thread::Builder::new()
            .name("hp2-import-output".into())
            .spawn(move || {
                let mut bytes = Vec::new();
                let _ = pipe.read_to_end(&mut bytes);
                bytes
            })
            .ok()
    }

    impl Host for Installation {
        fn choose(&mut self, message: &str) -> Option<usize> {
            hp2_platform::message_box::choose(TITLE, message, &BUTTONS, QUIT)
        }

        fn pick_folder(&mut self) -> Option<PathBuf> {
            chosen(file_dialog::pick_folder(FOLDER_PROMPT))
        }

        fn pick_archive(&mut self) -> Option<PathBuf> {
            let types = [
                FileType {
                    label: "Game archives (.zip, .7z, .tar)",
                    patterns: ARCHIVE_PATTERNS,
                },
                FileType {
                    label: "All files",
                    patterns: "*.*",
                },
            ];
            chosen(file_dialog::pick_file(ARCHIVE_PROMPT, &types))
        }

        fn import(&mut self, source: &Source) -> Imported {
            let mut command = importer_command(&self.importer, source, &self.output);
            command
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = match command.spawn() {
                Ok(child) => child,
                Err(e) => return Imported::Failed(format!("the importer could not start: {e}")),
            };
            // Read both pipes so a chatty importer never blocks on a full pipe.
            let stdout = drain(child.stdout.take());
            let stderr = drain(child.stderr.take());
            let mut status = None;
            let shown = hp2_platform::task_dialog::progress(TITLE, IMPORTING, &mut || match child
                .try_wait()
            {
                Ok(None) => false,
                Ok(Some(exit)) => {
                    status = Some(Ok(exit));
                    true
                }
                Err(error) => {
                    status = Some(Err(error));
                    true
                }
            });
            if shown == Some(false) {
                // Cancelled: stop the importer; the next start offers the import again.
                let _ = child.kill();
                let _ = child.wait();
                return Imported::Cancelled;
            }
            // Without a task dialog, wait silently.
            let status = status.unwrap_or_else(|| child.wait());
            let _ = stdout.map(JoinHandle::join);
            let stderr = stderr
                .and_then(|reader| reader.join().ok())
                .unwrap_or_default();
            match status {
                Ok(status) if status.success() => Imported::Done,
                Ok(_) => Imported::Failed(String::from_utf8_lossy(&stderr).into_owned()),
                Err(e) => Imported::Failed(format!("the importer stopped unexpectedly: {e}")),
            }
        }
    }
}

/// iOS and Android cannot start a helper executable, so the mobile first run imports
/// in-process through the `hp2_import` library with the same options as the desktop
/// command line (`retail-only`, default link mode). The library is built without the
/// `archive` feature there: an archive source fails with a message asking for the folder.
/// The mobile dialogs ([`Host`]) are not wired yet; their `import` calls this.
#[cfg(any(target_os = "ios", target_os = "android"))]
mod in_process {
    use super::{Imported, Source};
    use hp2_import::{ImportError, ImportRequest, ImportSource, Progress, import};
    use std::path::Path;

    /// Imports `source` into `output`; `progress` reports file counts and carries the
    /// player's cancel request.
    pub(super) fn run(source: &Source, output: &Path, progress: Option<&Progress>) -> Imported {
        let source = match source {
            Source::Folder(path) => ImportSource::Folder(path.clone()),
            Source::Archive(path) => ImportSource::Archive(path.clone()),
        };
        match import(&ImportRequest::retail_only(source, output), progress, |_| {}) {
            Ok(()) => Imported::Done,
            Err(ImportError::Cancelled) => Imported::Cancelled,
            Err(error) => Imported::Failed(error.to_string()),
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    /// No first-run import outside the macOS app and Windows installations.
    pub(super) fn host() -> Option<std::convert::Infallible> {
        None
    }

    impl super::Host for std::convert::Infallible {
        fn choose(&mut self, _: &str) -> Option<usize> {
            match *self {}
        }
        fn pick_folder(&mut self) -> Option<std::path::PathBuf> {
            match *self {}
        }
        fn pick_archive(&mut self) -> Option<std::path::PathBuf> {
            match *self {}
        }
        fn import(&mut self, _: &super::Source) -> super::Imported {
            match *self {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn errors_are_explained_in_plain_words_with_the_detail_last() {
        let text = explain(
            &Source::Folder(PathBuf::from("/Volumes/HP2")),
            "hp2_import: missing Old textures directory under /Volumes/HP2/Textures\n",
        );
        assert!(text.starts_with("“/Volumes/HP2” doesn’t look like the installed game."));
        assert!(text.contains("Maps, System and Textures"));
        assert!(
            text.ends_with("Details: missing Old textures directory under /Volumes/HP2/Textures")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn applescript_strings_are_escaped() {
        assert_eq!(
            platform::quoted(r#"say "hi" \ bye"#),
            r#""say \"hi\" \\ bye""#
        );
    }

    #[test]
    fn import_is_offered_only_without_data_and_without_an_explicit_data_dir() {
        assert!(wanted(false, &[b"hp2_game_rust"]));
        assert!(
            !wanted(true, &[b"hp2_game_rust"]),
            "verified data is already installed"
        );
        assert!(!wanted(
            false,
            &[b"hp2_game_rust", b"-datadir=C:/Games/HP2"]
        ));
        assert!(
            !wanted(false, &[b"-DataDir", b"/srv/hp2"]),
            "the flag is case-insensitive"
        );
        assert!(
            wanted(false, &[b"-windowed", b"datadir"]),
            "only the flag counts"
        );
    }

    #[test]
    fn the_importer_command_line_is_the_pinned_contract() {
        let output = Path::new("/data/Retail");
        let args = |source: &Source| {
            importer_command(Path::new("hp2_import"), source, output)
                .get_args()
                .map(|arg| arg.to_os_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            args(&Source::Folder(PathBuf::from("C:/Games/Harry Potter 2"))),
            [
                "--retail-root",
                "C:/Games/Harry Potter 2",
                "--profile",
                "retail-only",
                "--output",
                "/data/Retail"
            ]
        );
        assert_eq!(
            args(&Source::Archive(PathBuf::from("/Users/Zoë/hp2.7z"))),
            [
                "--archive",
                "/Users/Zoë/hp2.7z",
                "--profile",
                "retail-only",
                "--output",
                "/data/Retail"
            ]
        );
        let importer = importer_in(Path::new("/Applications/HarryPotter2.app/Contents/MacOS"));
        let expected = if cfg!(windows) {
            "hp2_import.exe"
        } else {
            "hp2_import"
        };
        assert_eq!(importer.file_name().unwrap(), expected);
    }

    #[test]
    fn the_archive_chooser_offers_every_format_the_importer_reads() {
        // `hp2-import/src/archive.rs` `extract`'s supported list.
        for extension in [
            ".7z", ".zip", ".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz",
        ] {
            assert!(
                ARCHIVE_PATTERNS
                    .split(';')
                    .any(|pattern| pattern == format!("*{extension}")),
                "{extension}"
            );
        }
    }

    /// A scripted player: answers from queues and records what the flow asked for.
    #[derive(Default)]
    struct Player {
        choices: VecDeque<Option<usize>>,
        folders: VecDeque<Option<PathBuf>>,
        imports: VecDeque<Imported>,
        shown: Vec<String>,
        imported: Vec<Source>,
    }

    impl Host for Player {
        fn choose(&mut self, message: &str) -> Option<usize> {
            self.shown.push(message.to_owned());
            self.choices.pop_front().expect("unexpected dialog")
        }
        fn pick_folder(&mut self) -> Option<PathBuf> {
            self.folders.pop_front().expect("unexpected folder chooser")
        }
        fn pick_archive(&mut self) -> Option<PathBuf> {
            Some(PathBuf::from("/archives/hp2.zip"))
        }
        fn import(&mut self, source: &Source) -> Imported {
            self.imported.push(source.clone());
            self.imports.pop_front().expect("unexpected import")
        }
    }

    #[test]
    fn a_wrong_folder_is_explained_and_a_retry_succeeds() {
        let mut player = Player {
            choices: [Some(0), Some(0)].into(),
            folders: [
                Some(PathBuf::from("/cd")),
                Some(PathBuf::from("/games/hp2")),
            ]
            .into(),
            imports: [
                Imported::Failed("hp2_import: not a game".into()),
                Imported::Done,
            ]
            .into(),
            ..Player::default()
        };
        assert!(walk(&mut player, || None));
        assert_eq!(player.shown[0], WELCOME);
        assert!(
            player.shown[1].starts_with("“/cd” doesn’t look like the installed game.")
                && player.shown[1].ends_with("Details: not a game")
        );
        assert_eq!(
            player.imported,
            [
                Source::Folder("/cd".into()),
                Source::Folder("/games/hp2".into())
            ]
        );
    }

    #[test]
    fn cancelling_a_chooser_or_the_import_returns_to_the_welcome() {
        let mut player = Player {
            choices: [Some(0), Some(1), Some(QUIT)].into(),
            folders: [None].into(),
            imports: [Imported::Cancelled].into(),
            ..Player::default()
        };
        assert!(!walk(&mut player, || None), "Quit leaves without data");
        assert_eq!(player.shown, [WELCOME, WELCOME, WELCOME]);
        assert_eq!(
            player.imported,
            [Source::Archive("/archives/hp2.zip".into())]
        );
    }

    #[test]
    fn closing_the_welcome_or_having_no_dialog_quits() {
        for answer in [None, Some(QUIT)] {
            let mut player = Player {
                choices: [answer].into(),
                ..Player::default()
            };
            assert!(!walk(&mut player, || None));
            assert!(player.imported.is_empty());
        }
    }

    #[test]
    fn the_scripted_source_replaces_only_the_folder_chooser() {
        let mut player = Player {
            choices: [Some(0)].into(),
            imports: [Imported::Done].into(),
            ..Player::default()
        };
        assert!(walk(&mut player, || Some("/scripted/hp2".into())));
        assert_eq!(player.imported, [Source::Folder("/scripted/hp2".into())]);
        let mut player = Player {
            choices: [Some(1)].into(),
            imports: [Imported::Done].into(),
            ..Player::default()
        };
        assert!(walk(&mut player, || Some("/scripted/hp2".into())));
        assert_eq!(
            player.imported,
            [Source::Archive("/archives/hp2.zip".into())],
            "the archive chooser still runs"
        );
    }
}
