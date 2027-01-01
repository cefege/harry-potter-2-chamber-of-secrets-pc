//! The importer's typed failure, [`ImportError`].
//!
//! Its `Display` text is exactly the message the `hp2_import` CLI prints after
//! `hp2_import: ` on stderr, so converting an error back to text never changes what a
//! player or a parity check sees.

use std::fmt;
use std::path::PathBuf;

/// Why an import did not complete.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ImportError {
    /// A request path is not valid UTF-8; `what` names it ("retail root", "archive",
    /// "prototype root" or "output").
    NonUtf8Path {
        /// Which request path failed.
        what: &'static str,
        /// The rejected path.
        path: PathBuf,
    },
    /// The request names an archive, but this build has no archive reader (the
    /// `archive` feature is off, as on iOS and Android). Import the extracted folder.
    ArchiveUnavailable,
    /// The caller set [`crate::Progress::cancel_requested`] before the new data was
    /// installed; any previous output is left unchanged.
    Cancelled,
    /// Any other refusal or I/O failure, with the importer's message.
    Failed(String),
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonUtf8Path { what, .. } => write!(f, "{what} path is not valid UTF-8"),
            Self::ArchiveUnavailable => f.write_str(
                "Archives are not supported in this build; extract the archive and choose the folder.",
            ),
            Self::Cancelled => f.write_str("Import cancelled."),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ImportError {}

impl From<String> for ImportError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_is_the_cli_message() {
        assert_eq!(
            ImportError::NonUtf8Path { what: "retail root", path: PathBuf::new() }.to_string(),
            "retail root path is not valid UTF-8"
        );
        assert_eq!(
            ImportError::ArchiveUnavailable.to_string(),
            "Archives are not supported in this build; extract the archive and choose the folder."
        );
        assert_eq!(ImportError::Cancelled.to_string(), "Import cancelled.");
        assert_eq!(ImportError::from("x".to_owned()).to_string(), "x");
    }
}
