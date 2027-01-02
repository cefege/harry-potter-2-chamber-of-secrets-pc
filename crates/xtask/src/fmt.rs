//! `cargo xtask fmt`: rustfmt for the hand-written crates only.
//!
//! The generated `hp2-script-aot*` crates are never formatted, so they are left out of
//! the `cargo fmt -p` selection. Generated modules inside hand-written crates (files
//! whose first line carries an `@generated` marker) are kept out by `#[rustfmt::skip]`
//! on their `mod` declarations: the pinned stable rustfmt ignores the nightly-only
//! `ignore` option. Before rustfmt runs, every such module is checked to be declared
//! that way, so a missing attribute fails instead of silently reformatting generated code.

use std::path::{Path, PathBuf};

use crate::{Result, Step};

/// Whether `cargo xtask fmt` reports or applies formatting changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Print the diff rustfmt would apply and fail if there is one.
    Check,
    /// Rewrite the files in place.
    Write,
}

/// The `cargo fmt` invocation for `packages` in `mode`.
pub(crate) fn step(packages: &[String], mode: Mode) -> Step {
    let mut step = Step::new("cargo", &["fmt"]);
    for package in packages {
        step.args.extend(["-p".to_owned(), package.clone()]);
    }
    if mode == Mode::Check {
        step.args.extend(["--".to_owned(), "--check".to_owned()]);
    }
    step
}

/// Whether `source` declares `mod <module>;` with `#[rustfmt::skip]` among the
/// attributes and comments directly above it. `None` when there is no such declaration.
pub(crate) fn declaration_is_skipped(source: &str, module: &str) -> Option<bool> {
    let lines: Vec<&str> = source.lines().collect();
    let index = lines.iter().position(|line| declares(line, module))?;
    let skipped = lines[..index]
        .iter()
        .rev()
        .map(|line| line.trim())
        .take_while(|line| line.starts_with("#[") || line.starts_with("//"))
        .any(|line| line == "#[rustfmt::skip]");
    Some(skipped)
}

/// `[pub[(...)]] mod <module>;` on one line.
fn declares(line: &str, module: &str) -> bool {
    let mut rest = line.trim();
    if let Some(after) = rest.strip_prefix("pub") {
        rest = after.trim_start();
        if rest.starts_with('(') {
            match rest.find(')') {
                Some(close) => rest = rest[close + 1..].trim_start(),
                None => return false,
            }
        }
    }
    rest.strip_prefix("mod")
        .filter(|after| after.starts_with(char::is_whitespace))
        .and_then(|after| after.trim().strip_suffix(';'))
        .is_some_and(|name| name.trim() == module)
}

/// Files that can declare `path` as a module: `mod.rs`, `lib.rs` or `main.rs` beside
/// it, or `<dir>.rs` next to its directory.
fn parent_candidates(path: &Path) -> Vec<PathBuf> {
    let Some(dir) = path.parent() else { return Vec::new() };
    let mut candidates: Vec<PathBuf> =
        ["mod.rs", "lib.rs", "main.rs"].iter().map(|name| dir.join(name)).collect();
    if let (Some(up), Some(name)) = (dir.parent(), dir.file_name()) {
        candidates.push(up.join(format!("{}.rs", name.to_string_lossy())));
    }
    candidates.retain(|candidate| candidate != path);
    candidates
}

fn rust_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name != "target") {
                rust_files(&path, files)?;
            }
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
    Ok(())
}

/// Generated modules in `crate_dirs` that rustfmt would format: each entry names the
/// file and why (no `#[rustfmt::skip]` on its declaration, or no declaration found).
pub(crate) fn unskipped_generated_modules(root: &Path, crate_dirs: &[String]) -> Result<Vec<String>> {
    let mut problems = Vec::new();
    for crate_dir in crate_dirs {
        let mut files = Vec::new();
        rust_files(&root.join(crate_dir), &mut files)?;
        files.sort();
        for file in files {
            let text = std::fs::read_to_string(&file)?;
            if !text.lines().next().is_some_and(|first| first.contains("@generated")) {
                continue;
            }
            let shown = file.strip_prefix(root).unwrap_or(&file).display().to_string();
            let Some(module) = file.file_stem().map(|stem| stem.to_string_lossy().into_owned()) else {
                continue;
            };
            let mut verdict = None;
            for candidate in parent_candidates(&file) {
                if let Ok(parent) = std::fs::read_to_string(&candidate)
                    && let Some(skipped) = declaration_is_skipped(&parent, &module)
                {
                    verdict = Some(skipped);
                    break;
                }
            }
            match verdict {
                Some(true) => {}
                Some(false) => problems.push(format!("{shown}: its `mod {module};` lacks #[rustfmt::skip]")),
                None => problems.push(format!("{shown}: no `mod {module};` declaration found beside it")),
            }
        }
    }
    Ok(problems)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_attribute_must_sit_on_the_declaration() {
        let source =
            "// Generated: never rustfmt.\n#[rustfmt::skip]\npub mod generated_registry;\npub mod object;\n";
        assert_eq!(declaration_is_skipped(source, "generated_registry"), Some(true));
        assert_eq!(declaration_is_skipped(source, "object"), Some(false));
        assert_eq!(declaration_is_skipped(source, "absent"), None);
        // An unrelated item between the attribute and the declaration breaks the link.
        let separated = "#[rustfmt::skip]\nfn helper() {}\nmod generated;\n";
        assert_eq!(declaration_is_skipped(separated, "generated"), Some(false));
    }

    #[test]
    fn declarations_are_matched_by_exact_module_name() {
        assert!(declares("pub(crate) mod generated;", "generated"));
        assert!(declares("  mod generated ;", "generated"));
        assert!(!declares("mod generated_registry;", "generated"));
        assert!(!declares("mod generated { }", "generated"));
        assert!(!declares("modgenerated;", "generated"));
    }

    #[test]
    fn check_passes_the_packages_and_rustfmt_check() {
        let packages = ["hp2-abi".to_owned(), "xtask".to_owned()];
        assert_eq!(step(&packages, Mode::Check).display(), "cargo fmt -p hp2-abi -p xtask -- --check");
        assert_eq!(step(&packages, Mode::Write).display(), "cargo fmt -p hp2-abi -p xtask");
    }

    #[test]
    fn every_generated_module_in_the_hand_written_crates_is_skipped() {
        let root = crate::workspace_root();
        let dirs = crate::hand_written_crate_dirs(&root).unwrap();
        assert_eq!(unskipped_generated_modules(&root, &dirs).unwrap(), Vec::<String>::new());
    }
}
