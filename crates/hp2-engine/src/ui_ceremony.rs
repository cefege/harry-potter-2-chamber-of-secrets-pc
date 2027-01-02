//! House-score plaques own a complete view; NotifyActor setup, timers and status creation stay script-owned.
use super::{find_function, int_of, param_object};
use crate::{
    stock_graphics_menu::{Weak, is_a, live, object, prop},
    ui_console_views::{declared, need, parameter, resolved},
    ui_host::{DrawTarget, HostMetrics, find_class, render_commands},
    ui_vm::{self, V},
};
use hp2_abi::engine::generated::{UFont, UFunction, UObject, UScriptedTexture};
use hp2_core::{
    ScriptPreCallDecision,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
};
use hp2_ui::{BlendMode, Color, Font, Node, Rect, Signal, Size, Store, Ui, col, label};
use std::{cell::RefCell, ptr};

const HOUSES: [(&str, &str); 4] = [
    ("stexGryffindor", "HGame.StatusItemGryffindorPts"),
    ("stexSlytherin", "HGame.StatusItemSlytherinPts"),
    ("stexHufflepuff", "HGame.StatusItemHufflePuffPts"),
    ("stexRavenclaw", "HGame.StatusItemRavenclawPts"),
];
#[derive(Clone, Debug, PartialEq)]
struct Score {
    text: String,
    at: (f32, f32),
    extent: (f32, f32),
    size: (i32, i32),
    color: [u8; 4],
}
struct Retained {
    owner: Weak,
    texture: Weak,
    model: Signal<Score>,
    ui: Ui,
    metrics: HostMetrics,
}
thread_local! { static VIEWS: RefCell<Vec<Retained>> = const { RefCell::new(Vec::new()) }; }
fn view(score: &Score) -> Node {
    let c = score.color;
    col().children([label(&score.text)
        .font(Font::Slot(0))
        .color(Color(c[0], c[1], c[2], c[3]))
        .at(score.at.0, score.at.1)
        .width(Size::Px(score.extent.0))
        .height(Size::Px(score.extent.1))])
}
fn centered(midpoint: i32, extent: f32) -> f32 {
    (midpoint as f32 - extent / 2.) as i32 as f32
}
struct Target {
    texture: *mut UObject,
    font: *mut UFont,
}
impl DrawTarget for Target {
    unsafe fn fill(&self, _: CoreAccess<'_>, _: Rect, _: [u8; 4]) -> RuntimeResult<()> {
        Err(RuntimeError::new("Unexpected Ceremony fill"))
    }
    unsafe fn texture_object(&self, _: CoreAccess<'_>, _: &str) -> RuntimeResult<*mut UObject> {
        Err(RuntimeError::new("Unexpected Ceremony image"))
    }
    unsafe fn segment(
        &self,
        _: CoreAccess<'_>,
        _: *mut UObject,
        _: Rect,
        _: Rect,
        _: [u8; 4],
        _: BlendMode,
    ) -> RuntimeResult<()> {
        Err(RuntimeError::new("Unexpected Ceremony image"))
    }
    unsafe fn text_at(
        &self,
        a: CoreAccess<'_>,
        x: f32,
        y: f32,
        text: &str,
        _: Font,
        color: [u8; 4],
    ) -> RuntimeResult<()> {
        let units: Vec<u32> = text.chars().map(u32::from).chain([0]).collect();
        unsafe {
            crate::scripted_texture_owner::draw_colored_text(
                a,
                self.texture,
                None,
                x,
                y,
                units.as_ptr().cast_mut().cast(),
                units.len(),
                self.font,
                u32::from_ne_bytes(color),
            )
        }
    }
}
unsafe fn house(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    texture: *mut UObject,
) -> RuntimeResult<Option<usize>> {
    unsafe {
        for (index, (name, _)) in HOUSES.iter().enumerate() {
            if object(a, receiver, name)? == texture {
                return Ok(Some(index));
            }
        }
        Ok(None)
    }
}
unsafe fn query_layout(
    a: CoreAccess<'_>,
    function: *mut UFunction,
    class_parameter: &str,
) -> RuntimeResult<()> {
    unsafe {
        if function.is_null() || (*function).i_native != 0 || (*function).function_flags & 0x400 != 0 {
            return Err(RuntimeError::new("Ceremony status query is not a script function"));
        }
        parameter(a, function, class_parameter, "Core.ClassProperty", size_of::<*mut UObject>())?;
        parameter(a, function, "ReturnValue", "Core.ObjectProperty", size_of::<*mut UObject>())?;
        Ok(())
    }
}
struct Prepared {
    manager: *mut UObject,
    console: *mut UObject,
    font: *mut UFont,
}
unsafe fn preflight(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    texture: *mut UObject,
) -> RuntimeResult<Prepared> {
    unsafe {
        need(a, receiver)?;
        need(a, texture)?;
        if !is_a(a, texture, a.native_class("Engine.ScriptedTexture")?) {
            return Err(RuntimeError::new("Ceremony target is not a ScriptedTexture"));
        }
        if ptr::addr_of!((*texture.cast::<UScriptedTexture>()).palette_map).read_unaligned().is_null() {
            return Err(RuntimeError::new("Ceremony target palette cache unavailable"));
        }
        if house(a, receiver, texture)?.is_none() {
            return Err(RuntimeError::new("Unexpected Ceremony texture retains the stock warning route"));
        }
        for name in ["nScoreMidX", "nScoreMidY"] {
            int_of(a, receiver, name)?;
        }
        for name in ["USize", "VSize"] {
            int_of(a, texture, name)?;
        }
        prop(a, receiver, "colorScoreFont", "Core.StructProperty", 4)?;
        let level = object(a, receiver, "Level")?;
        need(a, level)?;
        let harry = object(a, level, "PlayerHarryActor")?;
        need(a, harry)?;
        let harry_class = find_class(a, "HGame.harry")?
            .ok_or_else(|| RuntimeError::new("Ceremony player class unavailable"))?;
        if !is_a(a, harry, harry_class) {
            return Err(RuntimeError::new("Ceremony player cast unavailable"));
        }
        let player = object(a, harry, "Player")?;
        need(a, player)?;
        let console = object(a, player, "Console")?;
        need(a, console)?;
        let console_class = find_class(a, "HGame.baseConsole")?
            .ok_or_else(|| RuntimeError::new("Ceremony console class unavailable"))?;
        if !is_a(a, console, console_class) {
            return Err(RuntimeError::new("Ceremony console cast unavailable"));
        }
        let font = object(a, console, "IntMedFont")?;
        need(a, font)?;
        if !is_a(a, font, a.native_class("Engine.Font")?) {
            return Err(RuntimeError::new("Ceremony font unsupported"));
        }
        let manager = object(a, harry, "managerStatus")?;
        need(a, manager)?;
        query_layout(a, resolved(a, manager, "GetStatusGroup")?, "classGroup")?;
        query_layout(a, declared(a, "HGame.StatusGroup.GetStatusItem")?, "classItem")?;
        for path in std::iter::once("HGame.StatusGroupHousePoints").chain(HOUSES.iter().map(|entry| entry.1))
        {
            if find_class(a, path)?.is_none() {
                return Err(RuntimeError::new("Ceremony status class unavailable"));
            }
        }
        Ok(Prepared { manager, console, font: font.cast() })
    }
}
unsafe fn draw(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    texture: *mut UObject,
    prepared: Prepared,
) -> RuntimeResult<()> {
    unsafe {
        // The VM retains fontScore, ConsoleForFont and sgHousePts while another
        // receiver's status query can unlink their reflected owners and collect.
        let mut font = prepared.font.cast::<UObject>();
        let mut console = prepared.console;
        let mut group: *mut UObject = ptr::null_mut();
        let font_slot = &raw mut font;
        let console_slot = &raw mut console;
        let group_slot = &raw mut group;
        a.with_script_roots(
            &[
                hp2_core::script_runtime::ScriptRootRegion::Object { slot: font_slot },
                hp2_core::script_runtime::ScriptRootRegion::Object { slot: console_slot },
                hp2_core::script_runtime::ScriptRootRegion::Object { slot: group_slot },
            ],
            || {
                let group_class = find_class(a, "HGame.StatusGroupHousePoints")?
                    .ok_or_else(|| RuntimeError::new("Ceremony group class unavailable"))?;
                // These are the real, state-first script lookups, including item/group creation.
                ui_vm::invoke_virtual(
                    a,
                    prepared.manager,
                    "GetStatusGroup",
                    &[("classGroup", V::Obj(group_class.cast()))],
                    &[],
                    group_slot.cast(),
                )?;
                let group = group_slot.read();
                need(a, receiver)?;
                need(a, group)?;
                let index = house(a, receiver, texture)?
                    .ok_or_else(|| RuntimeError::new("Ceremony texture changed during status lookup"))?;
                let item_class = find_class(a, HOUSES[index].1)?
                    .ok_or_else(|| RuntimeError::new("Ceremony item class unavailable"))?;
                let get_item = resolved(a, group, "GetStatusItem")?;
                query_layout(a, get_item, "classItem")?;
                let mut item: *mut UObject = ptr::null_mut();
                ui_vm::invoke_resolved(
                    a,
                    group,
                    get_item,
                    &[("classItem", V::Obj(item_class.cast()))],
                    &[],
                    (&raw mut item).cast(),
                )?;
                need(a, item)?;
                let text = int_of(a, item, "nCount")?.to_string();
                need(a, receiver)?;
                need(a, texture)?;
                need(a, font_slot.read())?;
                let units: Vec<u32> = text.chars().map(u32::from).chain([0]).collect();
                let extent = crate::scripted_texture_owner::text_size(
                    a,
                    texture,
                    None,
                    units.as_ptr().cast_mut().cast(),
                    units.len(),
                    font_slot.read().cast(),
                )?
                .ok_or_else(|| RuntimeError::new("Ceremony score measurement unavailable"))?;
                let score = Score {
                    at: (
                        centered(int_of(a, receiver, "nScoreMidX")?, extent.0),
                        centered(int_of(a, receiver, "nScoreMidY")?, extent.1),
                    ),
                    extent,
                    size: (int_of(a, texture, "USize")?, int_of(a, texture, "VSize")?),
                    color: prop(a, receiver, "colorScoreFont", "Core.StructProperty", 4)?
                        .cast::<[u8; 4]>()
                        .read_unaligned(),
                    text,
                };
                let mut retained = VIEWS
                    .with(|views| {
                        let mut views = views.borrow_mut();
                        views.retain(|v| v.owner.live(a) && v.texture.live(a));
                        views
                            .iter()
                            .position(|v| v.owner.p == receiver && v.texture.p == texture)
                            .map(|index| views.swap_remove(index))
                    })
                    .unwrap_or_else(|| {
                        let store = Store::new();
                        let model = store.signal(score.clone());
                        let observed = model.clone();
                        let metrics = HostMetrics::default();
                        Retained {
                            owner: Weak::new(receiver),
                            texture: Weak::new(texture),
                            model,
                            ui: Ui::new(store, move || view(&observed.get()), metrics.clone()),
                            metrics,
                        }
                    });
                retained.metrics.clear();
                retained.metrics.learn(&score.text, Font::Slot(0), extent);
                retained.ui.resize(score.size.0 as f32, score.size.1 as f32);
                retained.model.set(score);
                retained.ui.relayout();
                let result = render_commands(
                    &Target { texture, font: font_slot.read().cast() },
                    a,
                    &retained.ui.draw(),
                    &retained.metrics,
                );
                if retained.owner.live(a) && retained.texture.live(a) {
                    VIEWS.with(|views| views.borrow_mut().push(retained));
                }
                result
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
    if !super::enabled() || !live(a, receiver) {
        return Ok(ScriptPreCallDecision::Continue);
    }
    unsafe {
        let Some(texture) = param_object(a, function, params, size, "Tex") else {
            return Ok(ScriptPreCallDecision::Continue);
        };
        let Ok(prepared) = preflight(a, receiver, texture) else {
            return Ok(ScriptPreCallDecision::Continue);
        };
        draw(a, receiver, texture, prepared)?;
        Ok(ScriptPreCallDecision::Consume)
    }
}
pub(super) unsafe fn install(a: CoreAccess<'_>) -> RuntimeResult<Option<impl Drop + '_>> {
    if !super::enabled() {
        return Ok(None);
    }
    unsafe {
        let function = find_function(a, "HGame.CeremonySTextures", "Core.Class", "RenderTexture")?;
        if function.is_null() {
            return Ok(None);
        }
        Ok(Some(a.install_script_pre_observer("ui-ceremony", &[function], callback)?))
    }
}
#[cfg(test)]
pub(super) fn assert_view() {
    assert_eq!(centered(64, 17.), 55.);
    assert_eq!(centered(-2, 3.), -3.);
    let score = Score {
        text: "123".into(),
        at: (55., 24.),
        extent: (17., 16.),
        size: (128, 64),
        color: [9, 19, 29, 39],
    };
    let metrics = HostMetrics::default();
    metrics.learn("123", Font::Slot(0), score.extent);
    let mut ui = Ui::new(Store::new(), move || view(&score), metrics);
    ui.resize(128., 64.);
    ui.relayout();
    assert!(ui.draw().iter().any(|command| matches!(command, hp2_ui::DrawCmd::Text { rect, text, color:Color(9,19,29,39), .. } if rect.x == 55. && rect.y == 24. && text == "123")));
}

#[cfg(all(test, feature = "compiled-script-catalog"))]
mod gc_witness {
    use super::*;
    use hp2_abi::engine::generated::{AActor, ALevelInfo, TArrayRaw, ULevel};
    use hp2_core::{
        array_storage::{self, Hp2ArraySlots},
        core_access::{CoreOptions, CoreProcessMode, VmObservation},
    };
    use std::{cell::Cell, fs, path::Path};

    #[derive(Clone, Copy)]
    struct CollectingCall {
        parent: *mut UFunction,
        group_query: *mut UFunction,
        item_query: *mut UFunction,
        manager: *mut UObject,
        group: *mut UObject,
        player: *mut UObject,
        console: *mut UObject,
        console_index: i32,
        font: *mut UObject,
        font_index: i32,
        sentinel_index: i32,
        fail_at_item: bool,
        body_entries: usize,
        group_entries: usize,
        item_entries: usize,
        font_survived: bool,
        console_survived: bool,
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

    fn collect_at_query(a: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
        let VmObservation::FunctionEnter { object: receiver, function, .. } = event else {
            return Ok(());
        };
        let Some(mut call) = CALL.with(Cell::get) else {
            return Ok(());
        };
        let collect = if function == call.group_query {
            assert_eq!(receiver, call.manager, "group lookup must run on the real manager");
            call.group_entries += 1;
            !call.fail_at_item
        } else if function == call.item_query {
            assert_eq!(receiver, call.group, "item lookup must run on the real house-points group");
            call.item_entries += 1;
            call.fail_at_item
        } else {
            return Ok(());
        };
        if !collect {
            CALL.with(|state| state.set(Some(call)));
            return Ok(());
        }
        // IntMedFont is the sole reflected owner of this newly constructed font.
        unsafe {
            prop(a, call.console, "IntMedFont", "Core.ObjectProperty", size_of::<*mut UObject>())?
                .cast::<*mut UObject>()
                .write_unaligned(ptr::null_mut());
            prop(a, call.player, "Console", "Core.ObjectProperty", size_of::<*mut UObject>())?
                .cast::<*mut UObject>()
                .write_unaligned(ptr::null_mut());
        }
        a.collect_garbage(0, 0, &|_| Ok(()))?;
        call.font_survived = a.object_at(call.font_index) == call.font;
        call.console_survived = a.object_at(call.console_index) == call.console;
        call.sentinel_collected = a.object_at(call.sentinel_index).is_null();
        CALL.with(|state| state.set(Some(call)));
        Err(RuntimeError::new("ceremony score font collecting query failure"))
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

    #[test]
    #[ignore = "requires verified retail data and HP2_ARTIFACT_DIR"]
    fn retail_ceremony_score_font_survives_collecting_status_query_error() {
        assert!(std::env::var_os("HP2_STOCK_HUD").is_none());
        let data =
            std::path::PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("verified retail data"));
        let root =
            std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
                .join(format!("ceremony-font-gc-{}", std::process::id()));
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
        // SAFETY: all objects and metadata belong to this owner. The world and
        // player graph are rooted, but neither transient font nor sentinel is.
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
                assert!(!class.is_null(), "missing retail class {name}");
                class
            };
            let ceremony_class = load("HGame.CeremonySTextures", "Engine.Actor");
            let harry_class = load("HGame.harry", "Engine.Actor");
            let manager_class = load("HGame.StatusManager", "Engine.Actor");
            let group_class = load("HGame.StatusGroupHousePoints", "Engine.Actor");
            let item_class = load("HGame.StatusItemGryffindorPts", "Engine.Actor");
            for (_, name) in HOUSES.iter().skip(1) {
                load(name, "Engine.Actor");
            }
            let console_class = load("HGame.HPConsole", "Engine.Console");
            let construct =
                |class| a.construct_object(class, a.transient_package(), 0, 0, ptr::null_mut()).unwrap();
            let ceremony = construct(ceremony_class);
            let harry = construct(harry_class);
            let manager = construct(manager_class);
            let group = construct(group_class);
            let item = construct(item_class);
            let level = construct(a.native_class("Engine.LevelInfo").unwrap());
            let world = construct(a.native_class("Engine.Level").unwrap());
            let texture = construct(a.native_class("Engine.ScriptedTexture").unwrap());
            let client = construct(a.native_class("SDLDrv.SDLClient").unwrap());
            let player = a
                .construct_object(
                    a.native_class("SDLDrv.SDLViewport").unwrap(),
                    client,
                    0,
                    0,
                    ptr::null_mut(),
                )
                .unwrap();
            assert!(
                !ptr::addr_of!((*texture.cast::<UScriptedTexture>()).palette_map).read_unaligned().is_null(),
                "native ScriptedTexture constructor must initialize its real palette cache"
            );
            let set_object = |owner, name, value| {
                prop(a, owner, name, "Core.ObjectProperty", size_of::<*mut UObject>())
                    .unwrap()
                    .cast::<*mut UObject>()
                    .write_unaligned(value);
            };
            (*level.cast::<ALevelInfo>()).set_b_begun_play(true);
            let actors = ptr::addr_of_mut!((*world.cast::<ULevel>()).base.actors).cast::<TArrayRaw>();
            let actor_list = [level, ceremony, harry, manager, group, item];
            assert_eq!(
                array_storage::add(
                    Hp2ArraySlots {
                        data: &raw mut (*actors).data,
                        num: &raw mut (*actors).num,
                        max: &raw mut (*actors).max,
                    },
                    actor_list.len() as i32,
                    size_of::<*mut AActor>() as i32,
                    ptr::null(),
                    array_storage::system_allocator()
                )
                .unwrap(),
                0
            );
            for (index, actor) in actor_list.into_iter().enumerate() {
                (*actors).data.cast::<*mut AActor>().add(index).write(actor.cast());
                (*actor.cast::<AActor>()).x_level = world.cast();
                set_object(actor, "Level", level);
            }
            for (owner, name, value) in [
                (level, "PlayerHarryActor", harry),
                (harry, "Player", player),
                (player, "Actor", harry),
                (harry, "managerStatus", manager),
                (manager, "PlayerHarry", harry),
                (manager, "sgList", group),
                (group, "smParent", manager),
                (group, "siList", item),
                (item, "sgParent", group),
                (ceremony, "stexGryffindor", texture),
            ] {
                set_object(owner, name, value);
            }
            for object in [world, player, client, texture] {
                a.add_root(object);
            }
            let parent = find_function(a, "HGame.CeremonySTextures", "Core.Class", "RenderTexture").unwrap();
            let group_query = resolved(a, manager, "GetStatusGroup").unwrap();
            let item_query = resolved(a, group, "GetStatusItem").unwrap();
            assert!(!parent.is_null() && !group_query.is_null() && !item_query.is_null());
            assert_eq!(resolved(a, ceremony, "RenderTexture").unwrap(), parent);
            for function in [parent, group_query, item_query] {
                a.add_root(function.cast());
            }
            let scope =
                a.install_script_scope_observer("ceremony-font-gc-body", &[parent], body_scope).unwrap();
            // Both query boundaries are real. The second case first executes
            // GetStatusGroup against sgList and obtains the existing group.
            for fail_at_item in [false, true] {
                for modern in [false, true] {
                    let console = a.construct_object(console_class, player, 0, 0, ptr::null_mut()).unwrap();
                    set_object(player, "Console", console);
                    let font = construct(a.native_class("Engine.Font").unwrap());
                    let sentinel = construct(a.native_class("Core.Object").unwrap());
                    set_object(console, "IntMedFont", font);
                    let prepared = preflight(a, ceremony, texture)
                        .expect("real ceremony fixture must pass native preflight");
                    assert_eq!(prepared.font.cast::<UObject>(), font);
                    assert_eq!(prepared.manager, manager);
                    let notify = object(a, texture, "NotifyActor").unwrap();
                    let width = int_of(a, texture, "USize").unwrap();
                    let height = int_of(a, texture, "VSize").unwrap();
                    let call = CollectingCall {
                        parent,
                        group_query,
                        item_query,
                        manager,
                        group,
                        player,
                        console,
                        font,
                        console_index: (*console).index,
                        font_index: (*font).index,
                        sentinel_index: (*sentinel).index,
                        fail_at_item,
                        body_entries: 0,
                        group_entries: 0,
                        item_entries: 0,
                        font_survived: false,
                        console_survived: false,
                        sentinel_collected: false,
                    };
                    CALL.with(|state| state.set(Some(call)));
                    let guard = if modern { crate::ui_hud::install(a).unwrap() } else { None };
                    assert!(!modern || guard.is_some());
                    a.set_vm_observer(Some(collect_at_query));
                    let error = ui_vm::invoke_resolved(
                        a,
                        ceremony,
                        parent,
                        &[("Tex", V::Obj(texture))],
                        &[],
                        ptr::null_mut(),
                    )
                    .unwrap_err();
                    a.clear_vm_observer(collect_at_query);
                    let observed = CALL.with(|state| state.replace(None)).unwrap();
                    assert!(
                        error.to_string().contains("ceremony score font collecting query failure"),
                        "{error}"
                    );
                    assert_eq!(
                        observed.body_entries,
                        usize::from(!modern),
                        "actual parent body scope; modern={modern}"
                    );
                    assert_eq!(observed.group_entries, 1, "one real manager lookup without replay");
                    assert_eq!(
                        observed.item_entries,
                        usize::from(fail_at_item),
                        "item lookup only after successful group lookup"
                    );
                    assert!(observed.sentinel_collected, "nested GC must collect the unrooted sentinel");
                    assert!(
                        observed.console_survived,
                        "ConsoleForFont collected while the caller is active; modern={modern}, item_query={fail_at_item}"
                    );
                    assert!(
                        object(a, player, "Console").unwrap().is_null(),
                        "callback console unlink remains committed"
                    );
                    assert!(
                        object(a, console, "IntMedFont").unwrap().is_null(),
                        "callback mutation remains committed"
                    );
                    assert_eq!(object(a, manager, "sgList").unwrap(), group);
                    assert_eq!(object(a, group, "siList").unwrap(), item);
                    assert_eq!(object(a, ceremony, "stexGryffindor").unwrap(), texture);
                    assert_eq!(object(a, texture, "NotifyActor").unwrap(), notify);
                    assert_eq!(
                        (int_of(a, texture, "USize").unwrap(), int_of(a, texture, "VSize").unwrap()),
                        (width, height)
                    );
                    assert!(
                        observed.font_survived,
                        "fontScore collected while the caller is active; modern={modern}, item_query={fail_at_item}"
                    );
                    drop(guard);
                    a.collect_garbage(0, 0, &|_| Ok(())).unwrap();
                    assert!(a.object_at(call.font_index).is_null(), "font root releases after error unwind");
                    assert!(
                        a.object_at(call.console_index).is_null(),
                        "console local releases after error unwind"
                    );
                }
            }
            drop(scope);
        }
        owner.shutdown().unwrap();
    }
}
