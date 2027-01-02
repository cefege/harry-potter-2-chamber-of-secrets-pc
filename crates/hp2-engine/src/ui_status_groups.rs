//! Whole linked-group layout and counter views; transitions, gameplay queries and color policy stay script-owned.
use super::{CanvasTarget, find_function, int_of, param_object};
use crate::{
    stock_graphics_menu::{Weak, field, is_a, live, object, prop, read_boolean},
    ui_host::{DrawTarget, HostMetrics, find_class, render_commands},
    ui_vm::{V, invoke_virtual},
};
use hp2_abi::engine::generated::{UBoolProperty, UFunction, UObject};
use hp2_core::{
    ScriptPreCallDecision,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    name_owner::FindName,
};
use hp2_ui::{BlendMode, Color, Font, Node, Rect, Signal, Size, Store, Ui, col, label};
use std::{cell::RefCell, ptr};

const FAMILIES: [&str; 10] = [
    "HGame.StatusGroupHealth",
    "HGame.StatusGroupJellybeans",
    "HGame.StatusGroupLocks",
    "HGame.StatusGroupQGear",
    "HGame.StatusGroupStars",
    "HGame.StatusGroupWizardCards",
    "HGame.StatusGroupHousePoints",
    "HGame.StatusGroupPolyIngr",
    "HGame.StatusGroupPotionIngr",
    "HGame.StatusGroupPotions",
];
unsafe fn resolved(a: CoreAccess<'_>, receiver: *mut UObject, name: &str) -> RuntimeResult<*mut UFunction> {
    unsafe {
        if !live(a, receiver) {
            return Err(RuntimeError::new("Status receiver destroyed during callback"));
        }
        let f = a.find_object_function_by_name(receiver, a.intern_str(name, FindName::Find)?, false)?;
        if f.is_null() { Err(RuntimeError::new("Status callback unavailable")) } else { Ok(f) }
    }
}
unsafe fn arg(
    a: CoreAccess<'_>,
    f: *mut UFunction,
    name: &str,
    kind: &str,
    width: usize,
) -> RuntimeResult<usize> {
    unsafe { field(a, f.cast(), name, kind, width, usize::from((*f).parms_size), true) }
}
unsafe fn bool_arg(a: CoreAccess<'_>, f: *mut UFunction, name: &str) -> RuntimeResult<(usize, u32)> {
    unsafe {
        let offset = arg(a, f, name, "Core.BoolProperty", 4)?;
        let p = a
            .find_field(f.cast(), a.intern_str(name, FindName::Find)?, a.native_class("Core.BoolProperty")?)
            .cast::<UBoolProperty>();
        if p.is_null() || (*p).bit_mask.count_ones() != 1 {
            return Err(RuntimeError::new("Invalid status boolean argument"));
        }
        Ok((offset, (*p).bit_mask))
    }
}
unsafe fn item_layout(a: CoreAccess<'_>, f: *mut UFunction, specified: bool) -> RuntimeResult<[usize; 5]> {
    unsafe {
        if (*f).parms_size as usize > 128 {
            return Err(RuntimeError::new("Status drawing parameter bounds"));
        }
        Ok([
            arg(a, f, "Canvas", "Core.ObjectProperty", size_of::<*mut UObject>())?,
            arg(a, f, "nCurrX", "Core.IntProperty", 4)?,
            arg(a, f, "nCurrY", "Core.IntProperty", 4)?,
            arg(a, f, "fScaleFactor", "Core.FloatProperty", 4)?,
            if specified { arg(a, f, "nLocalCount", "Core.IntProperty", 4)? } else { 0 },
        ])
    }
}
unsafe fn item_frame(
    a: CoreAccess<'_>,
    f: *mut UFunction,
    canvas: *mut UObject,
    x: i32,
    y: i32,
    scale: f32,
    count: Option<i32>,
) -> RuntimeResult<[u64; 16]> {
    unsafe {
        let offsets = item_layout(a, f, count.is_some())?;
        let mut frame = [0u64; 16];
        let base = frame.as_mut_ptr().cast::<u8>();
        base.add(offsets[0]).cast::<*mut UObject>().write_unaligned(canvas);
        base.add(offsets[1]).cast::<i32>().write_unaligned(x);
        base.add(offsets[2]).cast::<i32>().write_unaligned(y);
        base.add(offsets[3]).cast::<f32>().write_unaligned(scale);
        if let Some(count) = count {
            base.add(offsets[4]).cast::<i32>().write_unaligned(count);
        }
        Ok(frame)
    }
}
unsafe fn counter_preflight(
    a: CoreAccess<'_>,
    item: *mut UObject,
    canvas: *mut UObject,
) -> RuntimeResult<()> {
    unsafe {
        if !live(a, item) || !live(a, canvas) {
            return Err(RuntimeError::new("Status counter unavailable"));
        }
        if !is_a(a, canvas, a.native_class("Engine.Canvas")?) {
            return Err(RuntimeError::new("Status Canvas unsupported"));
        }
        let shadow = find_function(a, "Engine.Canvas", "Core.Class", "DrawShadowText")?;
        if shadow.is_null() || resolved(a, canvas, "DrawShadowText")? != shadow {
            return Err(RuntimeError::new("Custom status Canvas shadow drawing"));
        }
        for name in ["nCount", "nMaxCount", "nCountMiddleX", "nCountMiddleY"] {
            int_of(a, item, name)?;
        }
        read_boolean(a, item, "bDisplayMaxCount")?;
        arg(
            a,
            resolved(a, item, "GetCountFont")?,
            "Canvas",
            "Core.ObjectProperty",
            size_of::<*mut UObject>(),
        )?;
        arg(
            a,
            resolved(a, item, "GetCountFont")?,
            "ReturnValue",
            "Core.ObjectProperty",
            size_of::<*mut UObject>(),
        )?;
        bool_arg(a, resolved(a, item, "GetCountColor")?, "bShadow")?;
        arg(a, resolved(a, item, "GetCountColor")?, "ReturnValue", "Core.StructProperty", 4)?;
        object(a, canvas, "Font")?;
        prop(a, canvas, "DrawColor", "Core.StructProperty", 4)?;
        prop(a, canvas, "Style", "Core.ByteProperty", 1)?;
        for name in ["CurX", "CurY", "CurYL"] {
            super::f32_of(a, canvas, name)?;
        }
        int_of(a, canvas, "SizeX")?;
        int_of(a, canvas, "SizeY")?;
        Ok(())
    }
}
/// Admission is effect-free; callers execute unsupported child script exactly once.
pub(super) unsafe fn admits_specified_count(
    a: CoreAccess<'_>,
    item: *mut UObject,
    canvas: *mut UObject,
) -> RuntimeResult<bool> {
    unsafe {
        if !live(a, item) || !live(a, canvas) {
            return Ok(false);
        }
        let expected = find_function(a, "HGame.StatusItem", "Core.Class", "DrawSpecifiedCount")?;
        if expected.is_null() || resolved(a, item, "DrawSpecifiedCount")? != expected {
            return Ok(false);
        }
        item_layout(a, expected, true)?;
        counter_preflight(a, item, canvas)?;
        Ok(true)
    }
}
/// Admission for both ordinary inherited counters and the separately owned health view.
pub(super) unsafe fn admits_item(
    a: CoreAccess<'_>,
    item: *mut UObject,
    canvas: *mut UObject,
) -> RuntimeResult<bool> {
    unsafe {
        if !live(a, item) || !live(a, canvas) {
            return Ok(false);
        }
        let actual = resolved(a, item, "DrawItem")?;
        let health = find_function(a, "HGame.StatusItemHealth", "Core.Class", "DrawItem")?;
        if !health.is_null() && actual == health {
            return super::player_health::admits(a, item, canvas);
        }
        let base = find_function(a, "HGame.StatusItem", "Core.Class", "DrawItem")?;
        if base.is_null() || actual != base {
            return Ok(false);
        }
        item_layout(a, base, false)?;
        let count = find_function(a, "HGame.StatusItem", "Core.Class", "DrawCount")?;
        if resolved(a, item, "DrawCount")? != count || !admits_specified_count(a, item, canvas)? {
            return Ok(false);
        }
        let icon = find_function(a, "Engine.Canvas", "Core.Class", "DrawIcon")?;
        if icon.is_null() || resolved(a, canvas, "DrawIcon")? != icon {
            return Ok(false);
        }
        let texture = object(a, item, "textureHudIcon")?;
        if !texture.is_null() {
            if !live(a, texture) {
                return Ok(false);
            }
            int_of(a, texture, "USize")?;
            int_of(a, texture, "VSize")?;
        }
        read_boolean(a, item, "bDisplayCount")?;
        Ok(true)
    }
}
#[derive(Clone, Debug, PartialEq)]
struct CountView {
    text: String,
    at: (f32, f32),
    size: (f32, f32),
    color: [u8; 4],
    shadow: [u8; 4],
}
struct Retained {
    owner: Weak,
    model: Signal<CountView>,
    ui: Ui,
    metrics: HostMetrics,
}
thread_local! {static COUNTS:RefCell<Vec<Retained>>=const{RefCell::new(Vec::new())};}
fn count_view(model: &CountView) -> Node {
    let color = |v: [u8; 4]| Color(v[0], v[1], v[2], v[3]);
    col().children([
        label(&model.text)
            .font(Font::Slot(0))
            .color(color(model.shadow))
            .at(model.at.0 + 1., model.at.1 + 1.)
            .width(Size::Px(model.size.0))
            .height(Size::Px(model.size.1)),
        label(&model.text)
            .font(Font::Slot(0))
            .color(color(model.color))
            .at(model.at.0, model.at.1)
            .width(Size::Px(model.size.0))
            .height(Size::Px(model.size.1)),
    ])
}
struct CountTarget(CanvasTarget);
impl DrawTarget for CountTarget {
    unsafe fn fill(&self, _: CoreAccess<'_>, _: Rect, _: [u8; 4]) -> RuntimeResult<()> {
        Err(RuntimeError::new("Unexpected count fill"))
    }
    unsafe fn texture_object(&self, a: CoreAccess<'_>, name: &str) -> RuntimeResult<*mut UObject> {
        unsafe { self.0.texture_object(a, name) }
    }
    unsafe fn segment(
        &self,
        a: CoreAccess<'_>,
        texture: *mut UObject,
        dest: Rect,
        source: Rect,
        color: [u8; 4],
        blend: BlendMode,
    ) -> RuntimeResult<()> {
        unsafe { self.0.segment(a, texture, dest, source, color, blend) }
    }
    unsafe fn text_at(
        &self,
        a: CoreAccess<'_>,
        x: f32,
        y: f32,
        text: &str,
        font: Font,
        color: [u8; 4],
    ) -> RuntimeResult<()> {
        // SAFETY: these are the two canonical DrawShadowText calls, including default CR=true.
        unsafe {
            self.0.set_font(a, font)?;
            self.0.set_color(a, color)?;
            self.0.set_pos(a, x, y)?;
            let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
            crate::canvas_owner::draw_text(a, self.0.canvas.cast(), &units, true, 0)
        }
    }
}
fn count_anchor(
    x: i32,
    y: i32,
    anchor: (i32, i32),
    scale: f32,
    text: (f32, f32),
    viewport: (i32, i32),
) -> (f32, f32) {
    let mut x = x as f32 + anchor.0 as f32 * scale - text.0 / 2.;
    let mut y = y as f32 + anchor.1 as f32 * scale - text.1 / 2.;
    if x + text.0 > viewport.0 as f32 {
        x = viewport.0 as f32 - text.0 - 2.;
    }
    if y + text.1 > viewport.1 as f32 {
        y = viewport.1 as f32 - text.1 - 2.;
    }
    (x, y)
}
/// Paint a supplied count without temporarily mutating the gameplay-owned nCount.
pub(super) unsafe fn draw_specified_count(
    a: CoreAccess<'_>,
    item: *mut UObject,
    canvas: *mut UObject,
    x: i32,
    y: i32,
    scale: f32,
    count: i32,
) -> RuntimeResult<()> {
    // SAFETY: callers preflight admission; every callback boundary revalidates receiver and resources.
    unsafe {
        counter_preflight(a, item, canvas)?;
        let mut saved_font = object(a, canvas, "Font")?;
        let saved_font_slot = &raw mut saved_font;
        // A nested getter may replace Canvas.Font and collect its previous font.
        // Keep the initialized local rooted until restoration or error unwinding.
        a.with_script_roots(
            &[hp2_core::script_runtime::ScriptRootRegion::Object { slot: saved_font_slot }],
            || {
                let mut text = count.to_string();
                if read_boolean(a, item, "bDisplayMaxCount")? {
                    text = format!("{text}/{}", int_of(a, item, "nMaxCount")?);
                }
                let mut font = ptr::null_mut::<UObject>();
                invoke_virtual(
                    a,
                    item,
                    "GetCountFont",
                    &[("Canvas", V::Obj(canvas))],
                    &[],
                    (&raw mut font).cast(),
                )?;
                if !live(a, item) || !live(a, canvas) || !live(a, font) {
                    return Err(RuntimeError::new("Status count font destroyed during callback"));
                }
                let target = CanvasTarget { canvas, tile_style: None, fonts: [font; 4] };
                let text_size = target.text_size(a, &text, Font::Slot(0))?;
                let middle = (int_of(a, item, "nCountMiddleX")?, int_of(a, item, "nCountMiddleY")?);
                let bounds = (int_of(a, canvas, "SizeX")?, int_of(a, canvas, "SizeY")?);
                let at = crate::retail_frontend::pause_count_anchor(a, canvas, x, y, scale, text_size)?
                    .unwrap_or_else(|| count_anchor(x, y, middle, scale, text_size, bounds));
                // GetCountColor calls belong after measurement and position, not in an eager snapshot.
                target.set_pos(a, at.0, at.1)?;
                arg(a, resolved(a, item, "GetCountColor")?, "ReturnValue", "Core.StructProperty", 4)?;
                let mut color = [0u8; 4];
                invoke_virtual(a, item, "GetCountColor", &[], &[], (&raw mut color).cast())?;
                if !live(a, item) || !live(a, canvas) {
                    return Err(RuntimeError::new("Status counter destroyed during color callback"));
                }
                arg(a, resolved(a, item, "GetCountColor")?, "ReturnValue", "Core.StructProperty", 4)?;
                let mut script_shadow = [0u8; 4];
                invoke_virtual(
                    a,
                    item,
                    "GetCountColor",
                    &[("bShadow", V::Bool(true))],
                    &[],
                    (&raw mut script_shadow).cast(),
                )?;
                if !live(a, item) || !live(a, canvas) {
                    return Err(RuntimeError::new("Status counter resource destroyed during callback"));
                }
                let font = object(a, canvas, "Font")?;
                if !live(a, font) {
                    return Err(RuntimeError::new("Status Canvas font destroyed during color callback"));
                }
                let target = CountTarget(CanvasTarget { canvas, tile_style: None, fonts: [font; 4] });
                let saved_color = prop(a, canvas, "DrawColor", "Core.StructProperty", 4)?
                    .cast::<[u8; 4]>()
                    .read_unaligned();
                // Preserve the existing product's contrast shadow policy while retaining both original callbacks.
                let luminance = u32::from(color[0]) * 3 + u32::from(color[1]) * 6 + u32::from(color[2]);
                let shadow = if luminance > 1280 { [0, 0, 0, 255] } else { [255, 255, 255, 160] };
                let at = (super::f32_of(a, canvas, "CurX")?, super::f32_of(a, canvas, "CurY")?);
                let model = CountView {
                    text,
                    at,
                    size: text_size,
                    color: [color[0], color[1], color[2], 255],
                    shadow,
                };
                let mut retained = COUNTS
                    .with(|views| {
                        let mut views = views.borrow_mut();
                        views.retain(|v| v.owner.live(a));
                        views.iter().position(|v| v.owner.p == item).map(|i| views.swap_remove(i))
                    })
                    .unwrap_or_else(|| {
                        let store = Store::new();
                        let signal = store.signal(model.clone());
                        let observed = signal.clone();
                        let metrics = HostMetrics::default();
                        Retained {
                            owner: Weak::new(item),
                            model: signal,
                            ui: Ui::new(store, move || count_view(&observed.get()), metrics.clone()),
                            metrics,
                        }
                    });
                retained.metrics.learn(&model.text, Font::Slot(0), text_size);
                retained.model.set(model);
                retained.ui.resize(int_of(a, canvas, "SizeX")? as f32, int_of(a, canvas, "SizeY")? as f32);
                retained.ui.relayout();
                let result = render_commands(&target, a, &retained.ui.draw(), &retained.metrics);
                if retained.owner.live(a) {
                    COUNTS.with(|views| views.borrow_mut().push(retained));
                }
                result?;
                target.0.set_color(a, saved_color)?;
                prop(a, canvas, "Font", "Core.ObjectProperty", size_of::<*mut UObject>())?
                    .cast::<*mut UObject>()
                    .write_unaligned(saved_font_slot.read());
                Ok(())
            },
        )
    }
}
/// Direct composition entry: a consumed parent must not rely on nested observers.
pub(super) unsafe fn draw_item(
    a: CoreAccess<'_>,
    item: *mut UObject,
    canvas: *mut UObject,
    x: i32,
    y: i32,
    scale: f32,
) -> RuntimeResult<()> {
    unsafe {
        let f = resolved(a, item, "DrawItem")?;
        if f == find_function(a, "HGame.StatusItemHealth", "Core.Class", "DrawItem")? {
            return super::player_health::draw(a, item, canvas, scale);
        }
        let target = CanvasTarget { canvas, tile_style: None, fonts: [ptr::null_mut(); 4] };
        target.set_pos(a, x as f32, y as f32)?;
        let texture = object(a, item, "textureHudIcon")?;
        if !texture.is_null() {
            if !live(a, texture) {
                return Err(RuntimeError::new("Status icon unavailable after callback"));
            }
            let w = int_of(a, texture, "USize")? as f32;
            let h = int_of(a, texture, "VSize")? as f32;
            target.tile(
                a,
                texture,
                hp2_ui::Rect::new(x as f32, y as f32, w * scale, h * scale),
                hp2_ui::Rect::new(0., 0., w, h),
            )?;
        }
        if read_boolean(a, item, "bDisplayCount")? {
            draw_specified_count(a, item, canvas, x, y, scale, int_of(a, item, "nCount")?)?;
        }
        Ok(())
    }
}
unsafe fn child(
    a: CoreAccess<'_>,
    item: *mut UObject,
    canvas: *mut UObject,
    x: i32,
    y: i32,
    scale: f32,
) -> RuntimeResult<()> {
    unsafe {
        let f = resolved(a, item, "DrawItem")?;
        if admits_item(a, item, canvas)? {
            draw_item(a, item, canvas, x, y, scale)
        } else {
            let mut frame = item_frame(a, f, canvas, x, y, scale, None)?;
            a.execute_event(item, f, frame.as_mut_ptr().cast(), ptr::null_mut())
        }
    }
}
unsafe fn icon_size(a: CoreAccess<'_>, item: *mut UObject, horizontal: bool) -> RuntimeResult<i32> {
    unsafe {
        let name = if horizontal { "GetHudIconUSize" } else { "GetHudIconVSize" };
        arg(a, resolved(a, item, name)?, "ReturnValue", "Core.IntProperty", 4)?;
        let mut size = 0i32;
        invoke_virtual(a, item, name, &[], &[], (&raw mut size).cast())?;
        if !live(a, item) {
            return Err(RuntimeError::new("Status icon receiver destroyed during dimension callback"));
        }
        Ok(size)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PositionMode {
    Final,
    FlyIn,
    FlyOut,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LayoutRoute {
    family: usize,
    mode: PositionMode,
}
unsafe fn layout_route(a: CoreAccess<'_>, group: *mut UObject) -> RuntimeResult<Option<LayoutRoute>> {
    unsafe {
        let mut family = None;
        for (i, name) in FAMILIES.into_iter().enumerate() {
            if let Some(class) = find_class(a, name)?
                && is_a(a, group, class.cast())
            {
                family = Some(i);
                break;
            }
        }
        let Some(family) = family else {
            return Ok(None);
        };
        let actual = resolved(a, group, "GetGroupCurrXY")?;
        let mut mode = None;
        for (owner, kind, value) in [
            ("HGame.StatusGroup", "Core.Class", PositionMode::Final),
            ("HGame.StatusGroup.EffectIn", "Core.State", PositionMode::FlyIn),
            ("HGame.StatusGroup.EffectOut", "Core.State", PositionMode::FlyOut),
        ] {
            let expected = find_function(a, owner, kind, "GetGroupCurrXY")?;
            if !expected.is_null() && actual == expected {
                mode = Some(value);
                break;
            }
        }
        let Some(mode) = mode else {
            return Ok(None);
        };
        for (owner, name) in [
            (FAMILIES[family], "GetGroupFinalXY_2"),
            (FAMILIES[family], "GetGroupFlyOriginXY"),
            (if family == 0 { "HGame.StatusGroup" } else { FAMILIES[family] }, "GetGroupFinalXY"),
            ("HGame.StatusGroup", "CalcFlyXY"),
            ("HGame.StatusGroup", "GetScaleFactor"),
            ("HGame.StatusGroup", "GetTimeRatio"),
        ] {
            let expected = find_function(a, owner, "Core.Class", name)?;
            if expected.is_null() || resolved(a, group, name)? != expected {
                return Ok(None);
            }
        }
        Ok(Some(LayoutRoute { family, mode }))
    }
}
unsafe fn group_player(a: CoreAccess<'_>, group: *mut UObject) -> RuntimeResult<*mut UObject> {
    unsafe {
        if !live(a, group) {
            return Err(RuntimeError::new("Status group destroyed during layout query"));
        }
        let manager = object(a, group, "smParent")?;
        if !live(a, manager) {
            return Err(RuntimeError::new("Status parent unavailable"));
        }
        let player = object(a, manager, "PlayerHarry")?;
        if !live(a, player) {
            return Err(RuntimeError::new("Status player unavailable"));
        }
        Ok(player)
    }
}
unsafe fn objective_page(a: CoreAccess<'_>, group: *mut UObject) -> RuntimeResult<*mut UObject> {
    unsafe {
        let player = object(a, group_player(a, group)?, "Player")?;
        if !live(a, player) {
            return Err(RuntimeError::new("Status viewport unavailable"));
        }
        let console = object(a, player, "Console")?;
        if !live(a, console) {
            return Err(RuntimeError::new("Status console unavailable"));
        }
        let book = object(a, console, "menuBook")?;
        if !live(a, book) {
            return Err(RuntimeError::new("Status book unavailable"));
        }
        let page = object(a, book, "InGamePage")?;
        if !live(a, page) {
            return Err(RuntimeError::new("Status objective page unavailable"));
        }
        Ok(page)
    }
}
unsafe fn cut_manager(a: CoreAccess<'_>, group: *mut UObject) -> RuntimeResult<*mut UObject> {
    unsafe {
        let hud = object(a, group_player(a, group)?, "myHUD")?;
        if !live(a, hud) {
            return Err(RuntimeError::new("Status HUD unavailable"));
        }
        let manager = object(a, hud, "managerCutScene")?;
        if !live(a, manager) {
            return Err(RuntimeError::new("Status cutscene manager unavailable"));
        }
        Ok(manager)
    }
}
/// Final-coordinate arithmetic takes query results, never gameplay policy or mutable actor state.
fn final_coordinates(
    family: usize,
    size: (i32, i32),
    icon: (i32, i32),
    objective_top: Option<i32>,
    cut_border: i32,
    hud: f32,
) -> (i32, i32) {
    let scale = size.0 as f32 / 640. * hud;
    match family {
        0 => (0, 0),
        1 => ((scale * 4.) as i32, (scale * 70.) as i32),
        2 => ((scale * 4.) as i32, (scale * 290.) as i32),
        3 => ((scale * 4.) as i32, (scale * 140.) as i32),
        4 => ((490. * scale) as i32, (scale * 4.) as i32),
        5 => ((scale * 416.) as i32, (scale * 4.) as i32),
        6 => (((size.0 as f32 - scale * icon.0 as f32) - scale * 4.) as i32, (scale * 4.) as i32),
        7 => (((size.0 as f32 - scale * icon.0 as f32) - scale * 4.) as i32, (scale * 166.) as i32),
        8 | 9 => {
            let x = if family == 8 {
                (scale * 4.) as i32
            } else {
                ((size.0 as f32 - icon.0 as f32 * scale) - scale * 4.) as i32
            };
            let y = if let Some(top) = objective_top {
                ((top as f32 - icon.1 as f32 * scale) - 5. * scale) as i32
            } else {
                ((size.1 as f32 - icon.1 as f32 * scale) - cut_border as f32) as i32
            };
            (x, y)
        }
        _ => unreachable!("only admitted status layout families"),
    }
}
unsafe fn final_position(
    a: CoreAccess<'_>,
    group: *mut UObject,
    canvas: *mut UObject,
    family: usize,
    menu: bool,
    icon: (i32, i32),
) -> RuntimeResult<(i32, i32)> {
    unsafe {
        if !live(a, canvas) {
            return Err(RuntimeError::new("Status Canvas destroyed during layout query"));
        }
        // GetGroupFinalXY captures both dimensions as arguments before calling its concrete leaf.
        let size = (int_of(a, canvas, "SizeX")?, int_of(a, canvas, "SizeY")?);
        let mut top = None;
        let mut border = 0;
        if family >= 8 {
            let mut have_objective = 0u32;
            if menu {
                invoke_virtual(
                    a,
                    group_player(a, group)?,
                    "HaveObjectiveText",
                    &[],
                    &[],
                    (&raw mut have_objective).cast(),
                )?;
            }
            if menu && have_objective != 0 {
                let page = objective_page(a, group)?;
                let mut value = 0i32;
                invoke_virtual(
                    a,
                    page,
                    "GetObjectiveAreaTop",
                    &[("nCanvasSizeX", V::I(size.0)), ("nCanvasSizeY", V::I(size.1))],
                    &[],
                    (&raw mut value).cast(),
                )?;
                top = Some(value);
            } else {
                let manager = cut_manager(a, group)?;
                let mut value = 0f32;
                invoke_virtual(
                    a,
                    manager,
                    "GetMaxBorderHeightFromCanvasHeight",
                    &[("nCanvasSizeY", V::I(size.1))],
                    &[],
                    (&raw mut value).cast(),
                )?;
                border = value as i32;
            }
            if !live(a, group) || !live(a, canvas) {
                return Err(RuntimeError::new("Status receiver destroyed during layout query"));
            }
        }
        Ok(final_coordinates(family, size, icon, top, border, crate::display_options::hud_scale(a)))
    }
}
fn fly_origin(
    family: usize,
    final_xy: (i32, i32),
    height: i32,
    scale: f32,
    canvas_height: i32,
) -> (i32, i32) {
    let y = match family {
        0 => height.wrapping_neg(),
        1 | 4 => (-(scale * height as f32)) as i32,
        3 | 8 | 9 => (canvas_height as f32 + height as f32 * scale) as i32,
        _ => (-(height as f32 * scale)) as i32,
    };
    (final_xy.0, y)
}
fn fly_coordinates(
    final_xy: (i32, i32),
    origin: (i32, i32),
    incoming: bool,
    current: f32,
    total: f32,
) -> (i32, i32) {
    let ratio = if total < current { 1. } else { (total - current) / total };
    let axis = |end: i32, start: i32| {
        if end > start {
            let offset = (end.wrapping_sub(start) as f32 * ratio) as i32;
            if incoming { start.wrapping_add(offset) } else { end.wrapping_sub(offset) }
        } else {
            let offset = (start.wrapping_sub(end) as f32 * ratio) as i32;
            if incoming { start.wrapping_sub(offset) } else { end.wrapping_add(offset) }
        }
    };
    // Stock calculates Y before X; each integer distance wraps before f32 conversion.
    let y = axis(final_xy.1, origin.1);
    let x = axis(final_xy.0, origin.0);
    (x, y)
}
unsafe fn position(
    a: CoreAccess<'_>,
    group: *mut UObject,
    canvas: *mut UObject,
    menu: bool,
    width: i32,
    height: i32,
) -> RuntimeResult<(i32, i32)> {
    unsafe {
        let route = layout_route(a, group)?
            .ok_or_else(|| RuntimeError::new("Status layout became unsupported after callback"))?;
        let icon = (width, height);
        if route.mode == PositionMode::Final
            || prop(a, group, "CurrEffectType", "Core.ByteProperty", 1)?.read() != 1
        {
            return final_position(a, group, canvas, route.family, menu, icon);
        }
        let incoming = route.mode == PositionMode::FlyIn;
        let current =
            super::f32_of(a, group, if incoming { "fCurrEffectInTime" } else { "fCurrEffectOutTime" })?;
        let total =
            super::f32_of(a, group, if incoming { "fTotalEffectInTime" } else { "fTotalEffectOutTime" })?;
        let final_xy = final_position(a, group, canvas, route.family, menu, icon)?;
        if layout_route(a, group)? != Some(route) {
            return Err(RuntimeError::new("Status layout changed during final-position query"));
        }
        let origin_scale = if route.family == 0 {
            0.
        } else {
            int_of(a, canvas, "SizeX")? as f32 / 640. * crate::display_options::hud_scale(a)
        };
        // Every concrete origin calls final-position again. Objective/cut queries must repeat,
        // even if the preceding callback returned the same visible geometry.
        let origin_final = final_position(a, group, canvas, route.family, menu, icon)?;
        let origin =
            fly_origin(route.family, origin_final, height, origin_scale, int_of(a, canvas, "SizeY")?);
        Ok(fly_coordinates(final_xy, origin, incoming, current, total))
    }
}
fn visibility(count: i32, display_zero: bool, increment_zero: bool) -> (bool, bool) {
    let draw = count > 0 || (count == 0 && display_zero);
    (draw, draw || increment_zero)
}
fn advance(current: i32, scale: f32, dimension: i32, spacing: i32) -> i32 {
    current.wrapping_add((scale * dimension.wrapping_add(spacing) as f32) as i32)
}
unsafe fn preflight_group(
    a: CoreAccess<'_>,
    group: *mut UObject,
    canvas: *mut UObject,
    menu: bool,
) -> RuntimeResult<bool> {
    unsafe {
        if !is_a(a, canvas, a.native_class("Engine.Canvas")?) {
            return Ok(false);
        }
        let Some(route) = layout_route(a, group)? else {
            return Ok(false);
        };
        prop(a, group, "CurrEffectType", "Core.ByteProperty", 1)?;
        for name in ["fCurrEffectInTime", "fTotalEffectInTime", "fCurrEffectOutTime", "fTotalEffectOutTime"] {
            super::f32_of(a, group, name)?;
        }
        if route.family >= 8 {
            let player = group_player(a, group)?;
            if menu {
                let have = resolved(a, player, "HaveObjectiveText")?;
                arg(a, have, "ReturnValue", "Core.BoolProperty", 4)?;
                let page = objective_page(a, group)?;
                let query = resolved(a, page, "GetObjectiveAreaTop")?;
                for name in ["nCanvasSizeX", "nCanvasSizeY", "ReturnValue"] {
                    arg(a, query, name, "Core.IntProperty", 4)?;
                }
            }
            let manager = cut_manager(a, group)?;
            let query = resolved(a, manager, "GetMaxBorderHeightFromCanvasHeight")?;
            arg(a, query, "nCanvasSizeY", "Core.IntProperty", 4)?;
            arg(a, query, "ReturnValue", "Core.FloatProperty", 4)?;
        }
        for name in ["bCurrRenderInCutScene", "bDisplayHorizontally", "bDisplayJustFirstItem"] {
            read_boolean(a, group, name)?;
        }
        int_of(a, group, "nSpaceBetweenIcons")?;
        prop(a, canvas, "DrawColor", "Core.StructProperty", 4)?;
        let f = resolved(a, group, "GetGroupCurrXY")?;
        bool_arg(a, f, "bMenuMode")?;
        for name in ["nIconWidth", "nIconHeight", "nX", "nY"] {
            arg(a, f, name, "Core.IntProperty", 4)?;
        }
        arg(a, f, "Canvas", "Core.ObjectProperty", size_of::<*mut UObject>())?;
        arg(a, resolved(a, group, "GetScaleFactor")?, "nCanvasSizeX", "Core.IntProperty", 4)?;
        bool_arg(a, resolved(a, group, "HandleMenuModeSwitching")?, "bMenuMode")?;
        arg(a, resolved(a, group, "GetDrawColor")?, "ReturnValue", "Core.StructProperty", 4)?;
        let mut item = object(a, group, "siList")?;
        let mut remaining = a.object_count();
        while !item.is_null() {
            if !live(a, item) || remaining <= 0 {
                return Ok(false);
            }
            remaining -= 1;
            for name in ["bMenuModeOnly", "bDisplayWhenCountZero", "bIncrementPosWhenCountZero"] {
                read_boolean(a, item, name)?;
            }
            int_of(a, item, "nCount")?;
            item_layout(a, resolved(a, item, "DrawItem")?, false)?;
            // Custom children need only the actual drawing signature: execute them once at their slot.
            let _ = admits_item(a, item, canvas)?;
            resolved(a, item, "GetHudIconUSize")?;
            resolved(a, item, "GetHudIconVSize")?;
            item = object(a, item, "siNext")?;
        }
        Ok(true)
    }
}
unsafe fn render_group(
    a: CoreAccess<'_>,
    group: *mut UObject,
    canvas: *mut UObject,
    menu: bool,
    full_cut: bool,
) -> RuntimeResult<()> {
    unsafe {
        let scale = int_of(a, canvas, "SizeX")? as f32 / 640. * crate::display_options::hud_scale(a);
        if menu {
            return Ok(());
        }
        if !read_boolean(a, group, "bCurrRenderInCutScene")? && full_cut {
            return Ok(());
        }
        invoke_virtual(
            a,
            group,
            "HandleMenuModeSwitching",
            &[("bMenuMode", V::Bool(menu))],
            &[],
            ptr::null_mut(),
        )?;
        if !live(a, group) || !live(a, canvas) {
            return Err(RuntimeError::new("Status group destroyed during menu callback"));
        }
        if layout_route(a, group)?.is_none() {
            return Err(RuntimeError::new("Status layout became unsupported during menu callback"));
        }
        let saved =
            prop(a, canvas, "DrawColor", "Core.StructProperty", 4)?.cast::<[u8; 4]>().read_unaligned();
        let mut tint = [0u8; 4];
        invoke_virtual(a, group, "GetDrawColor", &[], &[], (&raw mut tint).cast())?;
        if !live(a, group) || !live(a, canvas) {
            return Err(RuntimeError::new("Status group destroyed during color callback"));
        }
        let target = CanvasTarget { canvas, tile_style: None, fonts: [ptr::null_mut(); 4] };
        target.set_color(a, tint)?;
        // Read list and positioning policy only AFTER HandleMenuModeSwitching, which may change state/list.
        // Match the VM's siLoop local when another receiver unlinks the current
        // item and collects. Only the mutable current-item slot is rooted.
        let mut current_item = object(a, group, "siList")?;
        let item_slot = &raw mut current_item;
        a.with_script_roots(&[hp2_core::script_runtime::ScriptRootRegion::Object { slot: item_slot }], || {
            let mut first = true;
            let (mut x, mut y) = (0, 0);
            loop {
                let item = item_slot.read();
                if item.is_null() {
                    break;
                }
                if !live(a, item) || !live(a, group) || !live(a, canvas) {
                    return Err(RuntimeError::new("Status list destroyed during callback"));
                }
                if menu || !read_boolean(a, item, "bMenuModeOnly")? {
                    if first {
                        let width = icon_size(a, item, true)?;
                        let height = icon_size(a, item, false)?;
                        (x, y) = position(a, group, canvas, menu, width, height)?;
                        first = false;
                    }
                    if !live(a, item) || !live(a, group) || !live(a, canvas) {
                        return Err(RuntimeError::new("Status item destroyed during position callback"));
                    }
                    let count = int_of(a, item, "nCount")?;
                    let (draw, increment) = visibility(
                        count,
                        read_boolean(a, item, "bDisplayWhenCountZero")?,
                        read_boolean(a, item, "bIncrementPosWhenCountZero")?,
                    );
                    if draw {
                        child(a, item, canvas, x, y, scale)?;
                    }
                    if !live(a, item) || !live(a, group) || !live(a, canvas) {
                        return Err(RuntimeError::new("Status item destroyed during drawing callback"));
                    }
                    if increment {
                        let horizontal = read_boolean(a, group, "bDisplayHorizontally")?;
                        let size = icon_size(a, item, horizontal)?;
                        if !live(a, group) || !live(a, canvas) {
                            return Err(RuntimeError::new("Status group destroyed during spacing callback"));
                        }
                        let spacing = int_of(a, group, "nSpaceBetweenIcons")?;
                        if horizontal {
                            x = advance(x, scale, size, spacing);
                        } else {
                            y = advance(y, scale, size, spacing);
                        }
                    }
                    if read_boolean(a, group, "bDisplayJustFirstItem")? {
                        break;
                    }
                }
                // Callback mutation is visible to traversal: never snapshot next links across DrawItem.
                item_slot.write(object(a, item, "siNext")?);
            }
            target.set_color(a, saved)
        })
    }
}
unsafe fn callback(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    f: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    if !live(a, receiver) {
        return Ok(ScriptPreCallDecision::Continue);
    }
    unsafe {
        let Some(canvas) = param_object(a, f, params, size, "Canvas") else {
            return Ok(ScriptPreCallDecision::Continue);
        };
        if !live(a, canvas) {
            return Ok(ScriptPreCallDecision::Continue);
        }
        if resolved(a, receiver, "RenderHudItemManager")? != f {
            return Ok(ScriptPreCallDecision::Continue);
        }
        let prepared = (|| -> RuntimeResult<_> {
            let (mo, mm) = bool_arg(a, f, "bMenuMode")?;
            let (co, cm) = bool_arg(a, f, "bFullCutMode")?;
            let menu = params.add(mo).cast::<u32>().read_unaligned() & mm != 0;
            if !preflight_group(a, receiver, canvas, menu)? {
                return Ok(None);
            }
            Ok(Some((menu, params.add(co).cast::<u32>().read_unaligned() & cm != 0)))
        })();
        let flags = match prepared {
            Ok(Some(flags)) => flags,
            Ok(None) => return Ok(ScriptPreCallDecision::Continue),
            Err(e) => {
                super::warn(a, &e);
                return Ok(ScriptPreCallDecision::Continue);
            }
        };
        render_group(a, receiver, canvas, flags.0, flags.1)?;
        Ok(ScriptPreCallDecision::Consume)
    }
}
pub(super) unsafe fn install(a: CoreAccess<'_>) -> RuntimeResult<Option<impl Drop + '_>> {
    // SAFETY: the guard owns canonical function observation; StatusManager and Idle wrappers stay script.
    unsafe {
        if !super::enabled() {
            return Ok(None);
        }
        let f = find_function(a, "HGame.StatusGroup", "Core.Class", "RenderHudItemManager")?;
        if f.is_null() {
            return Ok(None);
        }
        Ok(Some(a.install_script_pre_observer("ui-status-groups", &[f], callback)?))
    }
}
#[cfg(test)]
pub(super) fn assert_view() {
    assert_eq!(visibility(0, false, false), (false, false));
    assert_eq!(visibility(0, false, true), (false, true));
    assert_eq!(visibility(0, true, false), (true, true));
    assert_eq!(visibility(-1, true, false), (false, false));
    assert_eq!(advance(10, 1.25, 31, 4), 53);
    assert_eq!(advance(i32::MAX, 1., 1, 0), i32::MIN);
    assert_eq!(count_anchor(790, 592, (0, 0), 1., (30., 20.), (800, 600)), (768., 578.));
    assert_eq!(count_anchor(790, 590, (0, 0), 1., (30., 20.), (800, 600)), (768., 580.));
    assert_eq!(count_anchor(-20, -30, (0, 0), 1., (30., 20.), (800, 600)), (-35., -40.));
    let expected =
        [(0, 0), (5, 87), (5, 362), (5, 175), (612, 5), (520, 5), (745, 5), (745, 207), (5, 500), (745, 500)];
    for (family, expected) in expected.into_iter().enumerate() {
        assert_eq!(
            final_coordinates(family, (800, 600), (40, 20), None, 75, 1.0),
            expected,
            "layout family {family}"
        );
    }
    assert_eq!(final_coordinates(8, (800, 600), (40, 20), Some(400), 75, 1.0), (5, 368));
    assert_eq!(final_coordinates(9, (800, 600), (40, 20), Some(400), 75, 1.0), (745, 368));
    assert_eq!(fly_origin(0, (5, 7), 20, 1.25, 600), (5, -20));
    assert_eq!(fly_origin(3, (5, 7), 20, 1.25, 600), (5, 625));
    assert_eq!(fly_coordinates((100, 100), (0, -100), true, 0.25, 1.), (75, 50));
    assert_eq!(fly_coordinates((100, 100), (0, -100), false, 0.25, 1.), (25, -50));
    let model = CountView {
        text: "0/10".into(),
        at: (4., 8.),
        size: (25., 12.),
        color: [206, 200, 190, 255],
        shadow: [0, 0, 0, 255],
    };
    let mut ui = Ui::new(Store::new(), move || count_view(&model), HostMetrics::default());
    ui.resize(800., 600.);
    ui.relayout();
    assert_eq!(
        ui.draw().iter().filter(|c| matches!(c, hp2_ui::DrawCmd::Text { .. })).count(),
        2,
        "count and contrast shadow both paint"
    );
    let store = Store::new();
    let signal = store.signal(CountView {
        text: "1".into(),
        at: (4., 8.),
        size: (25., 12.),
        color: [1, 2, 3, 255],
        shadow: [0, 0, 0, 255],
    });
    let observed = signal.clone();
    let mut ui = Ui::new(store, move || count_view(&observed.get()), HostMetrics::default());
    ui.resize(800., 600.);
    ui.relayout();
    let first = ui.draw();
    signal.set(CountView {
        text: "2".into(),
        at: (40., 80.),
        size: (25., 12.),
        color: [7, 11, 13, 255],
        shadow: [0, 0, 0, 255],
    });
    ui.relayout();
    let changed = ui.draw();
    assert_ne!(first, changed, "a retained view must observe a changed snapshot");
    assert!(changed.iter().any(|c|matches!(c,hp2_ui::DrawCmd::Text{text,rect,color:Color(7,11,13,255),..} if text=="2"&&rect.x==40.&&rect.y==80.)));
}

#[cfg(all(test, feature = "compiled-script-catalog"))]
mod tests {
    use super::*;
    use hp2_abi::engine::generated::{AActor, ALevelInfo};
    use hp2_core::core_access::{CoreOptions, CoreProcessMode, VmObservation};
    use std::{cell::Cell, fs, path::Path};

    #[derive(Clone, Copy)]
    struct CollectingCall {
        parent: *mut UFunction,
        getter: *mut UFunction,
        canvas: *mut UObject,
        saved_font: *mut UObject,
        font_index: i32,
        sentinel_index: i32,
        body_entries: usize,
        getter_entries: usize,
        font_survived: bool,
        sentinel_collected: bool,
    }

    thread_local! {
        static COLLECTING: Cell<Option<CollectingCall>> = const { Cell::new(None) };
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
            COLLECTING.with(|state| {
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

    fn collect_at_font(a: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
        let VmObservation::FunctionEnter { function, .. } = event else {
            return Ok(());
        };
        let Some(mut call) = COLLECTING.with(Cell::get) else {
            return Ok(());
        };
        if function != call.getter {
            return Ok(());
        }
        call.getter_entries += 1;
        // Remove the last reflected reference during a real nested callback.
        // Only the caller's saved native/script local should retain this font.
        unsafe {
            prop(a, call.canvas, "Font", "Core.ObjectProperty", size_of::<*mut UObject>())?
                .cast::<*mut UObject>()
                .write_unaligned(ptr::null_mut());
        }
        a.collect_garbage(0, 0, &|_| Ok(()))?;
        call.font_survived = a.object_at(call.font_index) == call.saved_font;
        call.sentinel_collected = a.object_at(call.sentinel_index).is_null();
        COLLECTING.with(|state| state.set(Some(call)));
        Err(RuntimeError::new("count-font collecting callback failure"))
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
    fn retail_count_saved_font_survives_collecting_callback_until_error_unwinds() {
        assert!(std::env::var_os("HP2_STOCK_HUD").is_none());
        let data =
            std::path::PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("verified retail data"));
        let root =
            std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
                .join(format!("count-font-gc-{}", std::process::id()));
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
        // SAFETY: fixture objects and metadata belong to this owner. Explicit
        // fixture roots exclude the font and sentinel whose lifetime is tested.
        unsafe {
            for package in ["Engine.u", "HGame.u"] {
                a.load_package(&root.join("System").join(package), 1).unwrap();
            }
            let class = a
                .static_load_class(
                    a.native_class("Engine.Actor").unwrap(),
                    ptr::null_mut(),
                    &"HGame.StatusItemStars".chars().map(u32::from).chain([0]).collect::<Vec<_>>(),
                    2,
                )
                .unwrap();
            assert!(!class.is_null());
            let construct =
                |class| a.construct_object(class, a.transient_package(), 0, 0, ptr::null_mut()).unwrap();
            let item = construct(class);
            let level = construct(a.native_class("Engine.LevelInfo").unwrap());
            let world = construct(a.native_class("Engine.Level").unwrap());
            let canvas = construct(a.native_class("Engine.Canvas").unwrap());
            (*level.cast::<ALevelInfo>()).set_b_begun_play(true);
            (*item.cast::<AActor>()).x_level = world.cast();
            prop(a, item, "Level", "Core.ObjectProperty", size_of::<*mut UObject>())
                .unwrap()
                .cast::<*mut UObject>()
                .write_unaligned(level);
            for object in [item, level, world, canvas] {
                a.add_root(object);
            }
            for (name, value) in [("SizeX", 640), ("SizeY", 480)] {
                prop(a, canvas, name, "Core.IntProperty", 4).unwrap().cast::<i32>().write_unaligned(value);
            }
            let parent = find_function(a, "HGame.StatusItem", "Core.Class", "DrawSpecifiedCount").unwrap();
            let getter = resolved(a, item, "GetCountFont").unwrap();
            assert!(!parent.is_null());
            a.add_root(parent.cast());
            a.add_root(getter.cast());
            assert!(admits_specified_count(a, item, canvas).unwrap());
            let scope = a
                .install_script_scope_observer("count-font-gc-witness-scope", &[parent], body_scope)
                .unwrap();
            for modern in [false, true] {
                let saved_font = construct(a.native_class("Engine.Font").unwrap());
                let sentinel = construct(a.native_class("Core.Object").unwrap());
                prop(a, canvas, "Font", "Core.ObjectProperty", size_of::<*mut UObject>())
                    .unwrap()
                    .cast::<*mut UObject>()
                    .write_unaligned(saved_font);
                let call = CollectingCall {
                    parent,
                    getter,
                    canvas,
                    saved_font,
                    font_index: (*saved_font).index,
                    sentinel_index: (*sentinel).index,
                    body_entries: 0,
                    getter_entries: 0,
                    font_survived: false,
                    sentinel_collected: false,
                };
                COLLECTING.with(|state| state.set(Some(call)));
                let guard = if modern { crate::ui_hud::install(a).unwrap() } else { None };
                assert!(!modern || guard.is_some());
                a.set_vm_observer(Some(collect_at_font));
                let error = crate::ui_vm::invoke_resolved(
                    a,
                    item,
                    parent,
                    &[
                        ("Canvas", V::Obj(canvas)),
                        ("nCurrX", V::I(137)),
                        ("nCurrY", V::I(211)),
                        ("fScaleFactor", V::F(1.25)),
                        ("nLocalCount", V::I(7)),
                    ],
                    &[],
                    ptr::null_mut(),
                )
                .unwrap_err();
                a.clear_vm_observer(collect_at_font);
                let observed = COLLECTING.with(|state| state.replace(None)).unwrap();
                assert!(error.to_string().contains("count-font collecting callback failure"), "{error}");
                assert_eq!(
                    observed.body_entries,
                    usize::from(!modern),
                    "actual installed versus stock body execution, not admission notification"
                );
                assert_eq!(observed.getter_entries, 1, "no stock replay after the collecting error");
                assert!(
                    observed.sentinel_collected,
                    "the nested callback actually collects unrooted objects"
                );
                assert!(
                    observed.font_survived,
                    "saved Canvas font collected while its caller is active; modern={modern}"
                );
                assert!(
                    object(a, canvas, "Font").unwrap().is_null(),
                    "callback partial effect survives the error"
                );
                drop(guard);
                a.collect_garbage(0, 0, &|_| Ok(())).unwrap();
                assert!(
                    a.object_at(call.font_index).is_null(),
                    "saved font becomes collectible after scope/error cleanup"
                );
            }
            drop(scope);
        }
        owner.shutdown().unwrap();
    }

    #[derive(Clone, Copy)]
    struct CollectingItem {
        render: *mut UFunction,
        query: *mut UFunction,
        group: *mut UObject,
        item: *mut UObject,
        item_index: i32,
        actor_slot: *mut *mut AActor,
        sentinel_index: i32,
        body_entries: usize,
        query_entries: usize,
        item_survived: bool,
        sentinel_collected: bool,
    }

    thread_local! {
        static COLLECTING_ITEM: Cell<Option<CollectingItem>> = const { Cell::new(None) };
    }

    unsafe fn item_body_scope(
        _: CoreAccess<'_>,
        _: *mut UObject,
        function: *mut UFunction,
        _: *const u8,
        _: usize,
        phase: hp2_core::ScriptScopePhase,
    ) -> RuntimeResult<()> {
        if phase == hp2_core::ScriptScopePhase::Enter {
            COLLECTING_ITEM.with(|state| {
                if let Some(mut call) = state.get()
                    && function == call.render
                {
                    call.body_entries += 1;
                    state.set(Some(call));
                }
            });
        }
        Ok(())
    }

    fn collect_at_position(a: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
        let VmObservation::FunctionEnter { object: receiver, function, .. } = event else {
            return Ok(());
        };
        let Some(mut call) = COLLECTING_ITEM.with(Cell::get) else {
            return Ok(());
        };
        if function != call.query {
            return Ok(());
        }
        assert_ne!(receiver, call.item, "the collecting helper must not root the item as its receiver");
        call.query_entries += 1;
        // Remove both reflected owners. The caller's siLoop/current-item local
        // is now the only legitimate root, not the fixture or helper receiver.
        unsafe {
            prop(a, call.group, "siList", "Core.ObjectProperty", size_of::<*mut UObject>())?
                .cast::<*mut UObject>()
                .write_unaligned(ptr::null_mut());
            call.actor_slot.write(ptr::null_mut());
        }
        a.collect_garbage(0, 0, &|_| Ok(()))?;
        call.item_survived = a.object_at(call.item_index) == call.item;
        call.sentinel_collected = a.object_at(call.sentinel_index).is_null();
        COLLECTING_ITEM.with(|state| state.set(Some(call)));
        Err(RuntimeError::new("status current-item collecting position failure"))
    }

    #[derive(Clone, Copy, Default)]
    struct CollectingTraversal {
        query: *mut UFunction,
        height: *mut UFunction,
        group: *mut UObject,
        item: *mut UObject,
        item_index: i32,
        replacement: *mut UObject,
        replacement_index: i32,
        obsolete: *mut UObject,
        obsolete_index: i32,
        actor_slot: *mut *mut AActor,
        sentinel_index: i32,
        queries: usize,
        item_heights: usize,
        replacement_heights: usize,
        obsolete_heights: usize,
        item_survived_first: bool,
        replacement_survived_first: bool,
        obsolete_collected: bool,
        sentinel_collected: bool,
        prior_item_collected: bool,
        replacement_survived_second: bool,
    }

    thread_local! {
        static COLLECTING_TRAVERSAL: Cell<Option<CollectingTraversal>> = const { Cell::new(None) };
    }

    fn collect_during_traversal(a: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
        let VmObservation::FunctionEnter { object: receiver, function, .. } = event else {
            return Ok(());
        };
        let Some(mut call) = COLLECTING_TRAVERSAL.with(Cell::get) else {
            return Ok(());
        };
        if function == call.query {
            assert_eq!(call.queries, 0);
            call.queries += 1;
            // The real layout body still runs. Replace the link after the
            // caller selected its current item, then remove both list owners.
            unsafe {
                for (object, name, value) in
                    [(call.item, "siNext", call.replacement), (call.group, "siList", ptr::null_mut())]
                {
                    prop(a, object, name, "Core.ObjectProperty", size_of::<*mut UObject>())?
                        .cast::<*mut UObject>()
                        .write_unaligned(value);
                }
                call.actor_slot.write(ptr::null_mut());
            }
            a.collect_garbage(0, 0, &|_| Ok(()))?;
            call.item_survived_first = a.object_at(call.item_index) == call.item;
            call.replacement_survived_first = a.object_at(call.replacement_index) == call.replacement;
            call.obsolete_collected = a.object_at(call.obsolete_index).is_null();
            call.sentinel_collected = a.object_at(call.sentinel_index).is_null();
        } else if function == call.height {
            if receiver == call.item {
                call.item_heights += 1;
            } else if receiver == call.obsolete {
                call.obsolete_heights += 1;
            } else if receiver == call.replacement {
                call.replacement_heights += 1;
                // The caller has advanced its local: retain the replacement,
                // not the previous item or an obsolete snapshot of the list.
                a.collect_garbage(0, 0, &|_| Ok(()))?;
                call.prior_item_collected = a.object_at(call.item_index).is_null();
                call.replacement_survived_second = a.object_at(call.replacement_index) == call.replacement;
            }
        }
        COLLECTING_TRAVERSAL.with(|state| state.set(Some(call)));
        Ok(())
    }

    #[test]
    #[ignore = "requires verified retail data and HP2_ARTIFACT_DIR"]
    fn retail_group_current_item_survives_collecting_position_error() {
        use hp2_abi::engine::generated::{FStateFrame, TArrayRaw, ULevel};
        use hp2_core::array_storage::{self, Hp2ArraySlots};
        assert!(std::env::var_os("HP2_STOCK_HUD").is_none());
        let data =
            std::path::PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("verified retail data"));
        let root =
            std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
                .join(format!("group-item-gc-{}", std::process::id()));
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
        // SAFETY: the live owner owns every record and the Level owns its actor
        // array allocation. Neither the item nor sentinel is a fixture root.
        unsafe {
            for package in ["Engine.u", "HGame.u"] {
                a.load_package(&root.join("System").join(package), 1).unwrap();
            }
            let actor_class = |name: &str| {
                let class = a
                    .static_load_class(
                        a.native_class("Engine.Actor").unwrap(),
                        ptr::null_mut(),
                        &name.chars().map(u32::from).chain([0]).collect::<Vec<_>>(),
                        2,
                    )
                    .unwrap();
                assert!(!class.is_null(), "missing retail actor {name}");
                class
            };
            let construct =
                |class| a.construct_object(class, a.transient_package(), 0, 0, ptr::null_mut()).unwrap();
            let group = construct(actor_class("HGame.StatusGroupPotionIngr"));
            let manager = construct(actor_class("HGame.StatusManager"));
            let harry = construct(actor_class("HGame.harry"));
            let hud = construct(actor_class("HGame.HPHud"));
            let cut = construct(actor_class("HGame.CutSceneManager"));
            let item_class = actor_class("HGame.StatusItemFlobberMucus");
            let level = construct(a.native_class("Engine.LevelInfo").unwrap());
            let world = construct(a.native_class("Engine.Level").unwrap());
            let canvas = construct(a.native_class("Engine.Canvas").unwrap());
            let set_object = |object, name, value| {
                prop(a, object, name, "Core.ObjectProperty", size_of::<*mut UObject>())
                    .unwrap()
                    .cast::<*mut UObject>()
                    .write_unaligned(value);
            };
            for (object, name, value) in [
                (group, "smParent", manager),
                (manager, "PlayerHarry", harry),
                (harry, "myHUD", hud),
                (hud, "managerCutScene", cut),
            ] {
                set_object(object, name, value);
            }
            let actors = ptr::addr_of_mut!((*world.cast::<ULevel>()).base.actors).cast::<TArrayRaw>();
            assert_eq!(
                array_storage::add(
                    Hp2ArraySlots {
                        data: &raw mut (*actors).data,
                        num: &raw mut (*actors).num,
                        max: &raw mut (*actors).max,
                    },
                    7,
                    size_of::<*mut AActor>() as i32,
                    ptr::null(),
                    array_storage::system_allocator()
                )
                .unwrap(),
                0
            );
            (*level.cast::<ALevelInfo>()).set_b_begun_play(true);
            for (index, actor) in [level, group, manager, harry, hud, cut].into_iter().enumerate() {
                (*actors).data.cast::<*mut AActor>().add(index).write(actor.cast());
                (*actor.cast::<AActor>()).x_level = world.cast();
                set_object(actor, "Level", level);
            }
            let actor_slot = (*actors).data.cast::<*mut AActor>().add(6);
            actor_slot.write(ptr::null_mut());
            a.add_root(world);
            a.add_root(canvas);
            for (name, value) in [("SizeX", 640), ("SizeY", 480)] {
                prop(a, canvas, name, "Core.IntProperty", 4).unwrap().cast::<i32>().write_unaligned(value);
            }
            a.initialize_execution(group).unwrap();
            let hold = a
                .find_object_by_name(
                    a.native_class("Core.State").unwrap(),
                    &"HGame.StatusGroup.Hold".chars().map(u32::from).collect::<Vec<_>>(),
                )
                .unwrap()
                .unwrap();
            (*(*group).state_frame.cast::<FStateFrame>()).state_node = hold.cast();
            let render = find_function(a, "HGame.StatusGroup", "Core.Class", "RenderHudItemManager").unwrap();
            let query = resolved(a, cut, "GetMaxBorderHeightFromCanvasHeight").unwrap();
            assert_eq!(resolved(a, group, "RenderHudItemManager").unwrap(), render);
            for function in [render, query] {
                a.add_root(function.cast());
            }
            let scope =
                a.install_script_scope_observer("group-item-gc-body", &[render], item_body_scope).unwrap();
            let mut stock_color = None;
            for modern in [false, true] {
                let item = construct(item_class);
                (*item.cast::<AActor>()).x_level = world.cast();
                set_object(item, "Level", level);
                set_object(group, "siList", item);
                actor_slot.write(item.cast());
                for (name, value) in [("nActualIconW", 32), ("nActualIconH", 48), ("nCount", 1)] {
                    prop(a, item, name, "Core.IntProperty", 4).unwrap().cast::<i32>().write_unaligned(value);
                }
                let color = prop(a, canvas, "DrawColor", "Core.StructProperty", 4).unwrap().cast::<[u8; 4]>();
                color.write_unaligned([11, 23, 37, 251]);
                assert!(
                    preflight_group(a, group, canvas, false).unwrap(),
                    "real held ingredient group must be admitted"
                );
                let sentinel = construct(a.native_class("Core.Object").unwrap());
                let call = CollectingItem {
                    render,
                    query,
                    group,
                    item,
                    item_index: (*item).index,
                    actor_slot,
                    sentinel_index: (*sentinel).index,
                    body_entries: 0,
                    query_entries: 0,
                    item_survived: false,
                    sentinel_collected: false,
                };
                COLLECTING_ITEM.with(|state| state.set(Some(call)));
                let guard = if modern { crate::ui_hud::install(a).unwrap() } else { None };
                assert!(!modern || guard.is_some());
                a.set_vm_observer(Some(collect_at_position));
                let error = crate::ui_vm::invoke_resolved(
                    a,
                    group,
                    render,
                    &[
                        ("Canvas", V::Obj(canvas)),
                        ("bMenuMode", V::Bool(false)),
                        ("bFullCutMode", V::Bool(false)),
                        ("bHalfCutMode", V::Bool(false)),
                    ],
                    &[],
                    ptr::null_mut(),
                )
                .unwrap_err();
                a.clear_vm_observer(collect_at_position);
                let observed = COLLECTING_ITEM.with(|state| state.replace(None)).unwrap();
                assert!(
                    error.to_string().contains("status current-item collecting position failure"),
                    "{error}"
                );
                assert_eq!(
                    observed.body_entries,
                    usize::from(!modern),
                    "installed body must not enter or replay stock script"
                );
                assert_eq!(observed.query_entries, 1, "collecting helper executes once");
                assert!(
                    observed.sentinel_collected,
                    "real nested garbage collection must reclaim the sentinel"
                );
                assert!(
                    object(a, group, "siList").unwrap().is_null() && actor_slot.read().is_null(),
                    "callback removal from both reflected owners remains committed"
                );
                let partial_color = color.read_unaligned();
                if let Some(expected) = stock_color {
                    assert_eq!(partial_color, expected);
                } else {
                    stock_color = Some(partial_color);
                }
                assert_ne!(
                    partial_color,
                    [11, 23, 37, 251],
                    "draw-color assignment precedes the failing layout query"
                );
                assert!(
                    observed.item_survived,
                    "current item was collected while caller local is active; modern={modern}"
                );
                drop(guard);
                a.collect_garbage(0, 0, &|_| Ok(())).unwrap();
                assert!(
                    a.object_at(call.item_index).is_null(),
                    "current-item root releases after error unwind"
                );
            }
            // Exercise the uncertain slot-update edge too: successful real
            // helpers, a callback-replaced next link, and collection at both
            // iterations. Zero-count items reserve spacing without drawing.
            crate::stock_graphics_menu::boolean(a, group, "bDisplayHorizontally", false).unwrap();
            crate::stock_graphics_menu::boolean(a, group, "bDisplayJustFirstItem", false).unwrap();
            let height = find_function(a, "HGame.StatusItem", "Core.Class", "GetHudIconVSize").unwrap();
            a.add_root(height.cast());
            for modern in [false, true] {
                let item = construct(item_class);
                let obsolete = construct(item_class);
                let replacement = construct(item_class);
                for actor in [item, obsolete, replacement] {
                    (*actor.cast::<AActor>()).x_level = world.cast();
                    set_object(actor, "Level", level);
                    for (name, value) in [("nActualIconW", 32), ("nActualIconH", 48), ("nCount", 0)] {
                        prop(a, actor, name, "Core.IntProperty", 4)
                            .unwrap()
                            .cast::<i32>()
                            .write_unaligned(value);
                    }
                    for (name, value) in [
                        ("bMenuModeOnly", false),
                        ("bDisplayWhenCountZero", false),
                        ("bIncrementPosWhenCountZero", true),
                    ] {
                        crate::stock_graphics_menu::boolean(a, actor, name, value).unwrap();
                    }
                }
                set_object(item, "siNext", obsolete);
                set_object(group, "siList", item);
                actor_slot.write(item.cast());
                let color = prop(a, canvas, "DrawColor", "Core.StructProperty", 4).unwrap().cast::<[u8; 4]>();
                let saved_color = [19, 31, 47, 241];
                color.write_unaligned(saved_color);
                assert!(preflight_group(a, group, canvas, false).unwrap());
                let sentinel = construct(a.native_class("Core.Object").unwrap());
                COLLECTING_ITEM.with(|state| {
                    state.set(Some(CollectingItem {
                        render,
                        query,
                        group,
                        item,
                        item_index: (*item).index,
                        actor_slot,
                        sentinel_index: (*sentinel).index,
                        body_entries: 0,
                        query_entries: 0,
                        item_survived: false,
                        sentinel_collected: false,
                    }))
                });
                COLLECTING_TRAVERSAL.with(|state| {
                    state.set(Some(CollectingTraversal {
                        query,
                        height,
                        group,
                        item,
                        item_index: (*item).index,
                        replacement,
                        replacement_index: (*replacement).index,
                        obsolete,
                        obsolete_index: (*obsolete).index,
                        actor_slot,
                        sentinel_index: (*sentinel).index,
                        ..Default::default()
                    }))
                });
                let guard = if modern { crate::ui_hud::install(a).unwrap() } else { None };
                assert!(!modern || guard.is_some());
                a.set_vm_observer(Some(collect_during_traversal));
                crate::ui_vm::invoke_resolved(
                    a,
                    group,
                    render,
                    &[
                        ("Canvas", V::Obj(canvas)),
                        ("bMenuMode", V::Bool(false)),
                        ("bFullCutMode", V::Bool(false)),
                        ("bHalfCutMode", V::Bool(false)),
                    ],
                    &[],
                    ptr::null_mut(),
                )
                .unwrap();
                a.clear_vm_observer(collect_during_traversal);
                let body = COLLECTING_ITEM.with(|state| state.replace(None)).unwrap();
                let observed = COLLECTING_TRAVERSAL.with(|state| state.replace(None)).unwrap();
                assert_eq!(body.body_entries, usize::from(!modern));
                assert_eq!(
                    (
                        observed.queries,
                        observed.item_heights,
                        observed.replacement_heights,
                        observed.obsolete_heights
                    ),
                    (1, 2, 1, 0),
                    "follow the callback's replacement link, never an eager next-list snapshot"
                );
                assert!(
                    observed.item_survived_first
                        && observed.replacement_survived_first
                        && observed.obsolete_collected
                        && observed.sentinel_collected,
                    "only the live current-item chain survives the first collection; modern={modern}"
                );
                assert!(
                    observed.prior_item_collected && observed.replacement_survived_second,
                    "the rooted caller slot advances to the replacement; modern={modern}"
                );
                assert!(object(a, group, "siList").unwrap().is_null() && actor_slot.read().is_null());
                assert_eq!(color.read_unaligned(), saved_color, "successful traversal restores Canvas color");
                drop(guard);
                a.collect_garbage(0, 0, &|_| Ok(())).unwrap();
                assert!(
                    a.object_at(observed.replacement_index).is_null(),
                    "advanced item releases after normal return"
                );
            }
            drop(scope);
        }
        owner.shutdown().unwrap();
    }
}
