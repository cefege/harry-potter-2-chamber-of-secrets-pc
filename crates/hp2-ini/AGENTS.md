# hp2-ini: generated ini text and ini codecs

Read the root [handbook](../../AGENTS.md) first.

Two separate ports. `lib.rs` generates `System/Default.ini` and `System/DefUser.ini` for
the importer (`build_default_ini`, `build_def_user_ini`) with byte-identical output.
`launcher.rs` is the settings-store ini codec (`Document`, `Line`, `Encoding`) with its
own escaping and "last match wins" rules; it also provides the strict lexer used for
`mod.ini`. The runtime config system (`hp2-core`) and settings policy (`hp2-launcher`)
are not here.

## Where things are

- `lib.rs`: `Profile`, default/user ini generation, private helpers.
- `launcher.rs`: settings ini document codec and strict parsing.

## Entry points

`hp2-import` (ini generation and `Profile`), `hp2-launcher/src/store.rs` (settings) and
`hp2-engine/src/content_profile.rs` (`mod.ini` admission).

## Check your change

```sh
cargo xtask check hp2-ini  # Clippy, unit tests, then the CTests below
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^content_mod_ini_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^importer_parity$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^import_library_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^engine_settings_launcher_parity$'
```

## Do not break

- Generated ini bytes and error strings; the overlay manifest and importer parity depend
  on exact text.
- Keep the two codecs separate; their semantics differ on purpose.
