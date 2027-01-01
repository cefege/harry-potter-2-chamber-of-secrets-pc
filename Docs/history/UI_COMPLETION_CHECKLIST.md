# UI completion checklist

This is the numbered implementation and qualification backlog for the **in-game menus, HUD and console-level presentation**. Source integration and exhaustive runtime qualification are separate: the finite toolkit views are integrated, while the original game scripts retain gameplay, lifecycle, actions and dispatch.

**2026-11-12 architecture correction:** the rejected timer/health/combat/aux
body installers and health-scope probe are disconnected from `ui_hud::install`.
The complete base spell selector now uses a Rust view model, `hp2-ui` image/text
nodes and the existing host bridge (`ui_spell_selector.rs`). Gameplay remains
script-owned. UI-20–22 remain open. A distinct stock control with
`HP2_STOCK_HUD=0` now reproduces the same loss-cutscene CutError. All four
active-selector frames (450/510/570/600, selection 1→2→3→1) are PNG-byte-identical
between stock and toolkit at 800×600, including readable 1/2/3 labels. Both
full scenarios still FAIL qualification; cutscene frames 630 and 700 differ,
and neither difference is waived. No cue investigation or unchanged retry ran.
Four exact CTests and the shipping build passed in the preceding implementation
scope, after its retained compile failure was corrected. Evidence:
`out/task-20261112/Artifacts/hud-selector-01/HANDBACK.md` and
`out/task-20261112/Artifacts/hud-selector-stock-02/`.
Historical current-host/counter descriptions below are superseded, not new
implementation instructions. Shared Core additions remain; no blanket rollback
or full-HUD acceptance is claimed. Counts are unchanged.

### Whole-HUD source cutover — bounded delivery gate, 2026-11-12

**User-approved delivery gate:** finish the replacement UI, verify normal reachable screens/interactions, and report exact blocked edge cases; do not keep investigating or repairing unrelated engine/cutscene failures. This changes qualification depth, not feature scope. Decision: `out/task-20261112/Artifacts/whole-hud-01/delivery-authorization.json`. The exhaustive row gates below remain an honest follow-on qualification ledger, not prerequisites for this bounded handback.

UI-48 and UI-50 have actual 800×600 bitmap/native-text acceptance. The other integrated rows retain their explicit edge gates; implementation is not missing merely because a qualification row remains open. No reachability exclusion, feature-default promotion or independent native-parity claim is implied.

- Seven individually selected CTests and the shipping build passed in
  `families-04`: `ui_toolkit_contracts`, `ui_host_contracts`,
  `ui_hud_contracts`, `canvas_compatibility_contracts`,
  `console_vm_native_owner_contracts`, `render_console_contracts`, and
  `scripted_texture_vm_native_owner_contracts`. This includes a real-Core,
  actual-Canvas empty-caption cursor/font regression, not a mock draw-call test.
- Player health and the ordinary Bean-room timer each matched stock across
  five complete decoded RGBA frames. LLDB hit the real Rust health/timer
  callbacks and both inspected processes continued to exit0. These bounded
  captures do not qualify low/empty/healing/hold/fade, enemy health, numeric
  tuning, gold-card or expiry states.
- Whole finite source-level components are integrated for selector, magic,
  countdown, health, status groups, vendor, pickups, popups, Quidditch,
  challenges, lessons, cutscene text, console presentation and auxiliary
  candidates. ScriptedTexture house-score plaques also compile. Source
  integration is not evidence that their real gameplay entries ran.
- Shared pickup `DrawActor` now uses the canonical typed native owner rather
  than silently invoking an indexed native as a script event. Vendor/page
  texture reads preserve their original positions relative to reentry.
  Review also corrected integer console clipping and cutscene painter lookup
  order/null-centering behavior. Runtime qualification remains open.
- First failures are retained: `families-01` rejected a console UTF-32/String
  mismatch; `families-02` exposed an incorrect exact-fit boundary test input;
  `families-03` rejected an unaligned reference in the new packed-Canvas test.
  Each succeeding run followed a specific source correction; none erased
  the first failure.
- Selector's seven size/provider pairs retain all49 complete-frame comparisons
  and remain failed/open. NativeText=True/backend readiness was observed, but
  actual font identity was not logged. An additional `console-startup-01`
  pair matched frames10/30/50/90 and differed at140. It used the stock smoke
  gameplay fixture, not a proved main-menu interaction fixture. That requested
  frame lies after the logged127-frame replay; uncontrolled tail timing is
  under investigation, not waived.
- Rejected exclusive timer/health/combat/aux/sports walkers, contracts and
  mechanics tests are removed, including the orphan lesson-admission test.
  Independently consumed Core callback/statement facilities and Canvas
  fixtures remain; blanket shared-Core deletion is not authorized.
- The final prepared-overlay census checks all488 indexed entries,
  104packages and42maps, with6607 decoded script spans and no package/script/
  default decode failures. Static completeness does not establish dynamic
  reachability. The newly identified Weapon overlay and house-score plaques
  receive UI-51/UI-52 below rather than disappearing inside inventory closure.
- The user explicitly authorized moving only canonical Weapon.RenderOverlays'
  inline render-coupled muzzle timing into its complete finite Rust adapter.
  Firing/damage/input policy, native movement/rendering and callback ordering
  remain unchanged. This is an architectural exception, not runtime acceptance.

Evidence and exact commands:
`out/task-20261112/Artifacts/whole-hud-01/` (`SHARED-RESULT.md`,
`SELECTOR-RESULT.md`, `families-01/` through `families-04/`,
`health-entry-01/`, `countdown-bean-01/`, `route-debug-01/`,
`route-debug-02/`, `console-startup-01/`, `entry-matrix/`,
`weapon-boundary/authorization.json`).
Platform: macOS arm64, Release sdl/openal/renderer-wgpu/text-coretext;
retail captures use the prepared488-entry overlay, not authenticated media.
CTest data-none/prototype results are not retail interaction qualification.

### Retail acceptance checkpoint — 2026-11-13

**No additional row closed.** Current finite-view integration is retained; this
run adds behavioral and real-retail evidence, not a claim that all scripts have
been removed or that the exhaustive gates below are complete.

- The four individually selected CTests passed: `ui_toolkit_contracts` (20 child
  tests), `ui_host_contracts` (1), `ui_hud_contracts` (24), and
  `canvas_compatibility_contracts` (9): **54 passed, none failed or ignored**.
  Their configured data-none/prototype labels are not retail interaction proof.
  Shipping `cmake --build --preset macos-arm64 --target hp2_game_rust` passed.
- Added painted-geometry assertions for health fill, magic bar/slider, vendor
  composition, optional popup pieces and Quidditch bar crops/tint. These are
  test-only changes, not a new gameplay or rendering policy.
- Producer executable SHA256:
  `276f42ab6b31762c5584a977ad4fef69de8925e3c5cf2997c895c0b630e49c81`;
  it is unchanged from the retained modern-menu build10. All three producer
  files and relevant preimages/results are retained.
- Native cases use macOS arm64 Release `sdl/openal/renderer-wgpu/text-coretext`,
  the verified prepared488-entry retail overlay and isolated private profiles.
  Overlay/index consistency is not authentication of original media.
  Health, ceremony, sports and console captures use bitmap text and actual
  OpenAL loopback; the stock control uses variable presence (`HP2_STOCK_HUD=0`).

| Actual case | Runtime/coverage result | Complete decoded RGBA result |
|---|---|---|
| Entry health edges | Both processes exited0, consumed753replay frames, no CutError; inspected full/partial/empty fills and damage/healing tint changes. Debug text overlaps the health region, limiting fine visual inspection. | All12requested frame pairs exact; no masks/tolerance. |
| Entry health edges, no debug overlay, requested1280×720 | Stock consumed753frames and exited0; toolkit exceeded180seconds without a native replay-completion marker. No timeout extension or retry. Full/partial/empty fills and red/green changes are unobscured. | All12requested frame pairs exact at captured2560×1440; incomplete runtime still fails qualification. |
| Entryhall house-score candidate | Both processes exited0, but each retained334contextual CutError lines. No actual plaque callback/value/lifetime visibility proved. | 1of4pairs exact; differing-pixel counts43040/0/17230/17238. |
| Quidditch intro/action candidate | Both exceeded180seconds; incomplete replay/captures, each with the authored MatchRot command error. No cue repair or timeout extension. | Asymmetric3vs4frames; 1of3common pairs exact. Not acceptance. |
| Ch1 challenge intro/action candidate | Both exceeded180seconds; incomplete replay despite no contextual CutError. Active/tally/hold route not proved. | 0of3captured pairs exact; later requested frames absent. |
| Console open/close, first attempt | Backquote opened the actual System Console and Escape closed it. Both exited0 without CutError, but231input frames exceeded the supplied220tick budget. | All5requested pairs retained; 4exact. Pause frame40 differs by4121pixels and remains open. |

The new ordinary-key `Backquote` replay alias maps to retail ConsoleKey192;
`input_script_contract` passed individually. The console fixture's budget was
corrected to240 without changing its sequence or dropping captures. The corrected
run consumed all231frames on both paths without CutError, but still retains the
same4121-pixel pause-frame difference. Physical typing/history/focus remains
unproved: native post-event and screen-capture permission checks both returned false.

Inspection localizes the pause difference to counter values: toolkit values
align at the right of the modern rows; stock-presence values overlap labels.
The full paired image is retained. This observation does not waive the exact
comparison failure or establish its underlying Canvas/layout cause.

The first native-text LLDB measurement matched no selector call because it
filtered the source filename rather than Rust module name. The corrected filter
matched the real selector stack, but the global `$x0` expression failed. A third,
frame-local measurement succeeded: actual `SelectorTarget` rendering calls
CoreText with **TimesNewRomanPSMT17.50pt**. Frame450 was inspected with all three
labels present. This is font/owner evidence, not complete UI-22 acceptance: the
known two Duel loss-cue CutError lines remain. Both failed observer attempts are
retained. Initial pre-launch Pillow import failures are also retained separately;
later captures explicitly use the already-installed user-site Pillow path.

The exact `canonical_save_reload_smoke` CTest passed and actually loaded Entry,
Adv1Willow and a newly created private Save9. However, the retained raw log has
six contextual CutError lines in three blocks after reload; helper success does
not establish a clean save/load runtime. Its report's data-none/profile label
does not describe the explicit verified-retail data root used by the command.

The42-map sweep classified every map as an actual playable-level game launch,
with no helper budget/resource failure. Its helper exited0, but strict review
found contextual CutError in22maps and the parent qualification exited1.
These are retained failures, not42clean runtime passes; no cue/VM repair or
reachability exclusion is authorized by this checkpoint.

Current requested800×600cases actually capture1600×1200PNGs; the requested
1280×720case captures2560×1440. Pixel results use those complete actual extents.
PNG dimensions alone do not prove Canvas field values or font-threshold coverage.
No GPU-performance improvement, rendering-policy change or new default is claimed.

**Status: finite views integrated; exhaustive acceptance blocked.** The ledger
remains18prior functional-evidence rows and34open rows. No app install, release,
tag, packaging operation or personal-data modification was performed.

Evidence and exact commands:
`out/task-20261113/Artifacts/hud-acceptance-01/`:
`HANDBACK.json`, `checks/{results.json,*-child.log,shipping-build.log,final-producer/}`,
`effective-scenarios-02.py`, `capture.py`, `capture-driver-provenance.json`,
the named scenario directories, `pictures/`, `actual-capture-dimensions.json`,
`selector-font-identity{,-02,-03}/`, the two font-observer diagnoses,
`final-checks/{results.json,raw-cuterror-observations.json,save-reload-raw-observations.json}`,
`additional-visual-observations.json`, `native-input-capabilities.json`,
`capture-failure-diagnosis.json` and `console-budget-diagnosis.json`.

**Selector boundary follow-on:** `selector_thresholds.py` completed all ten
current-producer retail processes with OpenAL loopback and the complete780-frame
input consumed. Every case retained both eight-frame inventories and full RGBA
comparisons; all five pair-level strict qualifications failed. No captures were
dropped. Requested dimensions are not backing-image or proven Canvas dimensions:

| Requested size | Captured PNG size | Exact full-frame pairs | Raw CutError lines per process |
|---|---|---|---|
|512×600|1024×1200|3/8|336|
|513×600|1026×1200|1/8|2|
|640×600|1280×1200|2/8|2|
|641×600|1282×1200|0/8|2|
|1280×720|2560×1440|7/8|0|

The wide pair is runtime-clean, including frames630/700/775, but introductory
frame10differs by97,149pixels. The512pair reaches an Entryhall scene by775and
retains additional contextual errors; no cause is attributed to width or HUD
code. All80full pictures were inspected; selector icons, selection changes and
later cutscene/disappearance are visible where captured. Exact state timing
differs across cases. This is additional evidence, not a clean replacement for
the original failed Duel01scenario or acceptance of UI20–22. Retained:
`selector-threshold-results.json`, `selector-boundary-observations.json`, each
case's raw logs/results and `pictures/selector-boundary-*-all-full-frames.png`.



**Additional ordinary retail routes, same final producer.** The seven pairs in
`next-route-results.json` all consume their complete fixture inputs and exit0 with
actual audio loopback. All complete frame sets remain symmetric. The combat,
numeric-timer and menu/binding processes have no contextual CutError; natural bean
expiry/travel retains334CutError lines per process. Every pair still fails strict
whole-frame acceptance: no pixels are masked and no tolerance is added.

The actual numeric timer shows1→2→off→4 at800×600 and1280×720, while its bar keeps
depleting. Original-pixel timer detail pictures show those values on both paths;
nonzero complete-frame differences remain elsewhere in the scene. The separate
natural-expiry sequence shows the depleted timer, transition and subsequent
Entryhall, not a synthetic actor/field assignment. It does not clear the
post-travel errors or establish every duration/callback branch. Actual ordinary
Duel casts and spell selection also complete without CutError; a green opponent
bar is not proof of zero health, End or every opponent-head variant.

Settings runs visit Display, Graphics (Advanced and General), Audio, Input and
key bindings, Back and world resume at both sizes. Each has10/14exact full-frame
pairs; four paused-menu pairs retain7202/9198different pixels at the two sizes.
Both private Game.ini files actually save `CinematicBlackBars=False`. The separate
binding run selects Forward, captures ordinary replayedJ, then cancels a second
poll withEscape without losingJ; logs show `ProcessKey` and private User.ini saves
`j=MOVEFORWARD | BUTTON BBROOMPITCHUP`. It has7/11exact pairs. These are real
rebinding/configuration effects, not merely input-delivery assertions. Physical
event-post denial does not block this route; arbitrary text/history, restart
consumer effects and the rest of the controls are not thereby qualified.

Current-producer recording/replay/inactive regression has six clean native
processes and7/10exact full-frame pairs. All three differences are confined to
actual differing FPS numerals at the top-right:150,145and248pixels, respectively.
The helper exits0 despite these differences; parent exact-pixel acceptance is
false. The `.rep` creation/consumption and inactive/ended indicator pictures are
retained; this is not pause, single-step or physical-stop proof.

Exact commands, raw logs and complete comparison records remain in
`out/task-20261113/Artifacts/hud-acceptance-01/{next-route-results.json,next-route-observations.json,saved-config-observations.json,final-replay-pixel-observations.json}`.
All144full pictures for the seven routes and20recording/replay pictures were
visually inspected. These observations close no additional exhaustive row.

**Status and real saved-configuration consumers.** Authored HPConsole status execs
complete all570input frames at both sizes without CutError. Each has14/17exact
full-frame pairs; three paused-page pairs retain6740–6742/8806–8809different
pixels. Actual icons/counts, bronze3/50with the selected card description, and
house points10/40/20/30are visible on their real pages. Stars, every item subtype,
all group visibility/order transitions and vendor dependencies remain open.

A separate restart from the actual private saved Game.ini restores the unchecked
Cinematic black bars control and resumes the world: both245-input runs are clean,
with4/8exact pairs. The first saved-User.ini restart is a retained harness
preparation failure before either native process launches: raw CRLF decoding
defeated the additional-binding section regex. The artifact helper now follows
the existing read_text newline-normalization convention; no production parser,
fixture, capture, tick or timeout changes. The corrected350-input runs are clean,
with9/13exact pairs. The real restarted page shows Forward `Up or J`; after
resume and the ordinary15-frameJhold, ShowPos changes80,48,-83→128,48,-83→153,48,-83
on matching full frames. This proves an actual persisted binding consumer effect,
not just an INI string. The four remaining paused-menu differences are retained.

The distinct FPS-disabled recording/replay/inactive measurement has six clean
native processes and10/10exact complete-RGBA pairs. All20pictures were inspected.
It retains rather than replaces the FPS-enabled differences above; physical
pause/single-step/stop and broader font/size gates remain open.

Evidence: `final-followon-observations.json`, `binding-restart-first-failure.json`,
`key-binding-restart-800-02/`, `final-replay-fps-off-observations.json` and the
original source/configuration identities under the same artifact root. All84
status/settings-restart captures and26corrected binding-restart captures were
visually inspected. Exhaustive row counts remain unchanged.

### Additional inventory and real pickup navigation

The production registry and retail `FEInGamePage.Notify` expose `FEChallengesPage`, but the old 52-entry ledger had no explicit Challenges row. UI-53 corrects that omission; current counts are 53 numbered entries, 18 with prior functional evidence and 35 open. No exhaustive entry is newly closed.

`pickup-navigation-bean-01` runs the full 381-frame ordinary W-movement fixture on the retail Bean room with the identified final producer, bitmap text and deterministic loopback audio. Both native exits are 0 and consume all input, but each retains 334 contextual cue-error lines after travel; strict runtime acceptance fails. All 30 captured scene images were inspected. Frame 150 visibly shows four collected beans. Only 3/15 complete RGBA pairs are exact. Actual collection does not establish `HPHud` registered pickup slots or admission to the canonical Rust `DrawActor` leaf. The retained release producer cannot resolve a source breakpoint at `ui_pickups.rs:40`; no game was launched for that offline symbol inspection and no breakpoint hit is claimed. See `pickup-navigation-observations.json` and `pickup-admission-source-symbol-limit.json`.

The inspected `status-real-execs-800-01` pause pair at frame 365 explains its 6,740 changed pixels: the toolkit places 7 beans, 10 house points, 2 potions, 3 mucus and 4 bark in modern right-aligned rows; stock-HUD-presence mode draws those quantities at legacy positions overlapping the modern labels. This toggle is not a complete stock-menu-layout reference. The full difference remains recorded, not masked or waived; no unrelated divergent frame is diagnosed by inference. See `pause-counter-reference-observations.json`.

### Actual remaining menus, dialogue browser and FPS consumer

All scenarios below use the same identified release producer, prepared retail overlay, isolated homes, bitmap text and deterministic loopback audio. Every captured complete scene pair was inspected; strict full-RGBA differences remain unchanged.

| Scenario | Input frames | Native exits | Contextual cue errors | Exact complete RGBA pairs |
|---|---:|---|---:|---:|
| `remaining-menu-pages-800-01` | 893 | 0 / 0 | 0 / 0 | 19 / 25 |
| `language-browser-800-01` | 193 | 0 / 0 | 0 / 0 | 4 / 7 |
| `fps-checkbox-first-open-800-01` | 270 | 0 / 0 | 0 / 0 | 3 / 8 |

The menu route actually opens Quidditch, Wizard duelling, empty Challenges and Map, and returns with Back. The Quit modal displays Yes/No; both raw logs record `HPMessageBox button clicked No`, and the world resumes. Its later second pause opening does **not** occur: subsequent candidate Options/Display/FPS coordinates stay in the world and are not settings evidence. The full failed subscenario is retained, not shortened or retried.

The separate first-open FPS route uses the verified Display checkbox location without the preceding modal. Actual captures show unchecked/no FPS, then checked/top-right FPS, then resumed gameplay with FPS still visible. This proves the live checkbox consumer, not persistence, complete lifecycle, physical-output performance or a repaired modal-reopen route. Timing-dependent numerals and all pause-layout differences remain in the comparison.

The actual dialogue browser is **not fully ported**: stock title, Status/Name/Text headers and scrollbars remain around a modern empty Language body. The indexed retail profile has `HPDialogKeys.int` but no `HPKeys` localization input, while authored `LoadDialogKeys` asks for `Localize('all','key_N','HPKeys')` and stops on a missing-value marker. [INFERENCE] This is consistent with the empty list; live `MasterCount` was not debugger-observed. No populated row, selection, subtitle/audio consumer or whole-Rust browser chrome is qualified. Do not rename localization packages, fabricate rows, add developer/beta data or silently exclude this interface. This finding supersedes earlier blanket finite-view integration claims.

Evidence: `remaining-routes-commands.json`, `remaining-menu-observations.json`, `language-browser-observations.json`, `language-browser-data-limit.json`, `language-browser-loading-contracts.json`, `fps-checkbox-consumer-observations.json`, and `pictures/`. All current exhaustive counts remain 53 / 18 prior / 35 open.

### Focused UI repair and readable retail source — 2026-11-13

This supersedes the preceding checkpoint's incomplete browser chrome and failed
post-modal reopening, not its retained first-failure evidence. No exhaustive row
is closed. The focused changes are integrated and sampled normal-flow behaviour
is verified; the full qualification ledger remains open.

- The canonical root `WaitModal` now decides whether a live message-box pointer
  should receive a key. A closed, hidden modal no longer intercepts Escape and
  leaves the book's open flag out of sync. No forced visibility, pointer clearing
  or invented dialog result was added.
- A dedicated Rust dialogue-browser composite replaces the title, panel,
  Status/Name/Text headers, rows and scroll chrome. Native windows still own
  focus, selection, scrolling, resize and subtitle/audio actions. Admission checks
  the actual known function signatures before replacement drawing. In particular,
  `UWindowGrid.Paint` and `FELangGrid.PaintColumn` use `MouseX/MouseY`, not `X/Y`.
- Final immutable game SHA256:
  `7cbe868d9f8716f7482fd62e6b37292feaebcd7d24d6f2b2d8c4ad26a1b59d48`.
  The full original193-input/220-tick browser scenario and893-input/920-tick
  modal scenario each ran both variants with private prepared-retail homes,
  `NativeText=False` and verified OpenAL loopback. All four native exits were0,
  all inputs were consumed and there were zero contextual CutErrors.
- Actual browser admission reports `MasterCount=0`,9windows. All14complete
  browser scenes were inspected: the new chrome and honest empty-data message
  appear, Escape returns to the world and the next Escape reopens Pause.
  The modal route now completes No → resume → reopen → Options → Display →
  Back → resume, including another complete loop. Of82current complete modal
  scenes,81are RGBA-identical to the already inspected repaired scenario; the
  remaining current Options scene was inspected in full.
- Strict comparisons still return1: browser4/7and modal19/41complete RGBA pairs
  are equal. Stock-HUD number placement and FPS-dependent digits remain visible,
  without masks, tolerance, dropped captures or shortened replay. Pause counters
  appearing on Options remain an existing unresolved presentation issue. These
  controls use modern menus plus the **presence** of `HP2_STOCK_HUD=0`; they are
  not independent stock-menu or original-C++ parity evidence.
- Each exact final `ui_toolkit_contracts`, `ui_host_contracts`,
  `ui_mirror_contracts`, `ui_hud_contracts` and
  `canvas_compatibility_contracts` CTest passed1/1. Child results are respectively
  20,1,3,24and9passed, with zero failures/ignored. The first four are data-none;
  the canvas test's configured data-prototype label is not a prototype game
  launch or retail qualification.

Readable-source tooling is now the default instead of manual bytecode-tree
inspection: published MIT `Eliot.UELib`1.12.0 (the library behind
[UE Explorer](https://github.com/EliotVU/Unreal-Library)) runs in a private,
verified official .NET SDK. An artifact-only HP2 branch uses its public extension
API to supply the actual v79opcode layout and262native names from retail metadata.
The library and shipping Rust dependencies are unchanged. Automated bulk export
produced827HGame and78UWindow `.uc` classes,109,424lines. The same four read-only
retail inputs have identical before/after hashes. The original stored source text
is stripped; this is reconstructed readable source, not recovered comments or a
completed Rust translation.

The export is **not** a semantic-equivalence or recompilation qualification.
All retained bulk diagnostics are structured default-property size errors:
181in30HGame classes and73inoneUWindow class. Those defaults still require the
actual package-property reader. The eight inspected UI exports have no searched
unresolved-native or bytecode-error markers; the two `FEBook` default-property
errors remain explicit. Use bytecode/metadata cross-checks for ambiguous output,
not hand reconstruction as the primary workflow. No authored scripts, missing
localization inputs or gameplay/cue state were changed to make a scenario pass.

Evidence and exact commands:
`out/task-20261113/Artifacts/hud-vm-repair-01/REPAIR_HANDBACK.md`,
`integrated-repair-observed-results.json`, `browser-admission-language-01/`,
`integrated-menu-reopen-01/`, `checks/integrated-final-*-01*.log`,
`tooling/retail-source-all-01/qualification.json` and `pictures/` under that root.
Retain the earlier binding-setup failure, reflected-signature crash and overbroad
admission rejection; no unchanged retry replaced their evidence.


## Counts

- **18 groups with functional evidence:** 13 menu/dialog pages, 3 HUD primitives, and the newly qualified ShowPos/TimeDemo views. The16prior groups were not all rerun during this checklist audit.
- **32 presentation groups with remaining qualification gates:** finite components are source-integrated; per-row interaction, lifecycle, resource and visual edges remain recorded below. These are not32unwritten interfaces. Reachability gaps are not silent exclusions.
- **2 final gates:** inventory closure and end-to-end acceptance.

**53 numbered entries; 18 with functional evidence and 35 open.** No new exhaustive qualification or accepted exclusion is claimed. Entries 42–43 track inventory/integration closure; 44–45 came from the first audit, 46–50 from the console inventory, and 51–52 from the complete owner inventory. UI-53 explicitly records the previously omitted Challenges menu discovered in the production registry and the retail pause-menu action. Historical 52-entry checkpoints below remain historical evidence. Any additional discovered UI must receive its own explicit row.

The production `ui_mirror::PAGES` registry contains eleven generic pages plus `HPMessageBox`; the dedicated dialogue-browser composite and hand-written settings view bring the total to fourteen menu/dialog interfaces. `FEChallengesPage` was missing from the numbered ledger despite appearing in both that registry and retail `FEInGamePage.Notify`; it is now tracked as UI-53, not silently included in another page. HUD inventory is grounded in `full-hud-inventory-01/INVENTORY.md`. The prepared retail overlay establishes local index/checksum consistency, not authenticated original media or independent C++ parity. Historical documentation does not qualify current production paths.

## What closes an exhaustive qualification entry

1. Its intended drawing/layout policy runs through the real production entry. Test-only bridges, compilation and generic canonical replay alone do not close it.
2. Its listed visible states and interactions work. Keep canonical gameplay state, callbacks, warnings, partial effects and ownership behavior unchanged.
3. Relevant exact behavioral tests pass. Exercise the actual game route and inspect retained frames; compare with stock drawing without hiding differences or refreshing goldens implicitly.
4. Preserve bitmap text and the stock override. An opt-in or sampled component-only result stays partial until the matching runtime acceptance and any separately required promotion decision.
5. Record the command, actual result, profile, executable/source identity and evidence path on this entry. An unresolved failed required comparison keeps it open.

The current menu design uses modern vertical navigation and Display/Graphics/Audio/Input settings while retaining stock game actions. Earlier artwork-retention descriptions are historical, not authority to restore the removed illustrated menu chrome. Finishing the UI does not mean rewriting gameplay scripts or retail packages.

## Implemented menus/dialogs — 14

| ID | Element | Existing implementation / final regression to retain |
|---|---|---|
| UI-01 | Main/startup menu (`FEMainPage`) | Mirrored Rust controls/input. Recheck every actual start/profile/load/navigation/quit action present on the page. |
| UI-02 | Pause/book hub (`FEInGamePage`) | Mirrored Rust controls/input. Recheck open, resume, navigation and every actual save/load/exit action present. |
| UI-03 | Options hub (`FEOptionsPage`) | Mirrored controls. Recheck page navigation and Back. |
| UI-04 | Controls/key bindings (`FEInputPage`) | Mirrored controls. Actual Forward→J capture, Escape cancellation and saved-User.ini restart are proved, including world movement80→128→153withJ. Both corrected restart processes are clean;9/13full-frame pairs are exact. Remaining bindings, mouse controls and text-editing gates remain open. |
| UI-05 | Display/Graphics/Audio/Input settings (`ui_pages`) | Hand-written Rust settings views. Actual section/subsection navigation, bindings, Back and resume at800×600/1280×720 are observed. CinematicBlackBars=False saves and its unchecked control restores after restart. Whole-frame paused-menu differences remain; every control, apply/confirmation and rendered cutscene effects are still open. Key rebinding remains UI-04. |
| UI-06 | Folio/card collection (`FEFolioPage`) | Mirrored controls; stock artwork retained. Real status execs yield bronze3/50, visible collected cards and selected-card description at two sizes with matching full frames. Category/item/page-selection interactions and complete lifecycle remain open. |
| UI-07 | House points page (`FEHousepointsPage`) | Mirrored controls. Actual awarded10/40/20/30values, page entry and Back are pictured on matching full frames at two sizes. Remaining navigation/state and lifecycle gates remain open. |
| UI-08 | Quidditch menu page (`FEQuidPage`) | Actual retail route displays six match tiles and Play match buttons; Back works. No match selection/action or unlocked/locked progression is qualified. Remaining sizes, fonts and bitmap/resource/lifecycle gates stay open. This is NOT the gameplay HUD (UI-23–24). |
| UI-09 | Duelling menu page (`FEDuelPage`) | Actual retail route displays ten ranked names; Back works. No duel selection/action or rank/lock progression is qualified. Remaining sizes, fonts and bitmap/resource/lifecycle gates stay open. This is NOT the duel HUD. |
| UI-10 | Map page (`FEMapPage`) | Actual retail route displays the map and available markers; Back works. Marker selection/actions, alternate map states, sizes, fonts and bitmap/resource/lifecycle gates remain open. |
| UI-11 | Credits (`FECreditsPage`) | Mirrored controls. Recheck display and navigation. |
| UI-12 | Language/dialogue browser (`FESoundBrowser` / `FELangGrid`) | Dedicated Rust composite chrome/rows are integrated. The retained final retail route admits9windows with actual `MasterCount=0`, displays modern title/headers/scroll arrows and an honest empty-data message, then resumes/reopens Pause correctly. Populated rows, selection/subtitle/audio, long strings, custom overrides, sizes, fonts and lifecycle remain unqualified. `HPKeys` is absent from the prepared retail index; do not substitute `HPDialogKeys` or non-retail assets. Strict comparison remains4/7exact; this exhaustive row stays open. |
| UI-13 | Message/confirmation dialogs (`HPMessageBox`) | Canonical `WaitModal` repairs the retained hidden-live-modal key-routing defect. On the final integrated producer, No dismisses Quit, Escape resumes, the next Escape reopens Pause, and two Options/Display/Back/resume loops complete. All893inputs and41captures per variant are retained; both native exits0/zeroCutErrors. Strict comparison remains19/41exact. Accept, other dialog kinds, remaining close/focus restoration, sizes, fonts and lifecycle stay open; the preceding failed reopening remains historical evidence. |
| UI-53 | Challenges menu (`FEChallengesPage`) | **Open.** Corrects the production-registry/retail-action inventory omission. Actual ordinary pause navigation shows “No Challenges Have Been Won”; Back works, with an exact complete scene pair. Populated names/scores, selection/actions, sizes, fonts and bitmap/resource/lifecycle gates remain unqualified. |

These rows record implementation and previous evidence where available, not a newly completed 53-entry regression. All remain in the final regression gate.

## Implemented HUD primitives — 3

| ID | Element | Existing implementation / boundary |
|---|---|---|
| UI-14 | Subtitle/card-description text drawing | Rust wrapping, centering and shadow. Full manager/state closure remains UI-37. |
| UI-15 | Letterbox/border drawing primitive | Rust border and existing slide drawing. Full cutscene manager interactions remain UI-37. |
| UI-16 | Ordinary status icons and counts | Rust base item/count drawing: beans, potions, keys, cards and similar counters. Group placement/visibility remains UI-36; health is UI-17. |

## Integrated HUD views — remaining qualification, 22 groups

| ID | Element | Current state | Required to close |
|---|---|---|---|
| UI-17 | Player health | TOOLKIT INTEGRATED — EDGE GATES OPEN | `ui_player_health.rs`; completed Entry edge replay has12exact stock pairs. A separate no-debug-overlay wide run unobscures full/partial/empty fills and red/green changes: all12pairs exact, but toolkit exceeded180seconds and did not complete the753-frame replay. Precise Hold/Fade/lifecycle and resource/custom-callback edges, remaining viewport coverage and the retained BeanRewardRoom failure keep this open. |
| UI-18 | Enemy health | TOOLKIT INTEGRATED — EDGE GATES OPEN | `ui_enemy_health.rs`; complete784-input ordinary Duel casts/selector route is CutError-free on both paths, but some full frames differ and the opponent bar stays green. Actual partial/empty, concrete head variants and disappearance remain unqualified. Start/End and gameplay remain script-owned. |
| UI-19 | Magic-strength meter | TOOLKIT INTEGRATED — EDGE GATES OPEN | `ui_magic_strength.rs`; actual strength transitions, visibility and numerical/Canvas effects remain unqualified. No added clamp. |
| UI-20 | Spell-selector layout | TOOLKIT IMPLEMENTED — ACCEPTANCE OPEN | Whole base view integrated. Initial800×600active samples match stock; their original CutError failures remain. Current requested1280×720complete780-input route is clean with7/8exact pairs; the ordinary784-input casting route also completes cleanly but has some pixel differences. Exact Canvas/font-threshold branch coverage and complete lifecycle remain open. |
| UI-21 | Spell icons | TOOLKIT IMPLEMENTED — ACCEPTANCE OPEN | All three selected/unselected images use toolkit nodes and the Canvas bridge; sampled stock comparison is exact. Custom subclasses/callback routes remain stock. Missing-resource and additional scaling contracts remain open. |
| UI-22 | Hotkey labels/text | TOOLKIT IMPLEMENTED — ACCEPTANCE OPEN | Whole-view label nodes replace the rejected X/Y interpreter migration. All three labels and selection changes match stock exactly in four requested800×600frames with NativeText=False; stock-presence override=0 is exercised. A separate native-text measurement observes actual SelectorTarget/CoreText TimesNewRomanPSMT17.50pt and all three labels in frame450. Other sizes, Canvas-state and complete lifecycle qualification remain open. Both full runs retain the same loss-cutscene CutError; do not restart the VM/cue-probe project. |
| UI-23 | Quidditch power/progress bar | TOOLKIT INTEGRATED — EDGE GATES OPEN | `ui_quidditch_bar.rs`; painted empty/half/full crops/tint are behavior-tested. Actual intro frame900matches stock and shows the live HUD, but both new full scenarios time out with MatchRot CutError and incomplete/asymmetric captures. Full/flashing/idle and lifecycle remain unqualified. |
| UI-24 | Quidditch score/tally/hold | TOOLKIT INTEGRATED — EDGE GATES OPEN | `ui_quidditch_score.rs`; actual score changes, tally, house-point tally, post-tally hold and cutscene interactions remain unqualified. |
| UI-25 | Challenge score/tally/points | TOOLKIT INTEGRATED — EDGE GATES OPEN | `ui_challenge_score.rs`; Ch1 intro now has inspected pictures, but both scenarios time out with later requested frames absent; all3captured full-frame pairs differ. Actual active/tally/hold/points-hold states remain unqualified. |
| UI-26 | Spell-lesson instructions/round/result | TOOLKIT INTEGRATED — EDGE GATES OPEN | `ui_spell_lesson.rs`; real DADA approach now starts the authored intro, but complete rounds/results/visibility remain unqualified. Existing entry-cutscene errors are retained, not repaired. |
| UI-27 | Standard countdown timer | TOOLKIT INTEGRATED — EDGE GATES OPEN | `ui_countdown.rs`; ordinary countdown pictures and real numeric1→2→off→4 routes at two sizes are observed. Complete-frame differences remain. Natural expiry/travel is pictured but retains334contextual CutError lines per process; all callback/override and Canvas edges remain unqualified. |
| UI-28 | Bean-room timer variant | TOOLKIT INTEGRATED — EDGE GATES OPEN | Ordinary countdown, near-zero and natural-expiry transition into Entryhall are pictured with complete381-input replays. Both paths retain334post-travel CutError lines; duration variants/restart and complete lifecycle remain unqualified. Gameplay policy stays canonical. |
| UI-29 | Gold-card timer variant | TOOLKIT INTEGRATED — EDGE GATES OPEN | Gold graphics/override are integrated in `ui_countdown.rs`; actual initialization/start/stop/restart/expiry remain unqualified. |
| UI-30 | Timer tuning/debug display | TOOLKIT INTEGRATED — EDGE GATES OPEN | Actual retail HPConsole ShowTimer execs produce numeric1→2→off→4 at800×600/1280×720; original-pixel details show matching values and bar depletion. Unmasked whole-frame comparisons still differ; tuning setters, callbacks and complete Canvas state remain open. |
| UI-31 | Vendor interface | TOOLKIT INTEGRATED — EDGE GATES OPEN | `ui_vendor.rs` covers VendorTransaction, MakePurchase, NotEnoughBeans and DrawVendorBar; successful/failed purchases, inventory effects and transitions remain unqualified. |
| UI-32 | Flying/registered pickup display | TOOLKIT INTEGRATED — EDGE GATES OPEN | `ui_pickups.rs` retains typed native DrawActor; none/one/multiple pickups, depth, registration/removal and draw order remain unqualified. |
| UI-33 | Spell-page popup | TOOLKIT INTEGRATED — EDGE GATES OPEN | `ui_popups.rs`; actual content, overlap, dismissal and deletion remain unqualified. |
| UI-34 | Warning popup | TOOLKIT INTEGRATED — EDGE GATES OPEN | `ui_popups.rs`; actual text, overlap, dismissal and deletion remain unqualified. |
| UI-35 | Popup dispatch/lifecycle drawing | TOOLKIT INTEGRATED — EDGE GATES OPEN | Complete popup drawing coordination is integrated; actual virtual subtype calls, post-draw deletion and cleanup still need lifecycle qualification. |
| UI-36 | Status-group layout/visibility | TOOLKIT INTEGRATED — EDGE GATES OPEN | `ui_status_groups.rs`; real570-input retail exec routes activate ordinary item families and card/house-point consumers at two sizes without CutError, with14/17exact whole-frame pairs per size. Stars, every subtype, complete ordering/Idle visibility and vendor dependencies remain unqualified. |
| UI-37 | Cutscene manager/state layout | TOOLKIT INTEGRATED — EDGE GATES OPEN | `ui_cutscene.rs` and existing subtitle/border views preserve the deliberate wrap/placement, contrast and time-based slide. Actual DADA intro pictures exist. Duel01 stock loss-cue errors and retained630/700differences remain blockers, not authority to rewrite gameplay. |
| UI-38 | Overall HUD mode/order/visibility | FINITE CHILD VIEWS INTEGRATED — EDGE GATES OPEN | Script-owned dispatch/state keeps the original manager order and conditions; admitted child drawing is toolkit-owned. Complete menu/cutscene suppression, cross-manager ordering and lifecycle qualification remains open. |

## Reachability decisions — 3

| ID | Candidate | Required decision |
|---|---|---|
| UI-39 | Muggle-detection meter | `ui_muggle_meter.rs` is integrated. Actual retail caller/instance and rise/fall/idle evidence remain missing. User kept this open; no exclusion accepted. |
| UI-40 | Hoop drawing (`HPHud.DrawHoops`) | Finite `ui_extra_hud.rs` view is integrated. Actual callers/states remain missing; not called by the bounded PostRender source. User kept this open. |
| UI-41 | Additional HUD spell-icon entry (`HPHud.DrawSpellIcon`) | Separate finite `ui_extra_hud.rs` view is integrated. Actual caller/visibility evidence remains missing; this is not the selector icon. User kept this open. |

## Final gates — 2

| ID | Gate | Required result |
|---|---|---|
| UI-42 | Complete the UI entry/override inventory | The newer existing reader decoded HPConsole.PostRender and PlayerPawn.PostRender; old opcode/setup blocks are resolved without a new decoder. PlayerPawn adds HUD dispatch, not another group. Console trees added UI-46–UI-50. Still OPEN on actual Engine/UWindow state/override/subclass and external dynamic reachability. Names or a complete static walk do not prove visible state. Retain ui-inventory-closure-01/02 logs and give further confirmed UI its own row. |
| UI-43 | End-to-end UI acceptance | Run all menu interactions and all reachable HUD routes, inspect and compare frames, verify bitmap text, supported UI sizes/aspects, stock overrides, UWindow root/console gating and cursor/input behavior, and no duplicated drawing. Exercise actual actions and persistence using private data/saves. Retain platform/feature/profile limitations; obtain any separately required default-promotion acceptance. No automatic release/tag/packaging operation is authorized. |

## Existing Rust overlays found by the inventory audit — 2

| ID | Element | Current state | Required to close |
|---|---|---|---|
| UI-44 | FPS overlay | NORMAL-FLOW SMOKE — EDGE GATES OPEN | Existing `game_tick/draw.rs::fps_block` is not an unimplemented port. Prior positive66/suppression and66-pixel post-replay difference remain retained. Current producer shows actual differing FPS numerals on three complete pairs:150/145/248pixels, confined to the top-right. No masking/tolerance. Live checkbox interaction and complete Canvas-state qualification remain open. |
| UI-45 | Recording/replay status text | NORMAL-FLOW VERIFIED — EDGE GATES OPEN | Real private -RECORD/-REPLAY create/consume the native .rep; inactive and ended playback omit the indicator. Earlier9exact pairs are retained. Current producer's distinct FPS-disabled measurement has six clean processes and10/10exact full-RGBA pairs; its separate FPS-enabled result remains7/10exact. Pause/single-step/physical-stop and wider font/size qualification remain open. |

The bounded audit found no omitted group in the retained HGame dispatch mapping and confirmed the12mirrored pages plus handwritten Sound/Video page. It did not close the console, PlayerPawn, external-entry or dynamic-subclass questions. No game, compiler or native test ran in that audit. `engine-walk.log` is empty and is not a successful walk; the worker reported setup failure.

## Additional console-level presentation and candidates — 5

| ID | Element | Current state | Required to close |
|---|---|---|---|
| UI-46 | Loading, paused and level-action presentation | TOOLKIT INTEGRATED — EDGE GATES OPEN | Finite `ui_console_views.rs` covers the canonical messages/background pieces; actual loading/pause/save/connecting/precache branches and state interactions remain unqualified. |
| UI-47 | Console presentation/input and message views | TOOLKIT INTEGRATED — EDGE GATES OPEN | Finite console drawing and canonical input/message ownership are integrated in `ui_console_views.rs`/`console_owner.rs`. Ordinary Backquote visibly opens and Escape closes the actual System Console; the corrected240-tick run consumes all231replay frames on both paths without CutError. Four of five full-frame pairs match; pause-frame40 still differs by4121pixels. Physical typing/history/focus and scroll/message-state qualification remain open. Root callbacks remain script-owned as approved. |
| UI-48 | ShowPos coordinate text | VERIFIED — 800×600 BITMAP/NATIVE | Real private supported debug config and ShowPos exec exercise off/on/off, negative-coordinate/integer text and simultaneous TimeDemo. All18complete RGBA pairs across the three console scenarios match stock; HP2_STOCK_HUD=0 preserves stock by presence. See console-acceptance.json. Other sizes/aspects and exact native-font identity remain UI-43 gates. |
| UI-49 | Demo-lockout Locked text | FINITE VIEW INTEGRATED — REACHABILITY OPEN | `ui_console_views.rs` covers DrawE3DemoLockout; no supported actual bE3DemoLockout activation is proved. User kept it open; ordinary play is not claimed to reach it. |
| UI-50 | Timedemo presentation | VERIFIED — 800×600 BITMAP/NATIVE | Real TimeDemo True/False execs exercise off/on/off, AVG and LAST SEC updates with original Calc/FormatFloat callbacks. Two separate verified private copy-on-write profiles also produce identical canonical40-byte System/fps.txt outputs; original overlay is not an output destination. Shared typed GetEntryLevel boundary repair and retained first SIGSEGV are documented below. Broader UI-43 gates remain open. |

Source evidence is `ui-inventory-closure-02/RESULT.md` and its decoded trees/logs. No runtime or visual check ran in that follow-up. The known count increased because these groups were omitted from the initial bounded inventory, not because new UI features were requested. UI-42 remains open.

## Additional mixed and off-Canvas presentation — 2

| ID | Element | Current state | Required to close |
|---|---|---|---|
| UI-51 | Weapon overlay muzzle image and actor continuation | FINITE ADAPTER INTEGRATED — ACCEPTANCE OPEN | Canonical inherited Engine.Weapon.RenderOverlays includes inline muzzle start/expiry/reset. The user explicitly authorized this narrow render-coupled timing exception; see weapon-boundary/authorization.json. Preserve actual declared CalcDrawOffset, native movement, false/false DrawActor, Canvas effects, strict expiry and partial failures. Actual first-person receiver, positive flash trigger/MFTexture resources and runtime equivalence remain unproved. |
| UI-52 | House-score ScriptedTexture plaques | TOOLKIT IMPLEMENTED — ACCEPTANCE OPEN | CeremonyManager.RenderTexture measures/rasterizes the actual bitmap font into four live ScriptedTextures through the canonical native owner, with live integer midpoints/color and actual status getters. Preserve script initialization/timer/NotifyActor/teardown. The new Entryhall replay exits0 but retains334contextual CutError lines per mode and3of4full-frame mismatches; no actual visible callback/value-change/lifetime proof. |

## Exhaustive follow-on qualification order

The user-approved bounded UI delivery gate above supersedes this order as a prerequisite for handback. Retain these entries for explicit future qualification; do not restart gameplay-route archaeology or engine/cue repairs as hidden UI scope.

1. **UI-20–UI-22 edge acceptance**, using the integrated menu-style toolkit implementation, not the disconnected VM-level candidates. Four active-selector frames exactly match stock at800×600; other sizes, Canvas-state/resource edges and complete lifecycle remain open. The known CutError occurs with stock too; no renewed cue diagnostics.
2. **Close UI-17** health, including the outstanding visual failure and missing state/path evidence.
3. **Close UI-27–UI-30** timer family as one bounded family, with each row reported separately.
4. **Close UI-18–UI-21** remaining combat drawing, one row at a time.
5. **Close UI-23–UI-26** sports/challenge/lesson drawing, one row at a time.
6. **Close UI-36, then UI-31–UI-35** status-group dependencies, vendor, pickup and popups.
7. **Close UI-37–UI-38**, resolve UI-39–UI-41 and run the existing-overlay regressions UI-44–UI-45.
8. **Close UI-46**, resolve UI-47–UI-50 and finish UI-43. UI-42 must already have its inventory result or named unresolved entries from the parallel audit.

Native work remains parent-serialized. A real blocker can change this order, but it must be attached to the affected numbered row. Pause unrelated LTO, graphics effects, compiler experiments, performance and warning work. Infrastructure work must name the UI row it directly unblocks; it is not another completed UI element.

## Current evidence and reporting

Latest focused run: `out/task-20261111/Artifacts/finish-wave1/hud/hotkey-production-integration-01/EXECUTION-21-01/`. All six individual exact CTests report1/1; each selected Rust child reports1passed/0failed/0ignored. The actual loop matches canonical `(8,23)` normally and `(9,23)` with X-extent aliasing; this bypasses retail body entry and does not prove game visuals. This is macOS arm64; five data-none cases and one prototype-data case. Shipping build22 then passed once: exact `cmake --build --preset macos-arm64 --target cargo-build_hp2_game_rust --parallel 2`; actual shell0, no primary/secondary failure, no safety/process latch. Parent file checks verified1246sources,7before/finalcopies and9immutable inputs. Game16709680bytes/SHA `c46815f568572277443ac1e8708bb5ff7c5dd870230e49d2ed5fa71d14491818`; Cargo release duration48.44s. Normal CMake self-regeneration was permitted, not suppressed; equal initial/final graph hashes do not prove no regeneration. Actual Duel01capture23 then FAILED `CutError observed`:2prefixed lines identify the HarryLoses context and unfinishedDuellistcue in one diagnostic block. Maintainedsmoke exited0, but that is not qualification.1251HotKeybodymarkers/7frames retained; Pi inspected originals; initial uncertainty was resolved by enlarged crops confirming visible1/2/3. See preserved initial observation plus `VISUAL-ADDENDUM-23.json`. This does not erase the CutError failure or prove the selected X/Y paths. Full1246sources/488overlayentries/22immutableinputs/7before+7finalcopies stayedconsistent. No control or unchanged rerun ran; authority23consumed. See `hotkey-production-integration-01/PARENT-OBSERVATIONS-23-FAILED.json`.

Phase24thenpassed3exactEngineCTestsandthe shippingbuildonce; eachchild1passed/0failed/0ignored. It adds two successful-subtraction diagnostic counters through the existing debug log, without a new flag/sink. Newgame16699600bytes/SHA`099d51994c78e2cb60cd852de516222ff5d4f0de522471332577a85d4c7d926d`; Coreunchanged. Collector01's incorrectall-products-freshfalse expectation failed and isretained; correctedcollector02requiresunchangedCorecachedtrue/Engine-gamefalse and recheckedallgates. No native rerun. Current099hasnotbeenrunin-game, andcapture23remainsFAILED.

**Latest stock control (2026-11-12):** `python3 -B out/task-20261112/Artifacts/hud-selector-stock-02/run.py` executed the previously unrun stock variant once, with the same fixture, INI and `9b5a3dbb…` shipping binary as selector01, isolated HOME/TMP/XDG state, and `HP2_STOCK_HUD=0`. Native smoke returned0, replayed683frames and saved7PNGs; strict qualification returned1 because the identical contextual CutError block also occurred here. All488overlay entries matched manifest/checksums; executable, sources and producer files remained unchanged. Pixel comparison found zero differences at450/510/570/600/660;630has33,596changedpixels and700has276,517. Full-frame pictures, contact sheet and enlarged labels were inspected. No test/build rerun, source-runtime change, oracle-parity claim or accepted-row increment follows. Results: `hud-selector-stock-02/{RESULT.json,visual/comparison.json,stock/request.json}` under `out/task-20261112/Artifacts/`.

**Whole-HUD integration checkpoint (2026-11-12):** At this checkpoint no additional UI row was closed; the later UI-48/UI-50 acceptance below supersedes that count. The finite weapon adapter is integrated; `weapon-02` passed its exact HUD CTest and shipping build. `frontend-previous-01` exercised the real book menu with Escape and consumed all184replay frames: five full800×600RGBA frames matched the preserved pre-cutover Rust binary exactly with NativeText=False. This is previous-Rust regression evidence, not independent native parity. The toolkit/stock footer difference is retained rather than changing the existing subtitle placement policy.

**Selector control:** `selector-stock-control-02` used the actual Duel01 map and a780-frame fixture covering every capture. All seven stock/stock RGBA pairs matched exactly, including630and700. Both runs still retained the same two unfinished-cue CutErrors, so strict qualification remains failed. This establishes covered-replay repeatability, not selector acceptance or authority to alter gameplay cues. The preceding `selector-stock-control-01` mistakenly requested nonexistent Duel1 and failed before the game loop; its diagnosis is retained.

**Shared Core blocker repaired:** The actual shortcut/bookmark window exposed a production dynamic-array descriptor mismatch: the Core adapter supplied the scalar inner property where the variable kernel expected the array descriptor. `core_vm.rs` now supplies the array; `vm_variable.rs` obtains growth/stride from its inner property without caching across callbacks. `core-array-03` passed each exact `vm_variable_contracts`, `rust_core_runtime`, `ui_hud_contracts` and `canvas_compatibility_contracts` CTest, then the shipping build. The real-Core name/string-array regression passed within18Core tests, including indexed growth, overwrite, empty elements and independent returned-string ownership. Shipping SHA256 is`ac975b402c7df36c0e9be891366e71a4dc6a80f313729e95c8e81f57cf10d08f`. The first regression run SIGSEGV is preserved: LLDB identified the new test's invalid Return IntZero into a null result slot; the fixture now uses Return Nothing. Production return behavior was not weakened. Artifacts, exact commands, private environments, prior binaries and producer provenance are under`out/task-20261112/Artifacts/whole-hud-01/{core-array-02,core-array-debug-01,core-array-debug-02,core-array-03}/`. These are macOS arm64 configured CTests and isolated data-none Core metadata evidence; live retail bookmark qualification is separate.

**Canonical console-argument blocker repaired:** `shortcut-entry-01` remained in Entry and logged two BadProperty errors: `import_console_argument` passed localized flags1rather than canonical delimited flags2. `core_reflection.rs` now uses PPF_Delimited; the real native StrProperty regression checks unquoted, quoted-spaced and empty arguments, consumed length and remaining input. `console-arguments-02` passed exact `rust_core_runtime` (19passed), `console_vm_native_owner_contracts`, `ui_hud_contracts` and `canvas_compatibility_contracts`, then shipping build. Current shipping SHA256 is`dff37dd5c895fb689c50a49293e658851666aa96b6cba8f686b2c38579c869a4`. `shortcut-entry-02` then genuinely set GSTATE020, traveled from Entry to Grandstaircase_hub and rendered all seven named bookmarks without the previous Core errors. Both games exited0and consumed169frames with real loopback audio. Strict failure remains: the harness expected the wrong `.unr`-suffixed completion literal, and both variants logged the same PrepareForGoToDADA2 camera-capture CutError. The future travel expectation is corrected; the failed run is retained, not rerun to green.

**Reachability decision:** The user explicitly chose to keep UI-39–UI-41, UI-49 and UI-51’s positive-flash branch open. No profile-specific exclusions are accepted. Preserve the finite implementations and investigate genuine supported activation; do not fabricate actor/property/script state. Decision record:`whole-hud-01/reachability/authorization.json`.

**UI-48/UI-50 accepted at800×600:** `conditional-console-toggles-02`, `conditional-console-native-01` and `conditional-console-save-01` each exercised the real exec/input route with all156replay frames consumed, two screenshots, zero CutErrors and actual OpenAL loopback. All18complete decoded RGBA pairs matched exactly with stock-presence-zero, without masks/tolerance/discarded frames. Inspected pictures show ShowPos off/on/off, the original AVG/LAST SEC update and both views disabled. NativeText=False and True were independently checked in the effective private Game.ini; the native picture visibly uses native serif text. The save scenario retained separate fully reverified488-entry copy-on-write profiles and identical40-byte canonical fps.txt outputs (SHA256`6909e3407f3358ee1e8fd2a3e47f6f6d443a17d8222c3e6efb5f03ee65a89de3`). `conditional-console-toggles-01`'s actual SIGSEGV is retained: offline symbolication identified direct native argument decoding from the finite view. Both the native handler and finite TimeDemo view now reuse `engine_vm_native::entry_level_info`; no VM walker or synthetic bytecode was added. `timedemo-boundary-02` passed each exact console-native/render-console/HUD/bitmap-Canvas CTest and shipping build; current game SHA256`0b563168deee8496ce606ab8f5685158464d7df223c91a4b6df0a64b97b43279`. Exact commands, results, limits and source paths: `whole-hud-01/console-acceptance.json`. This is same-product stock comparison, not independent native parity; UI-43 and every other newly integrated row remain open.

**UI-51 remaining-source evidence:** The retained complete offline class parser now preserves actual serialized UClass flags, independently confirmed against production serialization: Engine.Weapon0x833is abstract; HWeapon/baseWand/Eightball0x32are nonabstract. Every class export parsed completely. These flags are not the export object flags formerly retained in classes.json. `weapon-boundary/serialized-class-flags.json` retains package identities/default tags; this closes that static uncertainty, not the still-open authored first-person receiver or positive MFTexture/flash activation condition.

**Final normal-flow smoke under the approved gate:** final binary `0b563168deee8496ce606ab8f5685158464d7df223c91a4b6df0a64b97b43279` ran `python3 -B out/task-20261112/Artifacts/whole-hud-01/capture_replay_modes.py replay-delivery-01` and `python3 -B out/task-20261112/Artifacts/whole-hud-01/capture_components.py frontend-delivery-01 Startup out/task-20261112/Artifacts/whole-hud-01/frontend-capture-scenario.txt 190 10,30,50,90,140 --frontend --baseline-game out/task-20261112/Artifacts/whole-hud-01/before/out/macos-arm64/hp2_game_rust`. All8actual games exited0 with zero CutErrors. Six direct recording/replay/inactive cases used actual OpenAL loopback and private homes; each replay consumed its genuinely recorded file. All9record/active-replay/inactive RGBA pairs match; post-EOF78retains66changed pixels and is not an exact-match pass. The book/menu scenario consumed all184inputs and all5complete RGBA frames match the preserved previous Rust product. Recording/replay/inactive, positive/off FPS, book and post-EOF pictures were inspected. This is macOS arm64, prepared retail, 800×600, NativeText=False, not independent native parity or exhaustive UI-43 acceptance. NativeText=True ShowPos/TimeDemo evidence remains separately recorded above.



Future updates must name: **row closed; what runs in the actual game; evidence; next row; concrete blocker if any**. Do not substitute review count, artifact count, binary count, or a guessed percentage for completed UI rows.
