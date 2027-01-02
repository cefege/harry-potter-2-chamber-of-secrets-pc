//! Score and house-point leaves; tally, awards, sounds and hold states remain script-owned.
use hp2_abi::engine::generated::{UFunction, UObject};
use hp2_core::{
    ScriptPreCallDecision,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
};

use super::{find_function, int_of, param_object, player_fonts, quidditch_bar as paint};
use crate::stock_graphics_menu::{live, object};

fn font_slot(width: i32) -> usize {
    if width <= 512 {
        2
    } else if width <= 640 {
        1
    } else {
        0
    }
}

fn score_anchor(x: i32, y: i32, scale: f32, midpoint: (i32, i32), text: (f32, f32)) -> (f32, f32) {
    (x as f32 + midpoint.0 as f32 * scale - text.0 / 2., y as f32 + midpoint.1 as f32 * scale - text.1 / 2.)
}

unsafe fn admit(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    canvas: *mut UObject,
    tally: bool,
) -> RuntimeResult<bool> {
    // SAFETY: admission reads metadata and fields only, before any script callback or Canvas effect.
    unsafe {
        if !paint::class_route(a, receiver, "HGame.QuidScoreManager")? || !paint::validate_scale(a, receiver)?
        {
            return Ok(false);
        }
        paint::validate_canvas(a, canvas)?;
        if tally {
            paint::texture(a, receiver, "textureTallyPointsIcon")?;
            let points = object(a, receiver, "siGryffHousePoints")?;
            if !live(a, points) {
                return Ok(false);
            }
            int_of(a, points, "nCount")?;
        } else {
            paint::texture(a, receiver, "textureGryff")?;
            paint::texture(a, receiver, "textureOpponent")?;
            int_of(a, receiver, "nGryffindorScore")?;
            int_of(a, receiver, "nOpponentScore")?;
            if !paint::canonical(a, canvas, "DrawShadowText", &[("Engine.Canvas", "Core.Class")])? {
                return Ok(false);
            }
            let fonts = player_fonts(a, object(a, receiver, "PlayerHarry")?)?;
            if !live(a, fonts[font_slot(int_of(a, canvas, "SizeX")?)]) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

unsafe fn draw_score(a: CoreAccess<'_>, receiver: *mut UObject, canvas: *mut UObject) -> RuntimeResult<()> {
    // SAFETY: the complete canonical leaf has passed admission. Later failures propagate without replay.
    unsafe {
        let mut saved_font = object(a, canvas, "Font")?;
        let saved_font_slot = &raw mut saved_font;
        // Scale and drawing helpers may replace the last reflected font reference.
        a.with_script_roots(
            &[hp2_core::script_runtime::ScriptRootRegion::Object { slot: saved_font_slot }],
            || {
                let scale = paint::scale(a, receiver, canvas)?;
                paint::validate_canvas(a, canvas)?;
                let gx = (520_f32 * scale) as i32;
                let gy = (4_f32 * scale) as i32;
                paint::set_pos(a, canvas, gx as f32, gy as f32)?;
                paint::icon(
                    a,
                    receiver,
                    canvas,
                    10,
                    paint::texture(a, receiver, "textureGryff")?,
                    gx as f32,
                    gy as f32,
                    scale,
                )?;
                let ox = (578_f32 * scale) as i32;
                let oy = (4_f32 * scale) as i32;
                paint::set_pos(a, canvas, ox as f32, oy as f32)?;
                paint::icon(
                    a,
                    receiver,
                    canvas,
                    11,
                    paint::texture(a, receiver, "textureOpponent")?,
                    ox as f32,
                    oy as f32,
                    scale,
                )?;
                let gryff = int_of(a, receiver, "nGryffindorScore")?.to_string();
                let opponent = int_of(a, receiver, "nOpponentScore")?.to_string();
                let fonts = player_fonts(a, object(a, receiver, "PlayerHarry")?)?;
                let font = fonts[font_slot(int_of(a, canvas, "SizeX")?)];
                if !live(a, font) {
                    return Err(RuntimeError::new("Quidditch score font unavailable"));
                }
                paint::set_font(a, canvas, font)?;
                let size = paint::measure(a, canvas, &gryff)?;
                let pos = score_anchor(gx, gy, scale, (45, 50), size);
                paint::set_pos(a, canvas, pos.0, pos.1)?;
                let saved_color = paint::color(a, canvas)?;
                // Retail DrawShadowText uses two DrawText calls with omitted CR (true),
                // then restores DrawColor, not its cursor/CurYL or the incoming Style.
                paint::set_color(a, canvas, [0, 0, 0, 0])?;
                paint::text(a, receiver, canvas, 12, gryff.clone(), (pos.0 + 1., pos.1 + 1.), size, true)?;
                paint::set_color(a, canvas, [206, 200, 190, 0])?;
                paint::text(a, receiver, canvas, 13, gryff, pos, size, true)?;
                paint::set_color(a, canvas, saved_color)?;
                let size = paint::measure(a, canvas, &opponent)?;
                let pos = score_anchor(ox, oy, scale, (45, 50), size);
                // The opponent intentionally has neither a shadow nor the off-white tint.
                paint::text(a, receiver, canvas, 14, opponent, pos, size, false)?;
                paint::set_font(a, canvas, saved_font_slot.read())
            },
        )
    }
}

unsafe fn draw_tally(a: CoreAccess<'_>, receiver: *mut UObject, canvas: *mut UObject) -> RuntimeResult<()> {
    // SAFETY: the leaf's resources, parameter and field layouts passed preflight.
    unsafe {
        let saved_color = paint::color(a, canvas)?;
        let mut saved_font = object(a, canvas, "Font")?;
        let saved_font_slot = &raw mut saved_font;
        a.with_script_roots(
            &[hp2_core::script_runtime::ScriptRootRegion::Object { slot: saved_font_slot }],
            || {
                let scale = paint::scale(a, receiver, canvas)?;
                paint::validate_canvas(a, canvas)?;
                let x = ((int_of(a, canvas, "SizeX")? / 2) as f32 - (128 / 2) as f32 * scale) as i32;
                let y = (20_f32 * scale) as i32;
                paint::set_pos(a, canvas, x as f32, y as f32)?;
                paint::icon(
                    a,
                    receiver,
                    canvas,
                    15,
                    paint::texture(a, receiver, "textureTallyPointsIcon")?,
                    x as f32,
                    y as f32,
                    scale,
                )?;
                let points = object(a, receiver, "siGryffHousePoints")?;
                if !live(a, points) {
                    return Err(RuntimeError::new("Quidditch tally points unavailable"));
                }
                let value = int_of(a, points, "nCount")?.to_string();
                let mut black = paint::color(a, canvas)?;
                black[..3].fill(0);
                paint::set_color(a, canvas, black)?;
                let size = paint::measure(a, canvas, &value)?;
                let pos = score_anchor(x, y, scale, (65, 87), size);
                paint::text(a, receiver, canvas, 16, value, pos, size, false)?;
                paint::set_color(a, canvas, saved_color)?;
                paint::set_font(a, canvas, saved_font_slot.read())
            },
        )
    }
}

unsafe fn callback(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    let Some(canvas) = (unsafe { param_object(a, function, params, size, "Canvas") }) else {
        return Ok(ScriptPreCallDecision::Continue);
    };
    let tally = function
        == unsafe { find_function(a, "HGame.QuidScoreManager", "Core.Class", "DrawTallyHousepoints")? };
    match unsafe { admit(a, receiver, canvas, tally) } {
        Ok(true) => {}
        Ok(false) => return Ok(ScriptPreCallDecision::Continue),
        Err(error) => {
            super::warn(a, &error);
            return Ok(ScriptPreCallDecision::Continue);
        }
    }
    unsafe {
        if tally {
            draw_tally(a, receiver, canvas)?;
        } else {
            draw_score(a, receiver, canvas)?;
        }
    }
    Ok(ScriptPreCallDecision::Consume)
}

pub(super) unsafe fn install(a: CoreAccess<'_>) -> RuntimeResult<Option<impl Drop + '_>> {
    // SAFETY: the observer retains canonical metadata; wrapper functions are not consumed.
    unsafe {
        if !super::enabled() {
            return Ok(None);
        }
        let score = find_function(a, "HGame.QuidScoreManager", "Core.Class", "DrawQuidScore")?;
        let tally = find_function(a, "HGame.QuidScoreManager", "Core.Class", "DrawTallyHousepoints")?;
        let functions: Vec<_> = [score, tally].into_iter().filter(|f| !(*f).is_null()).collect();
        if functions.is_empty() {
            return Ok(None);
        }
        Ok(Some(a.install_script_pre_observer("ui-quidditch-score", &functions, callback)?))
    }
}

#[cfg(test)]
pub(super) fn assert_view() {
    assert_eq!([512, 513, 640, 641].map(font_slot), [2, 1, 1, 0]);
    assert_eq!(score_anchor(650, 5, 1.25, (45, 50), (13., 17.)), (699.75, 59.));
    assert_eq!(
        ((641 / 2) as f32 - 64. * (641_f32 / 640.)) as i32,
        255,
        "tally divides the odd viewport width as an integer before centering"
    );
}

#[cfg(all(test, feature = "compiled-script-catalog"))]
mod gc_witness {
    use super::*;
    use crate::{stock_graphics_menu::prop, ui_vm::V};
    use hp2_abi::engine::generated::{AActor, ALevelInfo, TArrayRaw, ULevel};
    use hp2_core::{
        array_storage::{self, Hp2ArraySlots},
        core_access::{CoreOptions, CoreProcessMode, VmObservation},
    };
    use std::{cell::Cell, fs, path::Path, ptr};

    #[derive(Clone, Copy)]
    struct CollectingCall {
        parent: *mut UFunction,
        scale: *mut UFunction,
        receiver: *mut UObject,
        canvas: *mut UObject,
        saved_font: *mut UObject,
        font_index: i32,
        sentinel_index: i32,
        body_entries: usize,
        scale_entries: usize,
        font_survived: bool,
        sentinel_collected: bool,
    }

    thread_local! {
        static CALL: Cell<Option<CollectingCall>> = const { Cell::new(None) };
    }

    unsafe fn body_scope(
        _: CoreAccess<'_>,
        _: *mut UObject,
        function: *mut UFunction,
        _: *const u8,
        _: usize,
        phase: hp2_core::ScriptScopePhase,
    ) -> RuntimeResult<()> {
        if phase == hp2_core::ScriptScopePhase::Enter {
            CALL.with(|state| {
                if let Some(mut call) = state.get()
                    && function == call.parent
                {
                    call.body_entries += 1;
                    state.set(Some(call));
                }
            });
        }
        Ok(())
    }

    fn collect_at_scale(a: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
        let VmObservation::FunctionEnter { object: receiver, function, .. } = event else {
            return Ok(());
        };
        let Some(mut call) = CALL.with(Cell::get) else {
            return Ok(());
        };
        if function != call.scale || receiver != call.receiver {
            return Ok(());
        }
        call.scale_entries += 1;
        // SAFETY: Canvas is rooted by the fixture and Font is its reflected object slot.
        unsafe {
            prop(a, call.canvas, "Font", "Core.ObjectProperty", size_of::<*mut UObject>())?
                .cast::<*mut UObject>()
                .write_unaligned(ptr::null_mut());
        }
        a.collect_garbage(0, 0, &|_| Ok(()))?;
        call.font_survived = a.object_at(call.font_index) == call.saved_font;
        call.sentinel_collected = a.object_at(call.sentinel_index).is_null();
        CALL.with(|state| state.set(Some(call)));
        Err(RuntimeError::new("quid score scale collecting callback failure"))
    }

    fn copy_tree(source: &Path, destination: &Path) {
        fs::create_dir_all(destination).unwrap();
        for entry in fs::read_dir(source).unwrap() {
            let entry = entry.unwrap();
            let target = destination.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &target);
            } else {
                fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    fn collecting_error(function_name: &str, tally: bool) {
        assert!(std::env::var_os("HP2_STOCK_HUD").is_none());
        let data =
            std::path::PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("verified retail data"));
        let root =
            std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
                .join(format!("quid-score-{function_name}-gc-{}", std::process::id()));
        assert!(!root.exists());
        copy_tree(&data.join("System"), &root.join("System"));
        for dir in ["Maps", "Textures", "Sounds", "Music"] {
            let source = data.join(dir);
            if source.is_dir() {
                crate::fixture_assets::stage(fs::canonicalize(source).unwrap(), root.join(dir)).unwrap();
            }
        }
        let owner = crate::EngineOwner::new(CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: root.join("System/Default.ini"),
            user_ini: root.join("System/DefUser.ini"),
            command_line: Vec::new(),
            output: |_, _, _| Ok(()),
            log_file: None,
        })
        .unwrap();
        let a = owner.access();
        a.set_process_mode(CoreProcessMode {
            is_client: true,
            is_server: true,
            is_editor: true,
            is_scriptable: true,
            lazy_load: false,
        });
        // SAFETY: all metadata and fixture objects belong to this EngineOwner.
        // The font and sentinel are deliberately absent from fixture roots.
        unsafe {
            for package in ["Engine.u", "UWindow.u", "HGame.u"] {
                a.load_package(&root.join("System").join(package), 1).unwrap();
            }
            let load = |name: &str, base: &str| {
                let class = a
                    .static_load_class(
                        a.native_class(base).unwrap(),
                        ptr::null_mut(),
                        &name.chars().map(u32::from).chain([0]).collect::<Vec<_>>(),
                        2,
                    )
                    .unwrap();
                assert!(!class.is_null(), "missing class {name}");
                class
            };
            let manager_class = load("HGame.QuidScoreManager", "Engine.Actor");
            let harry_class = load("HGame.harry", "Engine.Actor");
            let points_class = load("HGame.StatusItemGryffindorPts", "Engine.Actor");
            let console_class = load("HGame.HPConsole", "Engine.Console");
            let construct =
                |class| a.construct_object(class, a.transient_package(), 0, 0, ptr::null_mut()).unwrap();
            let manager = construct(manager_class);
            let harry = construct(harry_class);
            let points = construct(points_class);
            let console = construct(console_class);
            let player = construct(a.native_class("Engine.Player").unwrap());
            let level = construct(a.native_class("Engine.LevelInfo").unwrap());
            let world = construct(a.native_class("Engine.Level").unwrap());
            let canvas = construct(a.native_class("Engine.Canvas").unwrap());
            let console_font = construct(a.native_class("Engine.Font").unwrap());
            let set_object = |owner, name, value| {
                prop(a, owner, name, "Core.ObjectProperty", size_of::<*mut UObject>())
                    .unwrap()
                    .cast::<*mut UObject>()
                    .write_unaligned(value);
            };
            (*level.cast::<ALevelInfo>()).set_b_begun_play(true);
            for actor in [level, manager, harry, points] {
                (*actor.cast::<AActor>()).x_level = world.cast();
                set_object(actor, "Level", level);
            }
            let actors = ptr::addr_of_mut!((*world.cast::<ULevel>()).base.actors).cast::<TArrayRaw>();
            array_storage::add(
                Hp2ArraySlots {
                    data: &raw mut (*actors).data,
                    num: &raw mut (*actors).num,
                    max: &raw mut (*actors).max,
                },
                4,
                size_of::<*mut AActor>() as i32,
                ptr::null(),
                array_storage::system_allocator(),
            )
            .unwrap();
            for (index, actor) in [level, manager, harry, points].into_iter().enumerate() {
                (*actors).data.cast::<*mut AActor>().add(index).write_unaligned(actor.cast());
            }
            for object in [manager, harry, points, console, player, level, world, canvas, console_font] {
                a.add_root(object);
            }
            set_object(manager, "PlayerHarry", harry);
            set_object(manager, "siGryffHousePoints", points);
            set_object(harry, "Player", player);
            set_object(player, "Actor", harry);
            set_object(player, "Console", console);
            set_object(level, "PlayerHarryActor", harry);
            for name in ["LocalBigFont", "LocalMedFont", "LocalSmallFont", "LocalTinyFont"] {
                set_object(console, name, console_font);
            }
            for (name, value) in [("SizeX", 640), ("SizeY", 480)] {
                prop(a, canvas, name, "Core.IntProperty", 4).unwrap().cast::<i32>().write_unaligned(value);
            }
            prop(a, points, "nCount", "Core.IntProperty", 4).unwrap().cast::<i32>().write_unaligned(7);
            let parent = find_function(a, "HGame.QuidScoreManager", "Core.Class", function_name).unwrap();
            let scale = paint::resolve(a, manager, "GetScaleFactor").unwrap();
            assert!(!parent.is_null() && !scale.is_null());
            assert_eq!(paint::resolve(a, manager, function_name).unwrap(), parent);
            a.add_root(parent.cast());
            a.add_root(scale.cast());
            let scope =
                a.install_script_scope_observer("quid-score-gc-witness", &[parent], body_scope).unwrap();
            for modern in [false, true] {
                let saved_font = construct(a.native_class("Engine.Font").unwrap());
                let sentinel = construct(a.native_class("Core.Object").unwrap());
                set_object(canvas, "Font", saved_font);
                assert!(
                    admit(a, manager, canvas, tally).unwrap(),
                    "fixture must enter installed {function_name}"
                );
                let color = paint::color(a, canvas).unwrap();
                let x =
                    prop(a, canvas, "CurX", "Core.FloatProperty", 4).unwrap().cast::<f32>().read_unaligned();
                let y =
                    prop(a, canvas, "CurY", "Core.FloatProperty", 4).unwrap().cast::<f32>().read_unaligned();
                let call = CollectingCall {
                    parent,
                    scale,
                    receiver: manager,
                    canvas,
                    saved_font,
                    font_index: (*saved_font).index,
                    sentinel_index: (*sentinel).index,
                    body_entries: 0,
                    scale_entries: 0,
                    font_survived: false,
                    sentinel_collected: false,
                };
                CALL.with(|state| state.set(Some(call)));
                let guard = if modern { install(a).unwrap() } else { None };
                assert!(!modern || guard.is_some());
                a.set_vm_observer(Some(collect_at_scale));
                let error = crate::ui_vm::invoke_resolved(
                    a,
                    manager,
                    parent,
                    &[("Canvas", V::Obj(canvas))],
                    &[],
                    ptr::null_mut(),
                )
                .unwrap_err();
                a.clear_vm_observer(collect_at_scale);
                let observed = CALL.with(|state| state.replace(None)).unwrap();
                assert!(
                    error.to_string().contains("quid score scale collecting callback failure"),
                    "{error}"
                );
                assert_eq!(
                    observed.body_entries,
                    usize::from(!modern),
                    "actual stock body scope; modern={modern}"
                );
                assert_eq!(observed.scale_entries, 1, "one nested scale callback and no stock replay");
                assert!(observed.sentinel_collected, "nested GC must collect the unrooted sentinel");
                assert!(
                    observed.font_survived,
                    "{function_name} saved font collected during active caller; modern={modern}"
                );
                assert!(object(a, canvas, "Font").unwrap().is_null(), "callback mutation survives error");
                assert_eq!(paint::color(a, canvas).unwrap(), color, "color unchanged before scale returns");
                assert_eq!(
                    prop(a, canvas, "CurX", "Core.FloatProperty", 4).unwrap().cast::<f32>().read_unaligned(),
                    x
                );
                assert_eq!(
                    prop(a, canvas, "CurY", "Core.FloatProperty", 4).unwrap().cast::<f32>().read_unaligned(),
                    y
                );
                drop(guard);
                a.collect_garbage(0, 0, &|_| Ok(())).unwrap();
                assert!(a.object_at(call.font_index).is_null(), "saved font released after caller unwinds");
            }
            drop(scope);
        }
        owner.shutdown().unwrap();
    }

    #[test]
    #[ignore = "requires verified retail data and HP2_ARTIFACT_DIR"]
    fn retail_draw_quid_score_saved_font_survives_collecting_scale_error() {
        collecting_error("DrawQuidScore", false);
    }

    #[test]
    #[ignore = "requires verified retail data and HP2_ARTIFACT_DIR"]
    fn retail_draw_tally_housepoints_saved_font_survives_collecting_scale_error() {
        collecting_error("DrawTallyHousepoints", true);
    }
}
