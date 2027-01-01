# hp2-ucc: the `hp2_ucc_rust` tool executable

Read the root [handbook](../../AGENTS.md) first.

A small binary: `main` passes the process arguments to `hp2_engine::ucc_owner::run`
(default feature `script-interpreter`: retail bytecode through the interpreter, like the
player) or, built with `--no-default-features --features compiled-scripts`, to
`ucc_owner::run_compiled` (the generated catalog), and exits with its code. All
commandlet behavior lives in `hp2-engine` (`ucc_owner.rs`) and `hp2-core`. Add no logic
here.

## Check your change

```sh
cargo xtask check hp2-ucc  # Clippy, unit tests, then the CTests below
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^ucc_smoke_contract$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^ucc_help_smoke$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^native_free_ucc$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^ucc_registry_tuple_contracts$'
```

`ucc_help_smoke` is registered only when the `hp2_ucc_rust` target exists.

## Do not break

- The binary name `hp2_ucc_rust`, argument forwarding and exit code.
- The product stays native-free (`native_free_ucc`).
