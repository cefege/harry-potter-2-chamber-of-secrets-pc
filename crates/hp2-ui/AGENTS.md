# hp2-ui: reactive UI toolkit

Read the root [handbook](../../AGENTS.md), [architecture](../../Docs/ARCHITECTURE.md) and
[UI rewrite notes](../../Docs/UI_REWRITE.md) first.

A small retained-mode toolkit: `Signal`s in a `Store`, view functions that return a
`Node` tree, flexbox-style layout, pointer/keyboard/text input routing, and a
backend-neutral `DrawCmd` list. It has no dependencies at all: no engine, GPU or font.
The menus and HUD built on it live in `hp2-engine` (`ui_host.rs`, `ui_pages.rs`,
`ui_mirror*`, `ui_hud.rs` and the other `ui_*.rs` views); turning `DrawCmd`s into pixels
and supplying `TextMetrics` is the host's job.

## Where things are

- `signal.rs`: `Store` and `Signal`; a changed value bumps the store revision.
- `node.rs`: widgets (`col`, `row`, `label`, `button`, `checkbox`, `slider`, `select`, ...).
- `style.rs`: `Style` and `Stylesheet` classes.
- `layout.rs`: flex layout.
- `ui.rs`: `Ui` rebuild, hit testing, focus, drag, popups, text editing.
- `paint.rs`: `DrawCmd` generation.
- `tests/ui_behavior.rs`: toolkit behavior tests.

## Entry points

`hp2-engine/src/ui_host.rs` owns the `Ui` instances; `ui_hud::install` installs the HUD
views; `ui_pages.rs` and `ui_mirror.rs` build the menu pages.

## Check your change

```sh
cargo xtask check hp2-ui  # Clippy, unit tests, then the CTests below
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^ui_toolkit_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^ui_host_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^ui_mirror_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^ui_hud_contracts$'
```

Visible changes need captured frames compared against `HP2_STOCK_MENUS=1` /
`HP2_STOCK_HUD=1`; `HP2_LAYOUT_DUMP=1` and `HP2_UI_DEBUG=1` log geometry and input.

## Do not break

- No engine, GPU, font or platform dependency; keep the crate testable on its own.
- No `cfg(target_os)` branches; input arrives already translated by the host.
- The tree is rebuilt only when the store revision changes.
- Layout and paint are deterministic for the same tree, metrics and size.
