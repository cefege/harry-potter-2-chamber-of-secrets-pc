//! The importer's public entry point: [`import`] an [`ImportRequest`].
//!
//! This is what the `hp2_import` CLI runs, and what the game calls in-process on iOS and
//! Android, where an app cannot start a helper executable. The library never prints and
//! never exits: messages go to the caller's log sink and failures come back as
//! [`ImportError`].

use std::path::{Path, PathBuf};

use hp2_ini::Profile;

use crate::ImportError;
use crate::output::{Options, Progress, run_import_typed};
use crate::plan::LinkMode;

/// Where the retail game comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportSource {
    /// An installed game folder (the one containing `Maps`, `System` and `Textures`).
    Folder(PathBuf),
    /// A `.zip`, `.7z` or `.tar[.gz|.bz2|.xz]` archive of that folder. Needs the
    /// `archive` feature; without it the import fails with
    /// [`ImportError::ArchiveUnavailable`].
    Archive(PathBuf),
}

/// One import: the CLI's `--retail-root`|`--archive`, `--output`, `--profile`,
/// `--prototype-root`, `--link-mode` and `--check`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportRequest {
    /// The retail game to read.
    pub source: ImportSource,
    /// The data directory to install (replaced atomically if it already exists).
    pub output: PathBuf,
    /// Which overlay to build. The game only uses [`Profile::RetailOnly`].
    pub profile: Profile,
    /// The prototype root; required by [`Profile::Safe`] and [`Profile::Full`].
    pub prototype_root: Option<PathBuf>,
    /// How files are placed in `output`.
    pub link_mode: LinkMode,
    /// Only validate an existing `output`; write nothing.
    pub check_only: bool,
}

impl ImportRequest {
    /// The game's first-run import: `--profile retail-only` with the default link mode,
    /// the same options the desktop first run passes to `hp2_import`.
    pub fn retail_only(source: ImportSource, output: impl Into<PathBuf>) -> Self {
        Self {
            source,
            output: output.into(),
            profile: Profile::RetailOnly,
            prototype_root: None,
            link_mode: LinkMode::Auto,
            check_only: false,
        }
    }
}

fn utf8(what: &'static str, path: &Path) -> Result<String, ImportError> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| ImportError::NonUtf8Path { what, path: path.to_path_buf() })
}

/// Runs `request`. `progress`, when given, receives the file counts and is polled for
/// [`Progress::cancel_requested`]; `log` receives the importer's messages (today exactly
/// one on success: `"Import completed successfully.\n"`, the text the CLI prints).
///
/// # Errors
///
/// Returns [`ImportError`] when the request is invalid, the source is not the retail
/// game, an archive cannot be read (or this build cannot read archives), the import was
/// cancelled, or the output cannot be written. A failed import leaves any previous
/// output in place.
pub fn import(
    request: &ImportRequest,
    progress: Option<&Progress>,
    mut log: impl FnMut(&str),
) -> Result<(), ImportError> {
    let (retail_root, archive) = match &request.source {
        ImportSource::Folder(path) => (utf8("retail root", path)?, String::new()),
        ImportSource::Archive(path) => (String::new(), utf8("archive", path)?),
    };
    let prototype_root = match &request.prototype_root {
        Some(path) => utf8("prototype root", path)?,
        None => String::new(),
    };
    let options = Options {
        retail_root,
        archive,
        prototype_root,
        output: utf8("output", &request.output)?,
        profile: request.profile,
        link_mode: request.link_mode,
        check_only: request.check_only,
    };
    let message = run_import_typed(&options, progress)?;
    log(&message);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support::tempdir;
    use std::sync::atomic::Ordering;

    #[test]
    fn retail_only_matches_the_first_run_command_line() {
        let request = ImportRequest::retail_only(ImportSource::Folder("/games/hp2".into()), "/d");
        assert_eq!(request.profile, Profile::RetailOnly);
        assert_eq!(request.link_mode, LinkMode::Auto);
        assert_eq!(request.prototype_root, None);
        assert!(!request.check_only);
    }

    #[cfg(not(feature = "archive"))]
    #[test]
    fn an_archive_is_a_typed_error_without_the_archive_feature() {
        let dir = tempdir();
        let archive = dir.path().join("hp2.zip");
        std::fs::write(&archive, b"PK").unwrap();
        let request = ImportRequest::retail_only(ImportSource::Archive(archive), dir.path().join("out"));
        let mut logged = Vec::new();
        let error = import(&request, None, |line| logged.push(line.to_owned())).unwrap_err();
        assert_eq!(error, ImportError::ArchiveUnavailable);
        assert!(logged.is_empty());
        assert!(
            std::fs::read_dir(dir.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .eq([std::ffi::OsString::from("hp2.zip")]),
            "the archive staging directory is removed"
        );
    }

    #[test]
    fn a_missing_folder_fails_without_logging() {
        let dir = tempdir();
        let request = ImportRequest::retail_only(
            ImportSource::Folder(dir.path().join("missing")),
            dir.path().join("out"),
        );
        let mut logged = Vec::new();
        let error = import(&request, None, |line| logged.push(line.to_owned())).unwrap_err();
        assert!(matches!(error, ImportError::Failed(_)), "{error:?}");
        assert!(logged.is_empty());
    }

    #[test]
    fn a_folder_import_logs_the_cli_success_text() {
        let dir = crate::output::tests::complete_retail_only_fixture();
        let output = dir.path().join("out");
        let request = ImportRequest::retail_only(ImportSource::Folder(dir.path().join("retail")), &output);
        let progress = Progress::default();
        let mut logged = String::new();
        import(&request, Some(&progress), |line| logged.push_str(line)).unwrap();
        assert_eq!(logged, "Import completed successfully.\n");
        assert!(output.join("overlay-manifest.json").is_file());
        let total = progress.files_total.load(Ordering::Relaxed);
        assert!(total > 0);
        assert_eq!(progress.files_done.load(Ordering::Relaxed), total);
    }

    #[test]
    fn a_requested_cancel_is_typed() {
        let dir = crate::output::tests::complete_retail_only_fixture();
        let output = dir.path().join("out");
        let retail = dir.path().join("retail");
        let progress = Progress::default();
        progress.cancel_requested.store(true, Ordering::Relaxed);
        let request = ImportRequest::retail_only(ImportSource::Folder(retail), &output);
        let error = import(&request, Some(&progress), |_| {}).unwrap_err();
        assert_eq!(error, ImportError::Cancelled);
        assert!(!output.exists(), "a cancelled import installs nothing");
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_paths_are_typed_and_checked_in_cli_order() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let bad = PathBuf::from(OsStr::from_bytes(b"/tmp/\xff"));
        let mut request = ImportRequest::retail_only(ImportSource::Folder(bad.clone()), &bad);
        let error = import(&request, None, |_| {}).unwrap_err();
        assert_eq!(error.to_string(), "retail root path is not valid UTF-8");
        request.source = ImportSource::Folder("/ok".into());
        request.prototype_root = Some(bad.clone());
        let error = import(&request, None, |_| {}).unwrap_err();
        assert_eq!(error.to_string(), "prototype root path is not valid UTF-8");
        request.prototype_root = None;
        let error = import(&request, None, |_| {}).unwrap_err();
        assert_eq!(error, ImportError::NonUtf8Path { what: "output", path: bad });
    }
}
