//! Stage retail assets in an isolated test world.

use std::io;
use std::path::Path;

#[cfg(unix)]
pub(crate) fn stage(source: impl AsRef<Path>, destination: impl AsRef<Path>) -> io::Result<()> {
    std::os::unix::fs::symlink(source, destination)
}

#[cfg(windows)]
pub(crate) fn stage(source: impl AsRef<Path>, destination: impl AsRef<Path>) -> io::Result<()> {
    copy_asset(source.as_ref(), destination.as_ref())
}

// Ordinary fixture setup on Windows should not need symbolic-link privileges.
#[cfg(windows)]
fn copy_asset(source: &Path, destination: &Path) -> io::Result<()> {
    use std::fs;

    let kind = fs::symlink_metadata(source)?.file_type();
    if kind.is_dir() {
        fs::create_dir(destination)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_asset(&entry.path(), &destination.join(entry.file_name()))?;
        }
    } else if kind.is_file() {
        fs::copy(source, destination)?;
    } else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("expected a regular fixture asset: {}", source.display()),
        ));
    }
    Ok(())
}
