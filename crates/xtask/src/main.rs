//! `cargo xtask`: the repository's local format, lint and per-crate check commands.
//!
//! Every command is printed before it runs, and the first failure stops the run
//! with a non-zero exit status. `--list` prints the commands without running them.

mod fmt;
mod mapping;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use mapping::{CrateChecks, Os};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const USAGE: &str = "\
usage:
  cargo xtask fmt [--check | --write] [--list]
      rustfmt for the hand-written crates. --check (the default) prints what
      would change and fails if anything would; --write applies it. Generated
      crates are not selected, and generated modules inside hand-written crates
      must carry #[rustfmt::skip] on their mod declarations (checked first).
  cargo xtask lint [--target <triple>] [--list]
      Clippy (-D warnings) for the hand-written workspace and the feature
      configurations that must stay clean.
  cargo xtask lint-targets [--list]
      `lint` for the host, then for aarch64-unknown-linux-gnu,
      x86_64-unknown-linux-gnu and x86_64-pc-windows-msvc, skipping crates
      that need a target sysroot; then, for aarch64-apple-ios,
      aarch64-apple-ios-sim and aarch64-linux-android, Clippy for hp2-game, hp2-mobile
      and for hp2-import --lib --no-default-features only.
  cargo xtask check <crate> [--no-ctest] [--list]
      Clippy for the crate, its library unit tests, then the CTests that
      Build/crate_tests.toml maps to it, using the host's CMake preset.
  cargo xtask deps [--list]
      cargo deny check (deny.toml) and cargo machete; both tools must be
      installed with `cargo install --locked`.
  cargo xtask os-cfg [--inventory] [--list]
      Fails when an operating-system conditional (cfg on target_os, windows,
      unix, ...) appears outside the seams and platform code listed in
      Build/os_cfg_allowlist.toml, or when a legacy file's recorded count is
      wrong (Docs/RUST_STYLE.md, \"OS conditionals\"). --inventory prints the
      per-crate, per-file table instead.
  cargo xtask extern-c [--inventory] [--list]
      Fails when a crate's count of Rust-to-Rust `extern \"C\" fn` items
      (service/ops table fields, the functions assigned to them, and other
      Rust fn pointers) differs from Build/extern_c_baseline.toml
      (Docs/RUST_STYLE.md, \"Internal calls\"). --inventory prints the
      per-crate family table and the per-table inventory instead.
  cargo xtask miri [--list]
      The curated hp2-core library unit-test modules under Miri, with the dated
      nightly in MIRI_TOOLCHAIN (installed with the miri and rust-src components).";

/// Generated crates are excluded from linting.
const GENERATED_CRATES: &str = "hp2-script-aot*";
const CROSS_TARGETS: [&str; 3] =
    ["aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"];
/// Crates (and feature configurations) that need a system sysroot or SDK for the
/// target and so are not linted by `lint-targets` when cross-compiling.
const CROSS_SKIPPED_CRATES: [&str; 2] = ["hp2-wgpu", "hp2-game"];
const CROSS_SKIPPED_CONFIGS: [&str; 2] =
    ["hp2-engine --features renderer-wgpu (pulls in hp2-wgpu)", "hp2-platform --features native-window"];
/// Phone targets: compile-only, so only the game and the importer library are linted
/// there, without `--all-targets` (the same selections as CI's `mobile` job).
const MOBILE_TARGETS: [&str; 3] = ["aarch64-apple-ios", "aarch64-apple-ios-sim", "aarch64-linux-android"];
const MOBILE_SELECTIONS: [&[&str]; 2] =
    [&["-p", "hp2-game", "-p", "hp2-mobile"], &["-p", "hp2-import", "--lib", "--no-default-features"]];

/// The OS-conditional inventory and ratchet (standard-library Python).
const OS_CFG_SCRIPT: &str = "Build/os_cfg_inventory.py";
/// The Rust-to-Rust C ABI inventory and ratchet (standard-library Python).
const EXTERN_C_SCRIPT: &str = "Build/extern_c_inventory.py";
/// The Python launcher: Windows installs `python`, other hosts `python3`.
const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

/// Miri needs a nightly; this dated one (the same as CI's `web` job) is used only for
/// `cargo xtask miri` and CI's `miri` job. The pinned toolchain is unchanged.
const MIRI_TOOLCHAIN: &str = "nightly-2026-11-02";
/// hp2-core library unit-test filters that pass under Miri with default features, the
/// default Stacked Borrows model and no Miri flags. libtest filters are substrings, so
/// each is a `<module>::` path prefix that matches no excluded module (`path::tests::`
/// because `path::` also matches `unix_path::`).
///
/// Excluded modules, by the Miri stop that rules them out (not findings in the code):
/// - Filesystem or `HP2_ARTIFACT_DIR` fixtures, which isolation rejects: `config_ini`,
///   `content_profile`, `core_loader`, `core_metadata`, `core_property_text`,
///   `core_save`, `frame_free_native` (reads config through `CoreOwner`),
///   `native_runtime_init`, `package_file_owner`, `script_diagnostics`, `script_state`,
///   `script_state_binding`, `script_state_runtime`, `unix_file_manager_owner`,
///   `ansi_trace` (`unlink`), `rng_seed` and `unix_process` (`_NSGetExecutablePath`, fork).
/// - libc wide-string FFI (`wcscasecmp`/`wcsncasecmp` in `ansi`) Miri cannot call:
///   `command`, `core_ucc`, `localize`, `parse_integer`, `parse_object`, `parse_scalar`,
///   `script_aot`, `search`, `text_parse`, `ucc`.
/// - Inline assembly: `math`. Only `#[ignore]`d tests: `script_runtime`.
/// - Time: `sha256::tests::fips_180_4_vectors_and_chunk_boundaries` passes but its
///   one-million-byte vector takes about four minutes under Miri; the layout test runs.
const MIRI_FILTERS: &[&str] = &[
    "ansi::",
    "app_format::",
    "array_archive::",
    "cache_id::",
    "class_dependency_archive::",
    "class_lifecycle::",
    "class_ops::",
    "class_residue::",
    "compact_index::",
    "core_net_archive::",
    "crc::",
    "expression_archive::",
    "fast_hash::",
    "fstring_archive::",
    "ftime_archive::",
    "guid::",
    "linker_name_archive::",
    "linker_record_archive::",
    "linker_runtime::",
    "md5::",
    "mem::",
    "native_property_offsets::",
    "object_bootstrap::",
    "object_config::",
    "object_model::",
    "output_device_file::",
    "package_flow::",
    "package_summary_archive::",
    "path::tests::",
    "printf_format::",
    "rng_private::",
    "sha256::tests::context_layout_matches_cc_sha256_ctx",
    "spc::",
    "state_resume_boundary::",
    "stock_input_fix::",
    "tokenize::",
    "transaction::",
    "unix_file_manager::",
    "unix_path::",
];

/// One external command, printed the way a shell user would type it.
struct Step {
    program: &'static str,
    args: Vec<String>,
}

impl Step {
    fn new(program: &'static str, args: &[&str]) -> Step {
        Step { program, args: args.iter().map(|arg| (*arg).to_owned()).collect() }
    }

    fn display(&self) -> String {
        let mut line = self.program.to_owned();
        for arg in &self.args {
            line.push(' ');
            if arg.contains(['*', '^', '$', '(', '|', ' ']) {
                line.push('\'');
                line.push_str(arg);
                line.push('\'');
            } else {
                line.push_str(arg);
            }
        }
        line
    }

    fn command(&self, root: &Path) -> Command {
        let mut command = Command::new(self.program);
        // `cargo xtask` runs through `cargo run`, which sets CARGO_PKG_NAME for xtask.
        // cargo-machete 0.10 reads that variable and then treats its own `machete`
        // subcommand argument as a path, so child commands must not inherit it.
        command.args(&self.args).current_dir(root).env_remove("CARGO_PKG_NAME");
        command
    }

    fn run(&self, root: &Path) -> Result<()> {
        println!("$ {}", self.display());
        let status =
            self.command(root).status().map_err(|e| format!("cannot start {}: {e}", self.program))?;
        if status.success() { Ok(()) } else { Err(format!("`{}` failed ({status})", self.display()).into()) }
    }
}

fn workspace_root() -> PathBuf {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest_dir.ancestors().nth(2).unwrap_or(manifest_dir).to_path_buf()
}

fn clippy(selection: &[&str], target: Option<&str>) -> Step {
    let mut step = Step::new("cargo", &["clippy", "--locked"]);
    step.args.extend(selection.iter().map(|arg| (*arg).to_owned()));
    if let Some(target) = target {
        step.args.extend(["--target".to_owned(), target.to_owned()]);
    }
    step.args.extend(["--all-targets", "--", "-D", "warnings"].map(str::to_owned));
    step
}

/// Clippy for one phone target: the selection's own targets only, because the
/// phone builds are compile-only and run no tests.
fn mobile_clippy(selection: &[&str], target: &str) -> Step {
    let mut step = Step::new("cargo", &["clippy", "--locked", "--target", target]);
    step.args.extend(selection.iter().map(|arg| (*arg).to_owned()));
    step.args.extend(["--", "-D", "warnings"].map(str::to_owned));
    step
}

/// Fails with installation guidance unless `cargo <subcommand>` is available.
fn require_cargo_tool(root: &Path, subcommand: &str, package: &str) -> Result<()> {
    let probe = Step::new("cargo", &[subcommand, "--version"]).command(root).output();
    match probe {
        Ok(output) if output.status.success() => Ok(()),
        _ => Err(format!(
            "`cargo {subcommand}` is not installed; install it with `cargo install --locked {package}`"
        )
        .into()),
    }
}

/// The hand-written crate directories (`crates/<name>`), sorted; generated crates excluded.
fn hand_written_crate_dirs(root: &Path) -> Result<Vec<String>> {
    let generated_prefix = GENERATED_CRATES.trim_end_matches('*');
    let mut dirs = Vec::new();
    for entry in std::fs::read_dir(root.join("crates"))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(generated_prefix) && entry.path().join("Cargo.toml").is_file() {
            dirs.push(format!("crates/{name}"));
        }
    }
    dirs.sort();
    Ok(dirs)
}

fn deps(root: &Path, list_only: bool) -> Result<()> {
    // cargo-machete scans directories, not the workspace: name the hand-written crates
    // so generated crates, ThirdParty/ and build output are not scanned.
    let mut machete = Step::new("cargo", &["machete"]);
    machete.args.extend(hand_written_crate_dirs(root)?);
    let steps = [Step::new("cargo", &["deny", "check"]), machete];
    if !list_only {
        require_cargo_tool(root, "deny", "cargo-deny")?;
        require_cargo_tool(root, "machete", "cargo-machete")?;
    }
    run_all(root, &steps, list_only)
}

/// `cargo miri test` for the curated hp2-core modules, through `rustup run` so the
/// dated nightly is selected even though `cargo xtask` itself runs on the pinned one.
fn miri_step() -> Step {
    let mut step = Step::new(
        "rustup",
        &["run", MIRI_TOOLCHAIN, "cargo", "miri", "test", "--locked", "-p", "hp2-core", "--lib", "--"],
    );
    step.args.extend(MIRI_FILTERS.iter().map(|filter| (*filter).to_owned()));
    step
}

/// Fails with installation guidance unless Miri is installed for `toolchain`.
fn require_miri(root: &Path, toolchain: &str) -> Result<()> {
    let probe = Step::new("rustup", &["run", toolchain, "cargo", "miri", "--version"]);
    match probe.command(root).output() {
        Ok(output) if output.status.success() => Ok(()),
        _ => Err(format!(
            "Miri for {toolchain} is not installed (the toolchain or its miri component is \
             missing); install it with `rustup toolchain install {toolchain} --profile minimal \
             --component miri --component rust-src`"
        )
        .into()),
    }
}

fn os_cfg_step(inventory: bool) -> Step {
    Step::new(PYTHON, &["-B", OS_CFG_SCRIPT, if inventory { "--files" } else { "--check" }])
}

fn extern_c_step(inventory: bool) -> Step {
    Step::new(PYTHON, &["-B", EXTERN_C_SCRIPT, if inventory { "--tables" } else { "--check" }])
}

fn miri(root: &Path, list_only: bool) -> Result<()> {
    if !list_only {
        require_miri(root, MIRI_TOOLCHAIN)?;
    }
    run_all(root, &[miri_step()], list_only)
}

/// The workspace lint for `target` (the host when `None`). `cross` drops the
/// crates and configurations that cannot build without the target's sysroot.
fn lint_steps(target: Option<&str>, cross: bool) -> Vec<Step> {
    let mut workspace = vec!["--workspace", "--exclude", GENERATED_CRATES, "--exclude", "xtask"];
    if cross {
        for krate in CROSS_SKIPPED_CRATES {
            workspace.extend(["--exclude", krate]);
        }
    }
    let mut steps = vec![clippy(&workspace, target)];
    if !cross {
        steps.push(clippy(&["-p", "hp2-engine", "--features", "renderer-wgpu"], target));
    }
    let linux = target.map_or(Os::host() == Os::Linux, |triple| triple.contains("-linux"));
    if linux {
        steps.push(clippy(&["-p", "hp2-render", "--features", "freetype"], target));
    }
    steps
}

fn ctest_preset() -> Result<&'static str> {
    match (Os::host(), std::env::consts::ARCH) {
        (Os::Macos, "aarch64") => Ok("macos-arm64"),
        (Os::Linux, "aarch64") => Ok("linux-arm64"),
        (Os::Linux, "x86_64") => Ok("linux-x64"),
        (Os::Windows, "x86_64") => Ok("windows-x64"),
        (Os::Windows, "aarch64") => Ok("windows-arm64"),
        (os, arch) => Err(format!("no CMake test preset for {os:?} on {arch}; use --no-ctest").into()),
    }
}

fn ctest_regex(tests: &[&str]) -> String {
    format!("^({})$", tests.join("|"))
}

/// Fails unless every required name is registered in the configured build:
/// a combined regular expression with a nonzero match count is not enough.
fn require_registered(root: &Path, preset: &str, entry: &CrateChecks, tests: &[&str]) -> Result<()> {
    let list = Step::new("ctest", &["--preset", preset, "-N", "-R", &ctest_regex(tests)]);
    println!("$ {}", list.display());
    let output = list.command(root).output().map_err(|e| format!("cannot start ctest: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("`{}` failed ({}):\n{stderr}", list.display(), output.status).into());
    }
    let listed = String::from_utf8_lossy(&output.stdout);
    let found: Vec<&str> =
        listed.lines().filter_map(|line| line.split_once(": ").map(|(_, name)| name.trim())).collect();
    let missing: Vec<String> = tests
        .iter()
        .filter(|test| !found.contains(test))
        .map(|test| {
            if entry.data_tests.iter().any(|data| data == test) {
                format!("{test} (registered only when the build finds game data)")
            } else {
                (*test).to_owned()
            }
        })
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "required CTests are not registered in the `{preset}` build (reconfigure it?):\n  {}",
            missing.join("\n  ")
        )
        .into())
    }
}

fn check(root: &Path, krate: &str, run_ctest: bool, list_only: bool) -> Result<()> {
    let crates = mapping::load(root)?;
    let entry = crates.iter().find(|entry| entry.name == krate).ok_or_else(|| {
        let known: Vec<&str> = crates.iter().map(|entry| entry.name.as_str()).collect();
        format!("{krate} has no entry in {}; known crates: {}", mapping::MAPPING_PATH, known.join(", "))
    })?;
    let os = Os::host();

    let mut steps = Vec::new();
    if entry.clippy {
        steps.push(clippy(&["-p", krate], None));
        for features in entry.clippy_features_for(os) {
            steps.push(clippy(&["-p", krate, "--features", features], None));
        }
    } else {
        println!("note: {krate} is generated code; Clippy is skipped");
    }
    if entry.lib_tests {
        let has_lib = root.join("crates").join(krate).join("src/lib.rs").is_file();
        let kind = if has_lib { "--lib" } else { "--bins" };
        steps.push(Step::new("cargo", &["test", "--locked", "-p", krate, kind]));
    } else {
        println!("note: {krate} library unit tests are skipped (see {})", mapping::MAPPING_PATH);
    }

    let tests = entry.tests_for(os);
    let ctest = if !run_ctest || tests.is_empty() {
        if tests.is_empty() {
            println!("note: {krate} maps no CTests on this platform");
        }
        None
    } else {
        let preset = ctest_preset()?;
        let regex = ctest_regex(&tests);
        let run = Step::new(
            "ctest",
            &["--preset", preset, "--no-tests=error", "--output-on-failure", "-R", &regex],
        );
        Some((preset, run))
    };

    if list_only {
        for step in &steps {
            println!("{}", step.display());
        }
        if let Some((preset, run)) = &ctest {
            println!(
                "{}",
                Step::new("ctest", &["--preset", preset, "-N", "-R", &ctest_regex(&tests)]).display()
            );
            println!("{}", run.display());
        }
        return Ok(());
    }
    for step in &steps {
        step.run(root)?;
    }
    if let Some((preset, run)) = ctest {
        require_registered(root, preset, entry, &tests)?;
        run.run(root)?;
    }
    Ok(())
}

fn format(root: &Path, mode: fmt::Mode, list_only: bool) -> Result<()> {
    let dirs = hand_written_crate_dirs(root)?;
    let problems = fmt::unskipped_generated_modules(root, &dirs)?;
    if !problems.is_empty() {
        return Err(format!(
            "generated modules would be formatted; declare them with #[rustfmt::skip]:\n  {}",
            problems.join("\n  ")
        )
        .into());
    }
    let packages: Vec<String> =
        dirs.iter().map(|dir| dir.strip_prefix("crates/").unwrap_or(dir).to_owned()).collect();
    run_all(root, &[fmt::step(&packages, mode)], list_only)
}

fn run_all(root: &Path, steps: &[Step], list_only: bool) -> Result<()> {
    for step in steps {
        if list_only {
            println!("{}", step.display());
        } else {
            step.run(root)?;
        }
    }
    Ok(())
}

fn lint_targets(root: &Path, list_only: bool) -> Result<()> {
    let host = host_triple()?;
    let mut steps = lint_steps(None, false);
    let mut cross_targets = Vec::new();
    for target in CROSS_TARGETS.into_iter().filter(|target| *target != host) {
        cross_targets.push(target);
        steps.extend(lint_steps(Some(target), true));
    }
    if !cross_targets.is_empty() {
        println!(
            "note: cross targets {} skip {} and {}",
            cross_targets.join(", "),
            CROSS_SKIPPED_CRATES.join(", "),
            CROSS_SKIPPED_CONFIGS.join(", ")
        );
    }
    for target in MOBILE_TARGETS {
        steps.extend(MOBILE_SELECTIONS.iter().map(|selection| mobile_clippy(selection, target)));
    }
    println!(
        "note: phone targets {} lint only hp2-game, hp2-mobile and hp2-import --lib --no-default-features, \
         without --all-targets (compile-only; install them with `rustup target add`)",
        MOBILE_TARGETS.join(", ")
    );
    run_all(root, &steps, list_only)
}

fn host_triple() -> Result<String> {
    let output = Command::new("rustc").arg("-vV").output().map_err(|e| format!("cannot start rustc: {e}"))?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .map(str::to_owned)
        .ok_or_else(|| "`rustc -vV` printed no host triple".into())
}

fn run(args: &[String]) -> Result<()> {
    let root = workspace_root();
    let list_only = args.iter().any(|arg| arg == "--list");
    let rest: Vec<&str> = args.iter().skip(1).map(String::as_str).filter(|arg| *arg != "--list").collect();
    match (args.first().map(String::as_str), rest.as_slice()) {
        (Some("fmt"), [] | ["--check"]) => format(&root, fmt::Mode::Check, list_only),
        (Some("fmt"), ["--write"]) => format(&root, fmt::Mode::Write, list_only),
        (Some("lint"), []) => run_all(&root, &lint_steps(None, false), list_only),
        (Some("lint"), ["--target", target]) => run_all(&root, &lint_steps(Some(target), false), list_only),
        (Some("lint-targets"), []) => lint_targets(&root, list_only),
        (Some("deps"), []) => deps(&root, list_only),
        (Some("miri"), []) => miri(&root, list_only),
        (Some("os-cfg"), []) => run_all(&root, &[os_cfg_step(false)], list_only),
        (Some("os-cfg"), ["--inventory"]) => run_all(&root, &[os_cfg_step(true)], list_only),
        (Some("extern-c"), []) => run_all(&root, &[extern_c_step(false)], list_only),
        (Some("extern-c"), ["--inventory"]) => run_all(&root, &[extern_c_step(true)], list_only),
        (Some("check"), [krate]) => check(&root, krate, true, list_only),
        (Some("check"), [krate, "--no-ctest"] | ["--no-ctest", krate]) => {
            check(&root, krate, false, list_only)
        }
        (Some("help" | "--help" | "-h"), _) => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("xtask: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn miri_runs_the_curated_filters_with_the_dated_nightly() {
        let step = miri_step();
        let line = step.display();
        assert!(line.starts_with(&format!(
            "rustup run {MIRI_TOOLCHAIN} cargo miri test --locked -p hp2-core --lib -- "
        )));
        assert_eq!(&step.args[step.args.len() - MIRI_FILTERS.len()..], MIRI_FILTERS);
    }

    #[test]
    fn os_cfg_runs_the_ratchet_or_the_inventory() {
        let python = if cfg!(windows) { "python" } else { "python3" };
        assert_eq!(os_cfg_step(false).display(), format!("{python} -B Build/os_cfg_inventory.py --check"));
        assert_eq!(os_cfg_step(true).display(), format!("{python} -B Build/os_cfg_inventory.py --files"));
        assert!(workspace_root().join(OS_CFG_SCRIPT).is_file());
    }

    #[test]
    fn extern_c_runs_the_ratchet_or_the_inventory() {
        let python = if cfg!(windows) { "python" } else { "python3" };
        assert_eq!(
            extern_c_step(false).display(),
            format!("{python} -B Build/extern_c_inventory.py --check")
        );
        assert_eq!(
            extern_c_step(true).display(),
            format!("{python} -B Build/extern_c_inventory.py --tables")
        );
        assert!(workspace_root().join(EXTERN_C_SCRIPT).is_file());
    }

    #[test]
    fn miri_filters_are_sorted_unique_module_paths() {
        assert!(MIRI_FILTERS.windows(2).all(|pair| pair[0] < pair[1]), "keep MIRI_FILTERS sorted and unique");
        for filter in MIRI_FILTERS {
            assert!(filter.contains("::") && !filter.starts_with("::"), "{filter} is not a module path");
        }
    }

    #[test]
    fn missing_miri_toolchain_names_the_install_command() {
        let error = require_miri(&workspace_root(), "nightly-1970-01-01").expect_err("no such toolchain");
        assert!(error.to_string().contains(
            "rustup toolchain install nightly-1970-01-01 --profile minimal --component miri --component rust-src"
        ));
    }
}
