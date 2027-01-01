//! The crate-to-check mapping in `Build/crate_tests.toml` and its validation
//! against the CTest names registered in the CMake build.

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::path::Path;

/// Relative to the workspace root.
pub const MAPPING_PATH: &str = "Build/crate_tests.toml";
/// Files that register CTests through `hp2_add_behavior_test`.
pub const REGISTRATION_FILES: [&str; 2] = ["CMakeLists.txt", "Build/CMake/HP2Targets.cmake"];

/// The host families the mapping distinguishes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Macos,
    Linux,
    Windows,
}

impl Os {
    pub fn host() -> Os {
        if cfg!(target_os = "macos") {
            Os::Macos
        } else if cfg!(target_os = "windows") {
            Os::Windows
        } else {
            Os::Linux
        }
    }
}

/// What `cargo xtask check <crate>` runs for one crate.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CrateChecks {
    pub name: String,
    pub tests: Vec<String>,
    pub unix_tests: Vec<String>,
    pub macos_tests: Vec<String>,
    pub data_tests: Vec<String>,
    pub clippy: bool,
    pub lib_tests: bool,
    pub clippy_features: Vec<String>,
    pub linux_clippy_features: Vec<String>,
}

impl CrateChecks {
    fn new(name: &str) -> CrateChecks {
        CrateChecks { name: name.to_owned(), clippy: true, lib_tests: true, ..CrateChecks::default() }
    }

    /// Every CTest name the entry mentions, on any platform.
    pub fn all_tests(&self) -> impl Iterator<Item = &String> {
        self.tests.iter().chain(&self.unix_tests).chain(&self.macos_tests).chain(&self.data_tests)
    }

    /// The CTests that must run on `os`, in mapping order, without duplicates.
    pub fn tests_for(&self, os: Os) -> Vec<&str> {
        let mut names: Vec<&str> = self.tests.iter().map(String::as_str).collect();
        if os != Os::Windows {
            names.extend(self.unix_tests.iter().map(String::as_str));
        }
        if os == Os::Macos {
            names.extend(self.macos_tests.iter().map(String::as_str));
        }
        names.extend(self.data_tests.iter().map(String::as_str));
        let mut seen = BTreeSet::new();
        names.retain(|name| seen.insert(*name));
        names
    }

    /// Extra Clippy feature sets to lint on `os`.
    pub fn clippy_features_for(&self, os: Os) -> Vec<&str> {
        let mut features: Vec<&str> = self.clippy_features.iter().map(String::as_str).collect();
        if os == Os::Linux {
            features.extend(self.linux_clippy_features.iter().map(String::as_str));
        }
        features
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct MappingError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for MappingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{MAPPING_PATH}:{}: {}", self.line, self.message)
    }
}

impl std::error::Error for MappingError {}

fn strip_comment(line: &str) -> &str {
    // Values never contain `#`, so the first one starts a comment.
    line.split_once('#').map_or(line, |(code, _)| code).trim()
}

fn parse_string_list(text: &str, line: usize) -> Result<Vec<String>, MappingError> {
    let error = |message: String| MappingError { line, message };
    let inner = text
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .ok_or_else(|| error(format!("expected a [\"...\"] list, found `{text}`")))?;
    let mut items = Vec::new();
    for item in inner.split(',').map(str::trim).filter(|item| !item.is_empty()) {
        let value = item
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .filter(|value| !value.contains('"'))
            .ok_or_else(|| error(format!("expected a quoted string, found `{item}`")))?;
        items.push(value.to_owned());
    }
    Ok(items)
}

/// Parses the TOML subset documented at the top of `Build/crate_tests.toml`.
pub fn parse(text: &str) -> Result<Vec<CrateChecks>, MappingError> {
    let mut crates: Vec<CrateChecks> = Vec::new();
    let mut lines = text.lines().enumerate().map(|(index, line)| (index + 1, strip_comment(line)));
    while let Some((line, code)) = lines.next() {
        let error = |message: String| MappingError { line, message };
        if code.is_empty() {
            continue;
        }
        if let Some(name) = code.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            if crates.iter().any(|entry| entry.name == name) {
                return Err(error(format!("duplicate table [{name}]")));
            }
            crates.push(CrateChecks::new(name));
            continue;
        }
        let (key, value) =
            code.split_once('=').ok_or_else(|| error(format!("expected `key = value`, found `{code}`")))?;
        let (key, mut value) = (key.trim(), value.trim().to_owned());
        let entry =
            crates.last_mut().ok_or_else(|| error(format!("`{key}` appears before any [crate] table")))?;
        if value.starts_with('[') {
            // Arrays may span lines until the closing bracket.
            while !value.ends_with(']') {
                let (_, next) =
                    lines.next().ok_or_else(|| error(format!("unterminated list for `{key}`")))?;
                value.push_str(next);
            }
        }
        let flag = |value: &str| match value {
            "true" => Ok(true),
            "false" => Ok(false),
            other => Err(error(format!("expected true or false for `{key}`, found `{other}`"))),
        };
        match key {
            "tests" => entry.tests = parse_string_list(&value, line)?,
            "unix_tests" => entry.unix_tests = parse_string_list(&value, line)?,
            "macos_tests" => entry.macos_tests = parse_string_list(&value, line)?,
            "data_tests" => entry.data_tests = parse_string_list(&value, line)?,
            "clippy_features" => entry.clippy_features = parse_string_list(&value, line)?,
            "linux_clippy_features" => entry.linux_clippy_features = parse_string_list(&value, line)?,
            "clippy" => entry.clippy = flag(&value)?,
            "lib_tests" => entry.lib_tests = flag(&value)?,
            other => return Err(error(format!("unknown key `{other}`"))),
        }
    }
    Ok(crates)
}

/// Literal test names passed to `hp2_add_behavior_test(` in CMake source.
/// Names built from variables (`${...}`) are not literal and are skipped.
pub fn registered_tests(cmake_source: &str) -> BTreeSet<String> {
    const CALL: &str = "hp2_add_behavior_test(";
    let mut names = BTreeSet::new();
    let mut rest = cmake_source;
    while let Some(start) = rest.find(CALL) {
        rest = &rest[start + CALL.len()..];
        let name: String =
            rest.trim_start().chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        let followed_by_variable = rest.trim_start()[name.len()..].starts_with("${");
        if !name.is_empty() && !followed_by_variable {
            names.insert(name);
        }
    }
    names
}

/// Reads and validates the mapping: every crate must exist under `crates/` and
/// every test name must be registered in the CMake build.
pub fn load(root: &Path) -> Result<Vec<CrateChecks>, Box<dyn std::error::Error>> {
    let text = fs::read_to_string(root.join(MAPPING_PATH)).map_err(|e| format!("{MAPPING_PATH}: {e}"))?;
    let crates = parse(&text)?;
    let mut registered = BTreeSet::new();
    for file in REGISTRATION_FILES {
        let source = fs::read_to_string(root.join(file)).map_err(|e| format!("{file}: {e}"))?;
        registered.append(&mut registered_tests(&source));
    }
    let mut problems = Vec::new();
    for entry in &crates {
        if !root.join("crates").join(&entry.name).join("Cargo.toml").is_file() {
            problems.push(format!("[{}] is not a crate under crates/", entry.name));
        }
        for test in entry.all_tests().filter(|test| !registered.contains(*test)) {
            problems.push(format!("[{}] {test} is not registered through hp2_add_behavior_test", entry.name));
        }
    }
    if problems.is_empty() {
        Ok(crates)
    } else {
        Err(format!("{MAPPING_PATH} does not match the CMake build:\n  {}", problems.join("\n  ")).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tables_lists_and_flags() {
        let text = r#"
# comment
[hp2-a]
tests = ["one", "two"] # trailing
unix_tests = [
    "three",
    "four",
]
clippy = false

[hp2-b]
macos_tests = []
"#;
        let crates = parse(text).expect("valid mapping");
        assert_eq!(crates.len(), 2);
        assert_eq!(crates[0].tests, ["one", "two"]);
        assert_eq!(crates[0].unix_tests, ["three", "four"]);
        assert!(!crates[0].clippy);
        assert!(crates[1].clippy && crates[1].lib_tests);
        assert!(crates[1].macos_tests.is_empty());
    }

    #[test]
    fn rejects_unknown_keys_duplicates_and_orphans() {
        assert_eq!(parse("[a]\nbogus = []").unwrap_err().line, 2);
        assert_eq!(parse("[a]\n[a]").unwrap_err().line, 2);
        assert_eq!(parse("tests = []").unwrap_err().line, 1);
        assert_eq!(parse("[a]\ntests = [\"x\"").unwrap_err().line, 2);
        assert_eq!(parse("[a]\ntests = [x]").unwrap_err().line, 2);
    }

    #[test]
    fn selects_tests_per_platform_without_duplicates() {
        let mut entry = CrateChecks::new("c");
        entry.tests = vec!["all".into(), "shared".into()];
        entry.unix_tests = vec!["unix".into(), "shared".into()];
        entry.macos_tests = vec!["mac".into()];
        entry.data_tests = vec!["data".into()];
        assert_eq!(entry.tests_for(Os::Windows), ["all", "shared", "data"]);
        assert_eq!(entry.tests_for(Os::Linux), ["all", "shared", "unix", "data"]);
        assert_eq!(entry.tests_for(Os::Macos), ["all", "shared", "unix", "mac", "data"]);
    }

    #[test]
    fn reads_literal_registrations_only() {
        let source = "hp2_add_behavior_test(alpha x)\nhp2_add_behavior_test( beta_2\n\
                      hp2_add_behavior_test(${var} y)\nhp2_add_behavior_test(shard${n} z)";
        let names = registered_tests(source);
        assert_eq!(names.into_iter().collect::<Vec<_>>(), ["alpha", "beta_2"]);
    }

    /// The checked-in mapping must agree with the checked-in CMake registrations.
    #[test]
    fn checked_in_mapping_matches_cmake() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let crates = load(&root).unwrap_or_else(|error| panic!("{error}"));
        assert!(!crates.is_empty());
    }
}
