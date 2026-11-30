# Menu rewrite: engine-drawn, reactive Rust UI

**Current direction:** modern vertical menus drawn by reactive Rust UI on the
engine canvas, over the retail midnight-blue sky and gold title artwork. Fine
gold rules and star ornaments come from the embedded `menu-ornament.svg`; its
rectangle geometry is converted once into toolkit nodes, without a general SVG
renderer or runtime asset files. Idle navigation leaves the sky visible; hover
and control panels use opaque indigo because Canvas fills do not blend tint alpha.
Retail controls still own actions and settings. No webview, external launcher or
retail-package modification.

## Status

| Piece | State |
| --- | --- |
| `hp2-ui` toolkit (signals, flex layout, widgets, input, draw list, skins) | Done, 15 unit tests (`ui_toolkit_contracts`) |
| Engine adapter: `ui_host` (canvas drawing through the page's own script draw calls, text measured by the page's `TextSize`, retail textures), `ui_vm` (typed script calls) | Done |
| **Display, Graphics, Audio, Gameplay and Input settings** (`ui_pages`) | Drawn and handled by `hp2-ui` on the existing Sound/Video page; stock controls and handlers remain the owners. Gameplay drives the stock auto-center camera, auto-jump and auto-drink potion controls. Input opens the stock key-binding page as a nested view. |
| **Retail title menu and profile selection** (`retail_frontend`, `retail_frontend_actions`) | **Replaced.** In-game New/Load/Options/Credits/Quit, six profiles and explicit legacy-save loading; no external launcher or development level selector. |
| Other stock pages (`ui_mirror`): in-game hub, Controls, folio, house points, quidditch, duelling, map, credits, language grid, options, and the message box | Controls remain alive behind the toolkit. Shared gold framing replaces decorative book/button art; retail cards, maps, counters and the credits scroll retain their content owners. |
| HUD: cutscene letterbox and subtitles (`ui_hud`) | **Done.** `CutSceneManager.DrawBorder`, `HPHud.DrawCutStyleText` (subtitles and stock-folio descriptions: word wrapping, centred lines, drop shadow) and the time-based border slide run in Rust. The redesigned folio owns its description layout separately. `HP2_STOCK_HUD=1` restores stock HUD drawing. |
| HUD: status counters (`StatusItem.DrawItem/DrawCount`: beans, potions, keys, cards...) | **Done** (Rust icons and counts with contrasting shadow). Items that draw themselves (the health bar) stay stock. |
| HUD: minigame managers (duel, quidditch, challenges, timers, enemy health, spell selector) and pickup popups | **Not converted.** Each draws with its own canvas calls inside its script logic; converting means porting each manager and testing it in its gameplay state, which the replay fixtures do not reach yet. |

`HP2_STOCK_MENUS=1` brings back the stock page. `HP2_UI_DEBUG=1` logs input and applied commands.

With a recognized gamepad, the left stick or D-pad moves the menu pointer,
A clicks, and B goes back. The Controls page shows gamepad button names while
the pad is connected; keyboard and mouse labels remain unchanged otherwise.
Input's **Invert gamepad Y** persists `[SDLDrv.SDLClient] GamepadInvertY`
(default `False`) and takes effect immediately and at startup. It negates only
recognized SDL controllers' right-stick Y after dead-zone and sensitivity
processing; mouse, raw joystick axes and menu pointer navigation are unchanged.

Graphics → Advanced places **Bloom strength** directly after Bloom: 0–100% in
5% steps, editable while Bloom is off. `[WgpuDrv.WgpuRenderDevice] BloomStrength`
defaults to 100; malformed values use 100 and out-of-range integers are clamped.
Writes are staged before live publication. Reopening the page and restarting
retain the value; Bloom itself remains off by default.

### Retail title menu

`retail_frontend` supplies the Main page's controls and actions instead of the
leftover development `FEMainPage.Created`. The existing mirror renders and drives
those controls. The book supplies a full-viewport opaque backdrop; the toolkit
supplies the vertical navigation, headings and content panels. Escape returns to
the title frontend, not the staging world's pause hub. No retail package is modified.

The title joins the retail `MenuArt.cosLogo1` and `MenuArt.cosLogo2` tiles.
Do not use `HGame.Icons.HPLogoTexture`: that unused asset still says
“Sorcerer's Stone”, not “Chamber of Secrets”.

Credits' toolkit-added Back button preserves its stock `Click` side effects,
then calls the book's `DoEscapeFromPage` if Credits is still current. The stock
Credits page has no Back notification handler; native acceptance clicks this
button rather than substituting Escape.

Options offers Display, Graphics, Audio, Gameplay and Input, plus Back. Display
includes resolution, display mode, render scale and display/accessibility controls;
Graphics and Audio expose their respective controls. Gameplay contains auto-center
camera, auto-jump and auto-drink potion, driven through the existing InputPage
controls and their own notifications. Input retains mouse/gamepad settings and
Key bindings; the binding page no longer duplicates the Gameplay rows.
Back or Escape returns from each settings page to Options, then to Main. The pause
page opens the same five sections; returns lead back to the pause page before
resuming play. The gameplay book stays the owner and `bGamePlaying`
is not changed. A per-instance, input-scoped Escape redirect bypasses the stock
title page's quit modal; FEBook still performs the one-level return. F12 and other
keys retain their stock dispatch. Both mouse/keyboard retail replays and their
captures passed in `options-input-escape-fixed` and `pause-input-escape-fixed`
under `out/task-20261113/Artifacts/retail-only/`.

Display's **Cinematic black bars** defaults on and persists as
`[Display] CinematicBlackBars` in the active system INI (normally `HP.ini`). Off suppresses only the
`CutSceneManager` top and bottom border painting; subtitles, timing, FOV and
loading fades are unchanged. The `HP2_STOCK_HUD` comparison restores unmodified
stock drawing and ignores this preference.

Profile changes wait for pending saves and use the canonical Core search/cache
context. Confirmed replacement clears engine-owned artifacts in that profile
only. New Game travels to `PrivetDr.unr` before queueing its first save. Numbered
loads and the explicit unnumbered Existing saved game entry use real `LoadGame 0`.
The book closes only after the replacement world and player are live.

macOS arm64 acceptance: `Tests/RetailAutomaticStartupSmoke.py` (normal automatic
startup) and `Tests/RetailMainMenuSmoke.py` (replayed pointer/keyboard navigation
and opaque-background regression; `--scenario pause` starts a private game and exercises
pause Options and resume), each with explicit `--engine-bin`, `--data-root` and
`--artifact-dir`. Evidence and reviewed captures:
`out/task-20261113/Artifacts/retail-only/retail-book-{automatic-startup,navigation,new-game}`,
`retail-final-actions-numbered` and `retail-actions-legacy`. This is a new retail-art
title view, not a claim of pixel parity with an independent native frontend.

### Native click regression

The replay runner dispatches inside the game tick; it does **not** exercise
Cocoa/winit input arriving between ticks. Native frame pumping and its nested
game tick now share `game_engine_owner::with_menu_input`, keeping the Rust menu
observers installed for both paths. Reentry shares the existing scope; normal
return and errors drop it before returning to the owner.

`Tests/RetailNativeMenuSmoke.py` verifies actual page transitions, image changes
and a positive window-presentation count, with isolated settings and verified
retail inputs. It covers all five settings sections, Credits, New/Load selectors,
Back and Quit/Cancel without selecting a save slot. Each invocation retains a
new `run-*` artifact directory; inspect its PNGs and `report.json`.

Default `--event-source coregraphics` posts OS events to the child PID and needs
Accessibility/event-posting and Screen Recording permission. `--event-source cocoa`
instead builds the test-only Rust `Tests/NativeMenuInput.rs` dylib and injects it
only into the private child. The helper posts NSEvents through Cocoa/winit and
captures that application's own window. This is responder-path evidence, not a
claim of physical/cross-process input or desktop-wide capture permission. Neither
mode uses engine replay or deterministic-verification input. Both require an
unlocked, active desktop session; the runner records the session state and blocks
before launching on a locked console. Missing permissions or unavailable
own-window capture are **blocked**, never passing. Black captures fail, and a
captured PNG alone does not satisfy the positive presentation-counter gate.

The Cocoa driver acknowledges separate move/down/up commands with 100 ms between
phases. Stock `WindowConsole.RenderUWindow` copies viewport pointer coordinates
into the console/root during rendering; queueing the whole gesture before that
render clicks the previous position. The driver records its cadence and posts
ordinary AppKit events; it does not write engine or menu state.

Retail pause/resume also exercises zero-radius audio sources. The Rust mixer's
reference-distance range includes zero and its inverse-distance calculation
uses unit attenuation when the denominator is zero, matching
[OpenAL 1.1 §§3.4/4.3.2](https://www.openal.org/documentation/openal-1.1-specification.pdf).
The `zero_reference_distance_preserves_finite_distance_attenuation` regression
checks rendered PCM for distant, coincident and zero-rolloff sources; this does
not restore an OpenAL runtime dependency.

Interactive CTests are opt-in on a logged-in macOS desktop, require Pillow in
the configured Python interpreter and a Rust compiler on PATH:

```sh
cmake --preset macos-arm64 -DHP2_ENABLE_INTERACTIVE_MENU_TESTS=ON \
  -DHP2_TEST_DATA_ROOT="/absolute/path/to/Data/Retail" \
  -DHP2_RETAIL_TEST_INVENTORY="/absolute/path/to/retail-inventory.json"
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^retail_native_menu_hidpi_0$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^retail_native_menu_hidpi_1$'
```

These CTests select Cocoa input with high-DPI off/on. Use the script's
`--game-ini /path/to/Game.ini` to copy existing settings into its private home;
it never edits the source INI or personal saves.

### Save completion notification

Successful saves show **Game Saved** at the top right: ivory text on a small dark
panel with a gold edge, using the existing canvas font path and HUD scale. There
is no sound, modal or input capture. The monotonic lifetime is 2.5 seconds, with a
180 ms slide in and 350 ms slide out; another success refreshes the lifetime
without jumping the panel. This is a slide/reveal, not an opacity fade: the legacy
canvas does not apply vertex alpha.

The full save policy must succeed and the primary package must actually be
written. A synchronous save notifies after returning successfully; a background
save notifies only when the parent reaps its successful child. Failed saves do
not emit success. Notifications are scoped to their Core/console owner and
cleared at engine startup and teardown. The title book suppresses them.
`save_completion_contracts` and `save_notification_contracts` exercise outcome
and clock behavior; `Tests/RetailSaveNotificationSmoke.py` captures real private
retail saves in asynchronous, synchronous and blocked-file failure scenarios.



### How the mirrored pages work (`ui_mirror`)
The stock controls stay alive, with geometry updated to the shared layout.
Their own `Paint` and pointer functions are swallowed by script pre-call hooks.
Each paint snapshots their values into the toolkit; actions run through their
original script (`Click`, `SetValue`, `SetSelectedIndex`, `Notify`).
`MouseEnter`/`MouseLeave` remain stock for tooltips and sounds. Native count
callbacks retain their order, with their drawing anchors moved into the summary panel.

The frozen retail `baseFEPage.AfterPaint` draws the old rollover texture after the
page's own paint. Its body is intercepted only on redesigned pages, including
Sound/Video; merely intercepting button `Paint` does not suppress this overlay.
Subclass paint work and stock hover state, tooltips and sounds remain intact.
`UWindowSmallButton.Paint` also needs its own hook because it draws before
delegating to the superclass.

Changing mipmaps clears GPU texture pages and the native-text atlas together.
Keeping atlas slots after deleting their GPU pages makes cached glyphs disappear
or fall back to bitmap drawing. The real-GPU
`native_text_survives_live_mipmap_changes` regression checks visible glyph pixels
across on/off/on transitions. Bitmap-text compatibility remains supported.

The shared `ui_theme` owns flat brushes, colors and logical geometry. Settings use
a vertical Display / Graphics / Audio / Gameplay / Input sidebar, consistent caption/control
columns and a common Back location. Key-binding rows use the retail arrays rather
than prototype control counts. Credits keep their native scrolling state inside
the content viewport. Arrow keys, Tab and Enter reach the toolkit before the stock
book consumes them, through the same console route for live and replay input.
Escape and active key polling remain with the stock owners.

`ui_mirror/folio` lays out the real card controls and count labels, renders the
selected retail card layers, and wraps its live description. `ui_mirror/map`
composites the original six map tiles with the original edge crops, transforms
the real map buttons and follows the stock Harry marker updates. Only the old
visual helpers are intercepted; card selection, map actions, competition state
and rewards still belong to their script owners. Challenges use the same flat
frame and live buttons.

Message boxes keep their real result/timeout/close callbacks. Their geometry is
updated after `Setup` in the tick phase, not assumed to be created while drawing.
Wrapped text controls are read from their actual `TextArea` ring buffer plus the
unfinished `Text` line; Unicode words wrap without dropping characters.

The expanded new-game/card/map/competition tour retains four `CutError` lines
already present before the rich-page redesign. Actual retail
`System/Cutscenes/00001PrivetIntro.int` has `line_2=/*` followed by `line_3=*/`.
Recovered `CutScript.GetNextCommand` strips a slash comment from `*/`, yielding
`*`, which is then treated as an actor command. This is a diagnosed retail-script
parser issue, not a clean strict campaign replay pass. No retail file or parser
was changed to silence it. Decoded bytecode, source hashes and failure logs are in
`out/task-20261113/Artifacts/settings-gpu-01/retail-cut-parser-diagnosis.json`.

Historical mirror-acceptance evidence, before the vertical redesign: replay tours through every hub icon, the Controls page and the quit dialog on the stock
build and the mirror build; most frames are pixel-identical, the rest differ only in sub-pixel text
edges (text is drawn from the page's canvas origin instead of each control's). Key rebinding,
checkboxes and Sound/Video settings were applied and saved through the mirror.

### How the hand-written Sound/Video page works
The stock page is still created by the game, so its script state, the confirmation dialogs and
the `stock_*` setting observers keep working. The Rust view hides the page's stock
controls, including Back, mirrors their values into signals and queues changes.
On the next engine tick each change is written into the stock control and raised with the
control's own `Notify(DE_Change)`, so the stock handlers and the observers run exactly as for a
click. (Calling the page's `Notify` from Rust does not reach the script-call hooks; the control's
script must forward it.)

Historical pre-redesign evidence (retail data, macOS arm64, wgpu, replay `ui_click`/`ui_click2`):
Frame limit 144 -> 30 (`FrameRateLimit=30`), Show FPS on (`ShowFPS=True`), Music volume 0,
Object detail Very Low, Textures Low were all applied and saved by clicks on the Rust page; the
screenshot matches the stock layout.

## The toolkit (`crates/hp2-ui`)

* `Store` + `Signal<T>`: state; setting a different value bumps a revision.
* Views are functions returning a `Node` tree: `col`, `row`, `spacer`, `label`, `button`, `checkbox`,
  `slider`, `select`, `number_input`; chain `.class()`, `.key()`, `.gap()`, `.padding()`, `.width(Size)`,
  `.align()`, `.justify()`, `.at(x, y)`, `.on_click()`. A `Stylesheet` maps class names to `Style`.
* `Ui` rebuilds the tree when the revision changed, lays it out (rows, columns, gap, padding, fixed /
  auto / grow sizes, alignment, justify, absolute children), routes pointer, key and text input
  (hover, press-and-release clicks, slider drag, drop-down popups, Tab focus, number editing that
  applies valid keystrokes live and clamps on commit) and paints a backend-neutral `DrawCmd` list.
* A `Skin` maps widget parts (box, list, slider track/thumb, checkbox states, button) to texture
  names or solid colors, so the toolkit knows nothing about the engine.

The retail solid skin uses bright warm-gold slider tracks, ivory handles and a visible gold
outline around dark unchecked boxes. Checked boxes use a dark tick on gold rather than an
ambiguous inset square. Hover states brighten to ivory. These interactive colors are brighter
than the decorative frame; texture-backed skins retain their own artwork, and hitboxes,
keyboard handling and settings semantics are unchanged.

macOS arm64/Metal candidate `f56f5778920b9b84a0306cf98a25d94df4261ad7955f444b2c52bf610a1c7968`
passed `ui_toolkit_contracts` and 24 native Cocoa transitions with high-DPI enabled. The actual
Display capture was inspected for slider, checked and unchecked visibility:
`out/release-repair.daz154_d/contrast-native-menu/run-01_27i1l/02-display.png`.
This is retail-only, private-HOME evidence, not a Linux/Vulkan qualification.

```rust
let store = Store::new();
let speed = store.signal(3.0_f32);
let view = { let speed = speed.clone(); move || {
    let s = speed.clone();
    col().gap(6.).child(label("Mouse Speed").class("caption"))
        .child(slider(0.2, 10., 0.2, speed.get(), { let s = s.clone(); move |v| s.set(v) }).key("speed"))
        .child(number_input(speed.get(), 0.2, 10., 2, move |v| s.set(v)).key("speed-box"))
}};
let mut ui = Ui::new(store, view, metrics).with_stylesheet(sheet).with_skin(skin);
// each frame: ui.pointer_move/down/up, ui.key, ui.text, then
let commands = ui.draw();
```

## Historical adapter plan (predates the current implementation)

Retained as design history; the status and contracts above describe the current implementation.

1. **Adapter (`hp2-engine`, new `ui_host`)**: `TextMetrics` from the native text layout (the same
   measure the canvas uses); `Skin` names resolved to `UTexture` objects (`HGame.FE*Texture`);
   `DrawCmd` replayed through `canvas_owner::native_draw_tile` / `draw_text`; clipping via the canvas
   clip; pointer, key and SDL text input routed from the platform pump while a Rust menu is up; the
   game pauses and the stock menu is not shown. A `HP2_LAYOUT_DUMP`-style screenshot test through the
   replay harness is the acceptance check for looks.
2. **Options pages first** (Sound/Video, Controls): the screens already reworked in
   `Docs/STOCK_MENU_LAYOUT.md`, reproduced in the toolkit with the same art. Retire their observers.
3. **Pause book and hub**, save/load, folio, house points, spells, cards, credits.
4. **Main menu** (`Startup.unr`): replaced by the retail title menu above; its staging scene remains hidden behind the book.
5. Delete the stock-page observers and the `stock_*` modules when nothing uses them; keep the
   UnrealScript packages untouched (retail data is never edited).

Unknown until step 1 is built: how many stock screens depend on script state that Rust must
reproduce (the book uses a 3D model and sounds; some pages call script functions), and the exact
cost of drawing text through the canvas each frame. Each screen needs its own retail screenshot
comparison before the stock version is retired.

## Vertical-menu verification (13 November 2026)

Integrated on macOS arm64 with engine features `openal,renderer-wgpu,sdl,text-coretext`,
wgpu `sdl`, audio `openal` and render `coretext`. Runtime checks used verified
`retail-only` data and `[Display] NativeText=False`. No Linux, physical-VSync or
independent C++ parity qualification is claimed.

Evidence root `A=out/task-20261113/Artifacts/settings-gpu-01`; retained producer
`B=$A/vertical-build10-producer/hp2_game_rust`, SHA-256
`276f42ab6b31762c5584a977ad4fef69de8925e3c5cf2997c895c0b630e49c81`.
`cargo-provenance.json` retains the producing executable and feature records.
`D=/Users/mike/Library/Application Support/Harry Potter 2/Data/Retail`.

Commands executed:

```sh
HP2_ARTIFACT_DIR="$PWD/$A" cmake --build --preset macos-arm64 --target hp2_macos_app
python3 -B Tests/RetailMainMenuSmoke.py --engine-bin "$B" --data-root "$D" \
  --artifact-dir "$A/vertical10-title-800" --scenario title --width 800 --height 600
python3 -B Tests/RetailMainMenuSmoke.py --engine-bin "$B" --data-root "$D" \
  --artifact-dir "$A/vertical10-pause-1280" --scenario pause --width 1280 --height 720
python3 -B Tests/RetailCinematicBarsSmoke.py --engine-bin "$B" --data-root "$D" \
  --artifact-dir "$A/cinematic-bars10"
for t in ui_toolkit_contracts stock_graphics_menu_contracts stock_input_menu_contracts \
         retail_frontend_contracts ui_host_contracts wgpu_surface_round_trip; do
  ctest --preset macos-arm64 --no-tests=error --output-on-failure -R "^$t\$"
done
```

Build, both permanent menu scenarios and all six exact CTests passed.
The isolated `ui_mirror::tests::wrapped_messages_keep_long_unicode_words_and_explicit_lines`
regression passed in `wrapped-message-contract.log`.
`final10-checks.tsv` retains every command outcome.

The throwaway tours captured 25 title/settings/return checkpoints and 24 campaign
checkpoints per size at 800×600 and 1280×720. Reviewed contact sheets are in
`vertical10-{800,1280}` and `vertical10-rich-{800,1280}`; their fixtures,
`command.json`, INIs, native logs and original PNGs remain after removal of the
throwaway drivers. `vertical8-to10-pixel-diff.json` records all 50 unchanged
title/settings frames pixel-for-pixel. `rich8-to10-pixel-diff.json` records the
expected rich-page differences, not parity.

Reviewed cinematic captures show bars on by default, hidden when off and still
hidden after restart, with subtitles retained. The expanded campaign tours still
return failure for the four diagnosed intro-script errors above. The cinematic
probe also retains those diagnostics. Neither is a clean full-campaign pass.
The fresh profile has no collected cards or won challenges; owned-card biographies,
layered cards and populated challenge rewards are not runtime-qualified here.

The signed app is staged at `dist/macos-arm64/HarryPotter2.app`; `/Applications`,
the running user game, personal saves and retail assets were not changed.
No commit, installation or release was performed.

## Menu repair verification

`out/task-script-rust/20261114T225236Z/menu-repairs-01/qualification.json` retains
the exact private executable, commands, source overlays and inspected captures.
macOS arm64 retail title (800×600) and pause (1280×720) tours passed, including
mipmaps off/on, Advanced/General navigation, Gameplay auto-jump toggle/restore,
and repeated key-binding returns. The real-GPU glyph regression, retail rollover
consumer regression and all five named menu/toolkit CTests passed. Four CTests
initially failed to compile because two test fixtures still had five buttons;
that failure and the six-button fixture correction are retained separately.
No installed app, personal saves, retail assets or default backend were changed.
