//! Rust UCC execution on the canonical Core + Engine owner graph.

use hp2_core::core_access::RuntimeResult;
use hp2_core::core_ucc::{UccOwner, run_with_owner};
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

impl UccOwner for crate::core_owner::EngineOwner {
    fn access(&self) -> hp2_core::core_access::CoreAccess<'_> {
        crate::core_owner::EngineOwner::access(self)
    }

    fn pre_exit(&self) -> RuntimeResult<()> {
        crate::core_owner::EngineOwner::pre_exit(self)
    }
}

/// Runs the shared Rust UCC session over the full canonical Engine object graph,
/// executing the retail UnrealScript bytecode through the interpreter.
#[cfg(feature = "retail-bytecode")]
pub fn run(args: impl IntoIterator<Item = OsString>) -> i32 {
    run_session(args, crate::core_owner::EngineOwner::new_retail_bytecode)
}

/// Runs the same UCC session with the generated compiled-script catalog installed.
#[cfg(feature = "compiled-script-catalog")]
pub fn run_compiled(args: impl IntoIterator<Item = OsString>) -> i32 {
    run_session(args, crate::core_owner::EngineOwner::new)
}

fn run_session(
    args: impl IntoIterator<Item = OsString>,
    owner: fn(hp2_core::core_access::CoreOptions) -> RuntimeResult<crate::core_owner::EngineOwner>,
) -> i32 {
    let args: Vec<OsString> = args.into_iter().collect();
    if args.get(1).is_some_and(|arg| arg == OsStr::new("script-layout")) {
        return match parse_layout_args(&args[2..]).and_then(|(root, output)| {
            crate::script_layout::run(&root, &output).map_err(|error| error.to_string())
        }) {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("script-layout: {error}");
                1
            }
        };
    }
    run_with_owner(args, owner)
}

fn parse_layout_args(args: &[OsString]) -> Result<(PathBuf, PathBuf), String> {
    let mut root = None;
    let mut output = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let slot = if arg == OsStr::new("--data-root") {
            &mut root
        } else if arg == OsStr::new("--output") {
            &mut output
        } else {
            return Err(format!("unexpected argument {arg:?}"));
        };
        if slot.is_some() {
            return Err(format!("duplicate argument {arg:?}"));
        }
        let value = iter.next().ok_or_else(|| format!("missing value for {arg:?}"))?;
        if value.is_empty() || value == OsStr::new("--data-root") || value == OsStr::new("--output") {
            return Err(format!("missing value for {arg:?}"));
        }
        *slot = Some(PathBuf::from(value));
    }
    Ok((
        root.ok_or_else(|| "missing --data-root".to_owned())?,
        output.ok_or_else(|| "missing --output".to_owned())?,
    ))
}

#[cfg(test)]
mod tests {
    use super::parse_layout_args;
    use std::ffi::OsString;
    use std::path::PathBuf;

    #[test]
    fn layout_paths_are_required_and_unique() {
        let args = |values: &[&str]| values.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            parse_layout_args(&args(&["--output", "out.json", "--data-root", "retail"])),
            Ok((PathBuf::from("retail"), PathBuf::from("out.json")))
        );
        for values in [
            &[][..],
            &["--data-root", "retail"][..],
            &["--data-root", "--output", "out.json"][..],
            &["--data-root", "retail", "--data-root", "other", "--output", "out.json"][..],
            &["--data-root", "retail", "--output", "out.json", "extra"][..],
        ] {
            assert!(parse_layout_args(&args(values)).is_err(), "accepted {values:?}");
        }
    }

    #[test]
    fn layout_paths_preserve_non_unicode_arguments() {
        #[cfg(unix)]
        use std::os::unix::ffi::OsStringExt;
        #[cfg(windows)]
        use std::os::windows::ffi::OsStringExt;
        #[cfg(unix)]
        let path = OsString::from_vec(vec![b'a', 0xff]);
        #[cfg(windows)]
        let path = OsString::from_wide(&[u16::from(b'a'), 0xd800]);
        let args = vec![
            OsString::from("--data-root"),
            path.clone(),
            OsString::from("--output"),
            OsString::from("out.json"),
        ];
        assert_eq!(parse_layout_args(&args).map(|pair| pair.0), Ok(PathBuf::from(path)));
    }
}
