//! The complete duelling selector as a toolkit view of script-owned state.
use hp2_abi::engine::generated::{UFunction, UObject};
use hp2_core::{
    ScriptPreCallDecision,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    name_owner::FindName,
};
use hp2_ui::{
    BlendMode, Color, Fit, Font, Node, Rect, Signal, Size, Store, TextureRef, Ui, col, image, label,
};
use std::cell::RefCell;

use super::{CanvasState, CanvasTarget, find_function, int_of, param_object, player_fonts};
use crate::{
    stock_graphics_menu::{Weak, is_a, live, object, prop},
    ui_host::{DrawTarget, HostMetrics, find_class, render_commands},
};

/// Actual retail HudItemManager.GetScaleFactor divides the Canvas width by 640.
const BASE_WIDTH: f32 = 640.;
/// Actual retail RenderHudItemManager starts at 175 (the prototype uses 200).
const START_Y: f32 = 175.;
const HOTKEYS: [&str; 3] = ["1", "2", "3"];
const TEXTURES: [(&str, &str); 3] = [
    ("textureSpellRictusempra", "textureSpellRictusempraSel"),
    ("textureSpellMimblewimble", "textureSpellMimblewimbleSel"),
    ("textureSpellExpelliarmus", "textureSpellExpelliarmusSel"),
];

#[derive(Clone, Debug, PartialEq)]
enum SelectorPhase {
    Icon {
        texture: i32,
        size: (i32, i32),
        position: (i32, i32),
        scale: f32,
        tint: [u8; 4],
    },
    Hotkey {
        text: &'static str,
        size: (f32, f32),
        position: (i32, i32),
        width: i32,
        scale: f32,
        tint: [u8; 4],
    },
}

struct SelectorUi {
    receiver: Weak,
    model: Signal<SelectorPhase>,
    ui: Ui,
    metrics: HostMetrics,
}

thread_local! {
    static VIEWS: RefCell<Vec<SelectorUi>> = const { RefCell::new(Vec::new()) };
}

fn hotkey_font(width: i32) -> Font {
    Font::Slot(if width <= 512 {
        3
    } else if width <= 640 {
        2
    } else {
        1
    })
}

fn view(phase: &SelectorPhase) -> Node {
    let child = match *phase {
        SelectorPhase::Icon { texture, size: (w, h), position: (x, y), scale, tint } => {
            image(TextureRef(format!("#{texture}")), Fit::Stretch)
                .color(Color(tint[0], tint[1], tint[2], tint[3]))
                .at(x as f32, y as f32)
                .width(Size::Px(w as f32 * scale))
                .height(Size::Px(h as f32 * scale))
        }
        SelectorPhase::Hotkey { text, size: (w, h), position: (x, y), width, scale, tint } => {
            // Retail truncates the scaled anchor before subtracting half the
            // measured text, then truncates that subtraction separately.
            let dx = ((20. * scale) as i32 as f32 - w / 2.) as i32;
            let dy = ((50. * scale) as i32 as f32 - h / 2.) as i32;
            label(text)
                .font(hotkey_font(width))
                .color(Color(tint[0], tint[1], tint[2], tint[3]))
                .at(x.wrapping_add(dx) as f32, y.wrapping_add(dy) as f32)
                .width(Size::Px(w))
                .height(Size::Px(h))
        }
    };
    col().children([child])
}

/// Do not swallow custom drawing or scale callbacks when replacing the base view.
unsafe fn base_route(a: CoreAccess<'_>, receiver: *mut UObject) -> RuntimeResult<bool> {
    // SAFETY: the caller checked receiver liveness; class and function objects are
    // canonical metadata owned by Core throughout this synchronous callback.
    unsafe {
        let Some(class) = find_class(a, "HGame.SpellSelector")? else {
            return Ok(false);
        };
        if !is_a(a, receiver, class.cast()) {
            return Ok(false);
        }
        for (owner, name) in [
            ("HGame.HudItemManager", "GetScaleFactor"),
            ("HGame.SpellSelector", "DrawSpellIcon"),
            ("HGame.SpellSelector", "DrawHotKeyText"),
        ] {
            let expected = find_function(a, owner, "Core.Class", name)?;
            let resolved =
                a.find_object_function_by_name(receiver, a.intern_str(name, FindName::Find)?, false)?;
            if expected.is_null() || resolved != expected {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

unsafe fn preflight(a: CoreAccess<'_>, receiver: *mut UObject, canvas: *mut UObject) -> RuntimeResult<()> {
    // Preserve the existing pre-effect startup fallback, without retaining any
    // future texture or font selection across a Canvas callback.
    unsafe {
        let selection = prop(a, receiver, "CurrSelection", "Core.ByteProperty", 1)?.read();
        for (i, (normal_name, selected_name)) in TEXTURES.into_iter().enumerate() {
            let normal = object(a, receiver, normal_name)?;
            let selected = object(a, receiver, selected_name)?;
            if !live(a, normal) {
                return Err(RuntimeError::new("Spell selector spacing texture unavailable"));
            }
            let texture = if usize::from(selection) == i { selected } else { normal };
            if !texture.is_null() {
                if !live(a, texture) {
                    return Err(RuntimeError::new("Spell selector icon unavailable"));
                }
                int_of(a, texture, "USize")?;
                int_of(a, texture, "VSize")?;
            }
            int_of(a, normal, "VSize")?;
        }
        let width = int_of(a, canvas, "SizeX")?;
        int_of(a, canvas, "SizeY")?;
        prop(a, canvas, "DrawColor", "Core.StructProperty", 4)?;
        let level = object(a, receiver, "Level")?;
        if !live(a, level) {
            return Err(RuntimeError::new("Spell selector level unavailable"));
        }
        let fonts = player_fonts(a, object(a, level, "PlayerHarryActor")?)?;
        let Font::Slot(slot) = hotkey_font(width) else { unreachable!() };
        if !live(a, fonts[usize::from(slot)]) {
            return Err(RuntimeError::new("Spell selector font unavailable"));
        }
        Ok(())
    }
}

/// Unlike the subtitle target, the selector preserves the incoming tile tint
/// and does not force masked text style. Native Canvas draws own cursor/CurYL
/// and style side effects; only Font and DrawColor are restored, as in stock.
struct SelectorTarget {
    canvas: CanvasTarget,
}

impl DrawTarget for SelectorTarget {
    unsafe fn fill(&self, _: CoreAccess<'_>, _: Rect, _: [u8; 4]) -> RuntimeResult<()> {
        Err(RuntimeError::new("Unexpected selector fill"))
    }
    unsafe fn texture_object(&self, a: CoreAccess<'_>, name: &str) -> RuntimeResult<*mut UObject> {
        // SAFETY: this delegates the existing live Canvas texture bridge.
        unsafe { self.canvas.texture_object(a, name) }
    }
    unsafe fn segment(
        &self,
        a: CoreAccess<'_>,
        texture: *mut UObject,
        dest: Rect,
        src: Rect,
        color: [u8; 4],
        blend: BlendMode,
    ) -> RuntimeResult<()> {
        // SAFETY: the current icon stays rooted across texture lock and its
        // synchronous script callbacks; no retained-view borrow is held.
        unsafe { self.canvas.segment(a, texture, dest, src, color, blend) }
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
        // SAFETY: the Canvas and font remain live for this synchronous draw. Use
        // canonical bitmap-compatible text, including its cursor updates.
        unsafe {
            self.canvas.set_font(a, font)?;
            self.canvas.set_color(a, color)?;
            self.canvas.set_pos(a, x, y)?;
            let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
            crate::canvas_owner::draw_text(a, self.canvas.canvas.cast(), &units, false, 0)
        }
    }
}

unsafe fn paint_phase(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    retained: &mut Option<SelectorUi>,
    target: &SelectorTarget,
    phase: SelectorPhase,
) -> RuntimeResult<()> {
    unsafe {
        let retained = retained.get_or_insert_with(|| {
            let store = Store::new();
            let current = store.signal(phase.clone());
            let observed = current.clone();
            let metrics = HostMetrics::default();
            SelectorUi {
                receiver: Weak::new(receiver),
                model: current,
                ui: Ui::new(store, move || view(&observed.get()), metrics.clone()),
                metrics,
            }
        });
        if let SelectorPhase::Hotkey { text, size, width, .. } = &phase {
            retained.metrics.learn(text, hotkey_font(*width), *size);
        }
        retained.model.set(phase);
        {
            retained.ui.resize(
                int_of(a, target.canvas.canvas, "SizeX")? as f32,
                int_of(a, target.canvas.canvas, "SizeY")? as f32,
            );
        }
        retained.ui.relayout();
        // SAFETY: this phase owns its commands and holds no view-registry borrow
        // across the target's synchronous native/script callbacks.
        render_commands(target, a, &retained.ui.draw(), &retained.metrics)
    }
}

unsafe fn selector_scale(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    canvas: *mut UObject,
    function: *mut UFunction,
) -> RuntimeResult<f32> {
    let mut scale = 0.;
    let result = &raw mut scale;
    unsafe {
        crate::ui_vm::invoke_lowered::<8>(
            a,
            receiver,
            function,
            &[("Canvas", crate::ui_vm::V::Obj(canvas))],
            result.cast(),
            || {
                result.write(
                    int_of(a, canvas, "SizeX")? as f32 / BASE_WIDTH * crate::display_options::hud_scale(a),
                );
                Ok(())
            },
        )?;
    }
    Ok(scale)
}

unsafe fn hotkey_fonts(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    width: i32,
) -> RuntimeResult<[*mut UObject; 4]> {
    unsafe {
        let (end, font_name) = if width <= 512 {
            (0x00c8_u32, "LocalTinyFont")
        } else if width <= 640 {
            (0x0120, "LocalSmallFont")
        } else {
            (0x0160, "LocalMedFont")
        };
        let console_class = find_class(a, "HGame.baseConsole")?
            .ok_or_else(|| RuntimeError::new("Spell selector console class unavailable"))?;
        let mut current = receiver;
        for (index, field) in ["Level", "PlayerHarryActor", "Player", "Console"].into_iter().enumerate() {
            let name = if current.is_null() {
                "Unknown"
            } else {
                current = object(a, current, field)?;
                field
            };
            if index == 3 && !is_a(a, current, console_class) {
                current = std::ptr::null_mut();
            }
            if current.is_null() {
                let message: Vec<_> = format!("Accessed None: {name}").chars().map(u32::from).collect();
                a.log_script(receiver, function.cast(), end - 8 * (3 - index as u32), "Log", &message)?;
            }
        }
        let mut fonts = [std::ptr::null_mut(); 4];
        let Font::Slot(slot) = hotkey_font(width) else { unreachable!() };
        if !current.is_null() {
            fonts[usize::from(slot)] = object(a, current, font_name)?;
        }
        Ok(fonts)
    }
}

unsafe fn paint(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    canvas: *mut UObject,
) -> RuntimeResult<()> {
    // Remove the retained view before any draw: no RefCell borrow crosses
    // synchronous texture lock, script reentry, or collection.
    let mut retained = VIEWS.with(|views| {
        let mut views = views.borrow_mut();
        views.retain(|view| view.receiver.live(a));
        views.iter().position(|view| view.receiver.p == receiver).map(|index| views.swap_remove(index))
    });
    let result = unsafe {
        (|| {
            let scale_function = find_function(a, "HGame.HudItemManager", "Core.Class", "GetScaleFactor")?;
            let icon_function = find_function(a, "HGame.SpellSelector", "Core.Class", "DrawSpellIcon")?;
            let hotkey_function = find_function(a, "HGame.SpellSelector", "Core.Class", "DrawHotKeyText")?;
            let scale = selector_scale(a, receiver, canvas, scale_function)?;
            let x = (2. * scale) as i32;
            let mut y = (START_Y * scale) as i32;
            // The script's textureSpellIcon local starts null and remains live
            // through its hotkey and spacing read, until the next assignment.
            let mut icon = std::ptr::null_mut();
            let icon_slot = &raw mut icon;
            a.with_script_roots(
                &[hp2_core::script_runtime::ScriptRootRegion::Object { slot: icon_slot }],
                || {
                    for (i, (normal_name, selected_name)) in TEXTURES.into_iter().enumerate() {
                        let selection = prop(a, receiver, "CurrSelection", "Core.ByteProperty", 1)?.read();
                        icon = object(
                            a,
                            receiver,
                            if usize::from(selection) == i { selected_name } else { normal_name },
                        )?;
                        crate::ui_vm::invoke_lowered::<8>(
                            a,
                            receiver,
                            icon_function,
                            &[
                                ("Canvas", crate::ui_vm::V::Obj(canvas)),
                                ("fScaleFactor", crate::ui_vm::V::F(scale)),
                                ("textureSpellIcon", crate::ui_vm::V::Obj(icon)),
                                ("nIconX", crate::ui_vm::V::I(x)),
                                ("nIconY", crate::ui_vm::V::I(y)),
                                ("strHotKey", crate::ui_vm::V::S(HOTKEYS[i])),
                            ],
                            std::ptr::null_mut(),
                            || {
                                let bare = CanvasTarget {
                                    canvas,
                                    tile_style: None,
                                    fonts: [std::ptr::null_mut(); 4],
                                };
                                bare.set_pos(a, x as f32, y as f32)?;
                                if !icon.is_null() {
                                    let phase = SelectorPhase::Icon {
                                        texture: (*icon).index,
                                        size: (int_of(a, icon, "USize")?, int_of(a, icon, "VSize")?),
                                        position: (x, y),
                                        scale,
                                        tint: prop(a, canvas, "DrawColor", "Core.StructProperty", 4)?
                                            .cast::<[u8; 4]>()
                                            .read_unaligned(),
                                    };
                                    paint_phase(
                                        a,
                                        receiver,
                                        &mut retained,
                                        &SelectorTarget { canvas: bare },
                                        phase,
                                    )?;
                                }
                                crate::ui_vm::invoke_lowered::<8>(
                                    a,
                                    receiver,
                                    hotkey_function,
                                    &[
                                        ("Canvas", crate::ui_vm::V::Obj(canvas)),
                                        ("nIconX", crate::ui_vm::V::I(x)),
                                        ("nIconY", crate::ui_vm::V::I(y)),
                                        ("strHotKey", crate::ui_vm::V::S(HOTKEYS[i])),
                                    ],
                                    std::ptr::null_mut(),
                                    || {
                                        // DrawHotKeyText saves Font only AFTER DrawIcon returns.
                                        let text_scale = selector_scale(a, receiver, canvas, scale_function)?;
                                        let width = int_of(a, canvas, "SizeX")?;
                                        let mut saved = CanvasState::save(a, canvas)?;
                                        let font_slot = &raw mut saved.font;
                                        a.with_script_roots(
                                            &[hp2_core::script_runtime::ScriptRootRegion::Object {
                                                slot: font_slot,
                                            }],
                                            || {
                                                let draw = (|| {
                                                    let tint = [206, 200, 190, saved.color[3]];
                                                    CanvasTarget {
                                                        canvas,
                                                        tile_style: None,
                                                        fonts: [std::ptr::null_mut(); 4],
                                                    }
                                                    .set_color(a, tint)?;
                                                    let fonts =
                                                        hotkey_fonts(a, receiver, hotkey_function, width)?;
                                                    let target = SelectorTarget {
                                                        canvas: CanvasTarget {
                                                            canvas,
                                                            tile_style: None,
                                                            fonts,
                                                        },
                                                    };
                                                    let size = target.canvas.text_size(
                                                        a,
                                                        HOTKEYS[i],
                                                        hotkey_font(width),
                                                    )?;
                                                    paint_phase(
                                                        a,
                                                        receiver,
                                                        &mut retained,
                                                        &target,
                                                        SelectorPhase::Hotkey {
                                                            text: HOTKEYS[i],
                                                            size,
                                                            position: (x, y),
                                                            width,
                                                            scale: text_scale,
                                                            tint,
                                                        },
                                                    )
                                                })(
                                                );
                                                // Preserve the modern error-unwind restoration policy;
                                                // never replay the stock body after partial effects.
                                                let restored = (|| {
                                                    CanvasTarget {
                                                        canvas,
                                                        tile_style: None,
                                                        fonts: [std::ptr::null_mut(); 4],
                                                    }
                                                    .set_color(a, saved.color)?;
                                                    prop(
                                                        a,
                                                        canvas,
                                                        "Font",
                                                        "Core.ObjectProperty",
                                                        size_of::<*mut UObject>(),
                                                    )?
                                                    .cast::<*mut UObject>()
                                                    .write_unaligned(saved.font);
                                                    Ok(())
                                                })(
                                                );
                                                draw.and(restored)
                                            },
                                        )
                                    },
                                )?;
                                Ok(())
                            },
                        )?;
                        if i < 2 {
                            let normal = object(a, receiver, normal_name)?;
                            let height = if normal.is_null() {
                                // Frozen retail cursors authenticated by the actual
                                // stock late-second/third-icon differential.
                                let offset = [0x008c, 0x00f7][i];
                                let text: Vec<u32> = "Accessed None: "
                                    .chars()
                                    .chain(normal_name.chars())
                                    .map(u32::from)
                                    .collect();
                                a.log_script(receiver, function.cast(), offset, "Log", &text)?;
                                0
                            } else {
                                int_of(a, normal, "VSize")?
                            };
                            y = y.wrapping_add((height.wrapping_add(4) as f32 * scale) as i32);
                        }
                    }
                    Ok(())
                },
            )
        })()
    };
    if let Some(retained) = retained.filter(|view| view.receiver.live(a)) {
        VIEWS.with(|views| views.borrow_mut().push(retained));
    }
    result
}

unsafe fn callback(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    if !live(a, receiver) {
        return Ok(ScriptPreCallDecision::Continue);
    }
    // SAFETY: observer metadata and parameters are supplied by Core for this
    // live invocation. Only the admitted base route is suppressed.
    unsafe {
        if !base_route(a, receiver)? {
            return Ok(ScriptPreCallDecision::Continue);
        }
        let Some(canvas) = param_object(a, function, params, size, "Canvas") else {
            return Ok(ScriptPreCallDecision::Continue);
        };
        if !live(a, canvas) {
            return Ok(ScriptPreCallDecision::Continue);
        }
        // Fallback is allowed only before measurements or rendering can have
        // effects. Missing resources during startup remain stock-owned.
        if let Err(error) = preflight(a, receiver, canvas) {
            super::warn(a, &error);
            return Ok(ScriptPreCallDecision::Continue);
        }
        paint(a, receiver, function, canvas)?;
        Ok(ScriptPreCallDecision::Consume)
    }
}

pub(super) unsafe fn install(a: CoreAccess<'_>) -> RuntimeResult<Option<impl Drop + '_>> {
    // SAFETY: canonical function metadata is retained by the observer guard.
    unsafe {
        if !super::enabled() {
            return Ok(None);
        }
        let draw = find_function(a, "HGame.SpellSelector", "Core.Class", "RenderHudItemManager")?;
        if draw.is_null() {
            return Ok(None);
        }
        Ok(Some(a.install_script_pre_observer("ui-spell-selector", &[draw], callback)?))
    }
}

#[cfg(test)]
pub(super) fn assert_view() {
    use hp2_ui::DrawCmd;
    let metrics = HostMetrics::default();
    let initial = SelectorPhase::Icon {
        texture: 0,
        size: (64, 80),
        position: (2, 218),
        scale: 1.25,
        tint: [17, 33, 65, 73],
    };
    let store = Store::new();
    let current = store.signal(initial);
    let observed = current.clone();
    let mut ui = Ui::new(store, move || view(&observed.get()), metrics.clone());
    ui.resize(800., 600.);
    let ys = [218, 303, 388];
    for (i, y) in ys.into_iter().enumerate() {
        current.set(SelectorPhase::Icon {
            texture: i as i32,
            size: (64, if i == 0 { 80 } else { 64 }),
            position: (2, y),
            scale: 1.25,
            tint: [17, 33, 65, 73],
        });
        let commands = ui.draw();
        assert!(matches!(&commands[0],
            DrawCmd::Image { rect, texture, fit: Fit::Stretch, color, blend: BlendMode::Inherit }
            if rect.x == 2. && rect.y == y as f32 && rect.h == if i == 0 {100.} else {80.}
                && texture.0 == format!("#{i}") && *color == Color(17, 33, 65, 73)));
        metrics.learn(HOTKEYS[i], hotkey_font(800), (9., 13.));
        current.set(SelectorPhase::Hotkey {
            text: HOTKEYS[i],
            size: (9., 13.),
            position: (2, y),
            width: 800,
            scale: 1.25,
            tint: [206, 200, 190, 73],
        });
        let commands = ui.draw();
        assert!(matches!(&commands[0], DrawCmd::Text { rect, text, color, .. }
            if rect.x == 22. && rect.y == y as f32 + 55. && text == HOTKEYS[i]
                && *color == Color(206, 200, 190, 73)));
    }
    for (width, slot) in [(512, 3), (513, 2), (640, 2), (641, 1), (1280, 1)] {
        let scale = width as f32 / BASE_WIDTH;
        let x = (2. * scale) as i32;
        let y = (START_Y * scale) as i32;
        metrics.learn("1", hotkey_font(width), (9., 13.));
        current.set(SelectorPhase::Hotkey {
            text: "1",
            size: (9., 13.),
            position: (x, y),
            width,
            scale,
            tint: [206, 200, 190, 73],
        });
        ui.resize(width as f32, 720.);
        let commands = ui.draw();
        let dx = ((20. * scale) as i32 as f32 - 4.5) as i32;
        let dy = ((50. * scale) as i32 as f32 - 6.5) as i32;
        assert!(
            matches!(&commands[0], DrawCmd::Text { rect, font, text, .. }
            if *font == Font::Slot(slot) && text == "1"
                && rect.x == x.wrapping_add(dx) as f32 && rect.y == y.wrapping_add(dy) as f32),
            "font threshold and integer centering at width {width}: {:?}",
            commands[0]
        );
    }
}

#[cfg(all(test, feature = "compiled-script-catalog"))]
mod gc_witness {
    use super::*;
    use hp2_abi::engine::generated::{
        AActor, ALevelInfo, FFontCharacter, FFontPage, FSceneNode, TArrayRaw, TMapCharChar, TMapCharCharPair,
        UCanvas, UClient, UFont, ULevel, URenderDevice, USDLClient, UScriptedTexture, UViewport,
        UWgpuRenderDevice,
    };
    use hp2_core::{
        array_storage::{self, Hp2ArraySlots},
        core_access::{CoreOptions, CoreProcessMode, VmObservation},
    };
    use std::{
        cell::{Cell, RefCell},
        fs,
        path::Path,
        ptr,
    };

    #[derive(Clone, Copy, Debug)]
    enum NullLink {
        None,
        Console,
        Player,
        Harry,
        Level,
    }

    #[derive(Clone, Copy)]
    struct CollectingCall {
        parent: *mut UFunction,
        render: *mut UFunction,
        query: *mut UFunction,
        ceremony: *mut UObject,
        manager: *mut UObject,
        canvas: *mut UObject,
        drawing_font: *mut UObject,
        saved_font: *mut UObject,
        late: usize,
        null_link: NullLink,
        late_width: i32,
        player: *mut UObject,
        harry: *mut UObject,
        level: *mut UObject,
        selector: *mut UObject,
        next_icon: *mut UObject,
        page: *mut FFontPage,
        original_page_texture: *mut UObject,
        restored_before_next_icon: bool,
        next_icon_reached: bool,
        font_index: i32,
        sentinel_index: i32,
        body_entries: usize,
        render_entries: usize,
        query_entries: usize,
        drawing_font_installed: bool,
        font_survived: bool,
        sentinel_collected: bool,
    }

    thread_local! {
        static CALL: Cell<Option<CollectingCall>> = const { Cell::new(None) };
        static WARNINGS: RefCell<Vec<(i32, String)>> = const { RefCell::new(Vec::new()) };
    }

    fn capture_output(_: CoreAccess<'_>, category: i32, text: &[u32]) -> RuntimeResult<()> {
        let message: String = text.iter().map(|&c| char::from_u32(c).unwrap_or('\u{fffd}')).collect();
        WARNINGS.with(|warnings| warnings.borrow_mut().push((category, message)));
        Ok(())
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
        if function == call.render {
            assert_eq!(receiver, call.ceremony);
            call.render_entries += 1;
            CALL.with(|state| state.set(Some(call)));
            return Ok(());
        }
        if function != call.query {
            return Ok(());
        }
        assert_eq!(receiver, call.manager);
        call.query_entries += 1;
        if call.late != 0 && call.query_entries == 2 {
            unsafe {
                let current = object(a, call.canvas, "Font")?;
                call.restored_before_next_icon = current == call.saved_font
                    && (*call.canvas.cast::<UCanvas>()).cur_y == 175. + 4. * call.late as f32;
            }
            call.next_icon_reached = true;
            CALL.with(|state| state.set(Some(call)));
            return Err(RuntimeError::new("selector next-icon collecting status query failure"));
        }
        // The bitmap path has installed its drawing font over the saved one.
        unsafe {
            let slot = prop(a, call.canvas, "Font", "Core.ObjectProperty", size_of::<*mut UObject>())?
                .cast::<*mut UObject>();
            let current = slot.read_unaligned();
            call.drawing_font_installed = current == call.drawing_font;
            if current == call.saved_font {
                slot.write_unaligned(ptr::null_mut());
            }
        }
        a.collect_garbage(0, 0, &|_| Ok(()))?;
        call.font_survived = a.object_at(call.font_index) == call.saved_font;
        call.sentinel_collected = a.object_at(call.sentinel_index).is_null();
        if call.late != 0 {
            unsafe {
                // The current RenderTexture has already captured its font.
                // Restore that font's real page so its software text can finish.
                ptr::addr_of_mut!((*call.page).texture).write_unaligned(call.original_page_texture.cast());
                prop(a, call.selector, "CurrSelection", "Core.ByteProperty", 1)?.write(call.late as u8);
                prop(
                    a,
                    call.selector,
                    TEXTURES[call.late].1,
                    "Core.ObjectProperty",
                    size_of::<*mut UObject>(),
                )?
                .cast::<*mut UObject>()
                .write_unaligned(call.next_icon);
                for (normal, _) in TEXTURES.iter().take(call.late) {
                    prop(a, call.selector, normal, "Core.ObjectProperty", size_of::<*mut UObject>())?
                        .cast::<*mut UObject>()
                        .write_unaligned(ptr::null_mut());
                }
                prop(a, call.canvas, "SizeX", "Core.IntProperty", 4)?
                    .cast::<i32>()
                    .write_unaligned(call.late_width);
                let link = match call.null_link {
                    NullLink::None => None,
                    NullLink::Console => Some((call.player, "Console")),
                    NullLink::Player => Some((call.harry, "Player")),
                    NullLink::Harry => Some((call.level, "PlayerHarryActor")),
                    NullLink::Level => Some((call.selector, "Level")),
                };
                if let Some((owner, name)) = link {
                    prop(a, owner, name, "Core.ObjectProperty", size_of::<*mut UObject>())?
                        .cast::<*mut UObject>()
                        .write_unaligned(ptr::null_mut());
                }
            }
            CALL.with(|state| state.set(Some(call)));
            return Ok(());
        }
        CALL.with(|state| state.set(Some(call)));
        Err(RuntimeError::new("selector saved-font collecting status query failure"))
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
    fn retail_selector_saved_canvas_font_survives_indirect_scripted_texture_gc() {
        assert!(std::env::var_os("HP2_STOCK_HUD").is_none());
        let data =
            std::path::PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("verified retail data"));
        let root =
            std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
                .join(format!("selector-canvas-font-gc-{}", std::process::id()));
        assert!(!root.exists());
        copy_tree(&data.join("System"), &root.join("System"));
        let ini_path = root.join("System/Default.ini");
        let mut ini = fs::read(&ini_path).unwrap();
        let suppression = b"Suppress=ScriptWarning";
        let position = ini
            .windows(suppression.len())
            .position(|bytes| bytes == suppression)
            .expect("private fixture must enable its null-context diagnostic");
        ini.insert(position, b';');
        fs::write(ini_path, ini).unwrap();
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
            output: capture_output,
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
        let wide = |s: &str| s.chars().map(u32::from).collect::<Vec<_>>();
        a.config_set_units(&wide("Display"), &wide("NativeText"), &wide("False")).unwrap();
        let mut outcomes = Vec::new();
        let mut warning_outputs = Vec::new();
        let diagnostic_categories = ["Warning", "ScriptWarning"]
            .map(|name| a.intern_str(name, hp2_core::name_owner::FindName::Find).unwrap());
        // SAFETY: these canonical objects and their reflected fields belong to
        // this owner. The frame remains on the stack until detached from Canvas;
        // neither the saved font nor the sentinel is a fixture root.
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
            let selector_class = load("HGame.SpellSelector", "Engine.Actor");
            let ceremony_class = load("HGame.CeremonySTextures", "Engine.Actor");
            let harry_class = load("HGame.harry", "Engine.Actor");
            let manager_class = load("HGame.StatusManager", "Engine.Actor");
            let group_class = load("HGame.StatusGroupHousePoints", "Engine.Actor");
            let item_class = load("HGame.StatusItemGryffindorPts", "Engine.Actor");
            for name in [
                "HGame.StatusItemSlytherinPts",
                "HGame.StatusItemHufflepuffPts",
                "HGame.StatusItemRavenclawPts",
            ] {
                load(name, "Engine.Actor");
            }
            let console_class = load("HGame.HPConsole", "Engine.Console");
            let construct =
                |class| a.construct_object(class, a.transient_package(), 0, 0, ptr::null_mut()).unwrap();
            let selector = construct(selector_class);
            let ceremony = construct(ceremony_class);
            let harry = construct(harry_class);
            let manager = construct(manager_class);
            let group = construct(group_class);
            let item = construct(item_class);
            let level = construct(a.native_class("Engine.LevelInfo").unwrap());
            let ceremony_level = construct(a.native_class("Engine.LevelInfo").unwrap());
            let world = construct(a.native_class("Engine.Level").unwrap());
            let canvas = construct(a.native_class("Engine.Canvas").unwrap());
            let texture = a
                .static_load_object(
                    a.native_class("Engine.ScriptedTexture").unwrap(),
                    ptr::null_mut(),
                    hp2_core::lit!("HP_Scripted.Ceremony.Grifpnt"),
                    0,
                )
                .unwrap();
            assert!(!texture.is_null(), "retail ceremony ScriptedTexture must load");
            let next_icon = a
                .static_load_object(
                    a.native_class("Engine.ScriptedTexture").unwrap(),
                    ptr::null_mut(),
                    hp2_core::lit!("HP_Scripted.Ceremony.SlythPnt"),
                    0,
                )
                .unwrap();
            let small_icon = a
                .static_load_object(
                    a.native_class("Engine.Texture").unwrap(),
                    ptr::null_mut(),
                    hp2_core::lit!("HP2_Menu.Icons.HP2SpellRictusempra"),
                    0,
                )
                .unwrap();
            assert!(!next_icon.is_null() && !small_icon.is_null());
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
            let console = a.construct_object(console_class, player, 0, 0, ptr::null_mut()).unwrap();
            let device = a
                .construct_object(
                    a.native_class("WgpuDrv.WgpuRenderDevice").unwrap(),
                    player,
                    0,
                    0,
                    ptr::null_mut(),
                )
                .unwrap();
            let font = a
                .static_load_object(
                    a.native_class("Engine.Font").unwrap(),
                    ptr::null_mut(),
                    hp2_core::lit!("HGame.BigInkFont"),
                    0,
                )
                .unwrap();
            assert!(!font.is_null(), "retail bitmap font must load");
            assert!(
                !ptr::addr_of!((*texture.cast::<UScriptedTexture>()).palette_map).read_unaligned().is_null()
            );
            let set_object = |owner, name, value| {
                prop(a, owner, name, "Core.ObjectProperty", size_of::<*mut UObject>())
                    .unwrap()
                    .cast::<*mut UObject>()
                    .write_unaligned(value);
            };
            let original_notify = object(a, texture, "NotifyActor").unwrap();
            let original_time =
                ptr::addr_of!((*texture.cast::<UScriptedTexture>()).base.base.__last_update_time)
                    .read_unaligned();
            let next_notify = object(a, next_icon, "NotifyActor").unwrap();
            let next_time =
                ptr::addr_of!((*next_icon.cast::<UScriptedTexture>()).base.base.__last_update_time)
                    .read_unaligned();
            (*level.cast::<ALevelInfo>()).set_b_begun_play(true);
            (*ceremony_level.cast::<ALevelInfo>()).set_b_begun_play(true);
            let actors = ptr::addr_of_mut!((*world.cast::<ULevel>()).base.actors).cast::<TArrayRaw>();
            let actor_list = [level, ceremony_level, selector, ceremony, harry, manager, group, item];
            array_storage::add(
                Hp2ArraySlots {
                    data: &raw mut (*actors).data,
                    num: &raw mut (*actors).num,
                    max: &raw mut (*actors).max,
                },
                actor_list.len() as i32,
                size_of::<*mut AActor>() as i32,
                ptr::null(),
                array_storage::system_allocator(),
            )
            .unwrap();
            for (index, actor) in actor_list.into_iter().enumerate() {
                (*actors).data.cast::<*mut AActor>().add(index).write(actor.cast());
                (*actor.cast::<AActor>()).x_level = world.cast();
                set_object(actor, "Level", level);
            }
            for (owner, name, value) in [
                (selector, "Owner", harry),
                (level, "PlayerHarryActor", harry),
                (harry, "Player", player),
                (player, "Actor", harry),
                (player, "Console", console),
                (ceremony, "Level", ceremony_level),
                (ceremony_level, "PlayerHarryActor", harry),
                (harry, "managerStatus", manager),
                (manager, "PlayerHarry", harry),
                (manager, "sgList", group),
                (group, "smParent", manager),
                (group, "siList", item),
                (item, "sgParent", group),
                (ceremony, "stexSlytherin", next_icon),
                (next_icon, "NotifyActor", ceremony),
                (ceremony, "stexGryffindor", texture),
                (texture, "NotifyActor", ceremony),
            ] {
                set_object(owner, name, value);
            }
            for name in ["LocalBigFont", "LocalMedFont", "LocalSmallFont", "LocalTinyFont", "IntMedFont"] {
                set_object(console, name, font);
            }
            (*client.cast::<UClient>()).set_native_text(false);
            assert!(!(*client.cast::<UClient>()).native_text());
            ptr::addr_of_mut!((*client.cast::<USDLClient>()).ui_scale).write_unaligned(1.);
            let viewport = player.cast::<UViewport>();
            ptr::addr_of_mut!((*viewport).ren_dev).write_unaligned(device.cast());
            ptr::addr_of_mut!((*viewport).size_x).write_unaligned(640);
            ptr::addr_of_mut!((*viewport).size_y).write_unaligned(480);
            ptr::addr_of_mut!((*device.cast::<URenderDevice>()).viewport).write_unaligned(player.cast());
            let mut frame: FSceneNode = std::mem::zeroed();
            frame.viewport = player.cast();
            frame.level = world.cast();
            frame.x = 640;
            frame.y = 480;
            frame.fx = 640.;
            frame.fy = 480.;
            let cv = canvas.cast::<UCanvas>();
            ptr::addr_of_mut!((*cv).viewport).write_unaligned(player.cast());
            ptr::addr_of_mut!((*cv).frame).write_unaligned((&raw mut frame).cast());
            (*cv).x = 640;
            (*cv).y = 480;
            (*cv).clip_x = 640.;
            (*cv).clip_y = 480.;
            // Glyph lookup/lock precedes horizontal clipping in DrawString.
            // Keep it offscreen so even the deferred error cannot submit to
            // an uninitialized GPU after the collecting callback returns.
            (*cv).org_x = -4096.;
            let bitmap = font.cast::<UFont>();
            let font_name = ptr::addr_of!((*bitmap).font_name).read_unaligned();
            assert!(
                font_name.num == 0
                    || (font_name.num == 1
                        && !font_name.data.is_null()
                        && font_name.data.cast::<u32>().read_unaligned() == 0),
                "the selected retail font must use bitmap pages"
            );
            let cpp = ptr::addr_of!((*bitmap).characters_per_page).read_unaligned();
            assert!(cpp > 0);
            let mut glyph = u32::from(b'1');
            if ptr::addr_of!((*bitmap).is_remapped).read_unaligned() != 0 {
                let map = ptr::addr_of!((*bitmap).char_remap).cast::<TMapCharChar>();
                let pairs = ptr::addr_of!((*map).pairs).read_unaligned();
                let hash_count = ptr::addr_of!((*map).hash_count).read_unaligned();
                let hash = ptr::addr_of!((*map).hash).read_unaligned().cast::<i32>();
                assert!(hash_count > 0 && !hash.is_null() && !pairs.data.is_null());
                let first = hash.add((glyph as i32 & (hash_count - 1)) as usize).read_unaligned();
                let entries = pairs.data.cast::<TMapCharCharPair>();
                let index = hp2_core::map_storage::find_index_with(
                    first,
                    |i| Ok::<bool, ()>(i >= 0 && i < pairs.num && (*entries.add(i as usize)).key == glyph),
                    |i| Ok::<i32, ()>((*entries.add(i as usize)).hash_next),
                )
                .unwrap();
                assert!(index >= 0 && index < pairs.num, "retail 1 glyph must be mapped");
                glyph = (*entries.add(index as usize)).value;
            }
            let pages = ptr::addr_of!((*bitmap).pages).read_unaligned();
            let page_index = glyph as i32 / cpp;
            assert!(page_index >= 0 && page_index < pages.num && !pages.data.is_null());
            let page = pages.data.cast::<FFontPage>().add(page_index as usize);
            let chars = ptr::addr_of!((*page).characters).read_unaligned();
            let char_index = glyph as i32 % cpp;
            assert!(char_index < chars.num && !chars.data.is_null());
            let metric = chars.data.cast::<FFontCharacter>().add(char_index as usize).read_unaligned();
            assert!(
                metric.u_size > 0 && metric.u_size < 100 && metric.v_size > 0 && metric.v_size < 100,
                "retail 1 glyph needs concrete metrics fitting the fixture"
            );
            let original_texture = ptr::addr_of!((*page).texture).read_unaligned().cast::<UObject>();
            assert!(!original_texture.is_null());
            // A small real icon clips before tile lock; the wider scripted
            // second icon intersects the frame and errors during lock.
            let margin = (int_of(a, small_icon, "USize").unwrap() + 4).max(metric.u_size + 30);
            assert!(
                int_of(a, next_icon, "USize").unwrap() > margin,
                "retail scripted icon must cross the frame after the first icon clips"
            );
            for object in [
                world,
                canvas,
                client,
                player,
                console,
                device,
                font,
                texture,
                next_icon,
                small_icon,
                original_texture,
            ] {
                a.add_root(object);
            }
            if !original_notify.is_null() {
                a.add_root(original_notify);
            }
            if !next_notify.is_null() {
                a.add_root(next_notify);
            }
            ptr::addr_of_mut!((*page).texture).write_unaligned(texture.cast());
            let parent =
                find_function(a, "HGame.SpellSelector", "Core.Class", "RenderHudItemManager").unwrap();
            let render = find_function(a, "HGame.CeremonySTextures", "Core.Class", "RenderTexture").unwrap();
            let query = crate::ui_console_views::resolved(a, manager, "GetStatusGroup").unwrap();
            assert!(!parent.is_null() && !render.is_null() && !query.is_null());
            assert_eq!(
                crate::ui_console_views::resolved(a, selector, "RenderHudItemManager").unwrap(),
                parent
            );
            for function in [parent, render, query] {
                a.add_root(function.cast());
            }
            let scope =
                a.install_script_scope_observer("selector-canvas-font-gc", &[parent], body_scope).unwrap();
            let cases = [
                (0, NullLink::None, 640),
                (1, NullLink::None, 640),
                (2, NullLink::None, 640),
                (2, NullLink::Console, 512),
                (2, NullLink::Console, 640),
                (2, NullLink::Console, 800),
                (2, NullLink::Player, 640),
                (2, NullLink::Harry, 640),
                (2, NullLink::Level, 640),
            ];
            // Complete every stock case first, retaining its diagnostics even
            // if a later native invocation aborts before the final comparison.
            for (modern, &(late, null_link, late_width)) in
                [false, true].into_iter().flat_map(|modern| cases.iter().map(move |case| (modern, case)))
            {
                for (owner, name, value) in [
                    (player, "Console", console),
                    (harry, "Player", player),
                    (level, "PlayerHarryActor", harry),
                    (selector, "Level", level),
                ] {
                    set_object(owner, name, value);
                }
                prop(a, canvas, "SizeX", "Core.IntProperty", 4).unwrap().cast::<i32>().write_unaligned(640);
                for (normal, selected) in TEXTURES {
                    set_object(selector, normal, small_icon);
                    set_object(selector, selected, small_icon);
                }
                prop(a, selector, "CurrSelection", "Core.ByteProperty", 1).unwrap().write(0);
                (*cv).org_x = if late != 0 { -(margin as f32) } else { -4096. };
                ptr::addr_of_mut!((*page).texture).write_unaligned(texture.cast());
                let saved_font = construct(a.native_class("Engine.Font").unwrap());
                let sentinel = construct(a.native_class("Core.Object").unwrap());
                set_object(canvas, "Font", saved_font);
                for tex in [texture, next_icon] {
                    ptr::addr_of_mut!((*tex.cast::<UScriptedTexture>()).base.base.__last_update_time)
                        .write_unaligned(0i64.to_ne_bytes());
                }
                ptr::addr_of_mut!((*viewport).current_time)
                    .write_unaligned(hp2_core::time::from_double(1.0).to_ne_bytes());
                let call = CollectingCall {
                    parent,
                    render,
                    query,
                    ceremony,
                    manager,
                    canvas,
                    drawing_font: font,
                    saved_font,
                    late,
                    null_link,
                    late_width,
                    player,
                    harry,
                    level,
                    selector,
                    next_icon,
                    page,
                    original_page_texture: original_texture,
                    restored_before_next_icon: false,
                    next_icon_reached: false,
                    font_index: (*saved_font).index,
                    sentinel_index: (*sentinel).index,
                    body_entries: 0,
                    render_entries: 0,
                    query_entries: 0,
                    drawing_font_installed: false,
                    font_survived: false,
                    sentinel_collected: false,
                };
                CALL.with(|state| state.set(Some(call)));
                let guard = if modern { install(a).unwrap() } else { None };
                assert!(!modern || guard.is_some());
                let before =
                    crate::render_device_owner::draw_stats(device.cast::<UWgpuRenderDevice>()).unwrap();
                WARNINGS.with(|warnings| warnings.borrow_mut().clear());
                a.set_vm_observer(Some(collect_at_query));
                let result = crate::ui_vm::invoke_resolved(
                    a,
                    selector,
                    parent,
                    &[("Canvas", crate::ui_vm::V::Obj(canvas))],
                    &[],
                    ptr::null_mut(),
                );
                a.clear_vm_observer(collect_at_query);
                warning_outputs.push((
                    late,
                    null_link,
                    late_width,
                    modern,
                    WARNINGS.with(|warnings| warnings.borrow().clone()),
                ));
                fs::write(
                    root.join(format!("case-{modern}-{late}-{null_link:?}-{late_width}.txt")),
                    format!("{:#?}", warning_outputs.last().unwrap()),
                )
                .unwrap();
                let observed = CALL.with(|state| state.replace(None)).unwrap();
                let restored_after_return = object(a, canvas, "Font").unwrap() == saved_font;
                fs::write(
                    root.join(format!("result-{modern}-{late}-{null_link:?}-{late_width}.txt")),
                    format!(
                        "result={result:?}\ncallback={:?}\nrestored_after_return={restored_after_return}\n",
                        (observed.render_entries, observed.query_entries, observed.next_icon_reached)
                    ),
                )
                .unwrap();
                let failed = result.is_err();
                let body_entries = observed.body_entries;
                let draw_unchanged =
                    crate::render_device_owner::draw_stats(device.cast::<UWgpuRenderDevice>()).unwrap()
                        == before;
                // Stock and modern have different error restoration semantics.
                // Clear even a stale restored pointer before the next collection.
                set_object(canvas, "Font", ptr::null_mut());
                drop(guard);
                a.collect_garbage(0, 0, &|_| Ok(())).unwrap();
                outcomes.push((
                    (late, null_link, late_width),
                    modern,
                    failed,
                    body_entries,
                    observed.render_entries,
                    observed.query_entries,
                    observed.drawing_font_installed,
                    observed.sentinel_collected,
                    observed.font_survived,
                    a.object_at(call.font_index).is_null(),
                    if matches!(null_link, NullLink::Level) {
                        restored_after_return
                    } else {
                        observed.next_icon_reached && observed.restored_before_next_icon
                    },
                    draw_unchanged,
                ));
            }
            drop(scope);
            ptr::addr_of_mut!((*page).texture).write_unaligned(original_texture.cast());
            set_object(texture, "NotifyActor", original_notify);
            ptr::addr_of_mut!((*texture.cast::<UScriptedTexture>()).base.base.__last_update_time)
                .write_unaligned(original_time);
            set_object(next_icon, "NotifyActor", next_notify);
            ptr::addr_of_mut!((*next_icon.cast::<UScriptedTexture>()).base.base.__last_update_time)
                .write_unaligned(next_time);
            ptr::addr_of_mut!((*cv).frame).write_unaligned(ptr::null_mut());
            ptr::addr_of_mut!((*viewport).ren_dev).write_unaligned(ptr::null_mut());
            ptr::addr_of_mut!((*device.cast::<URenderDevice>()).viewport).write_unaligned(ptr::null_mut());
        }
        owner.shutdown().unwrap();
        fs::write(root.join("null-context-warnings.txt"), format!("{warning_outputs:#?}")).unwrap();
        for &(
            (late, null_link, _),
            modern,
            failed,
            body,
            renders,
            queries,
            drawing,
            sentinel,
            survived,
            released,
            next_restored,
            no_gpu,
        ) in &outcomes
        {
            assert!(
                failed
                    && body == usize::from(!modern)
                    && drawing
                    && sentinel
                    && survived
                    && released
                    && no_gpu
                    && if matches!(null_link, NullLink::Level) {
                        renders == 1 && queries == 1 && next_restored
                    } else if late != 0 {
                        renders == 2 && queries == 2 && next_restored
                    } else {
                        renders == 1 && queries == 1
                    },
                "selector saved-font / late-icon callback contract: {outcomes:?}"
            );
        }
        let (stock_cases, native_cases) = warning_outputs.split_at(warning_outputs.len() / 2);
        for (stock_case, native_case) in stock_cases.iter().zip(native_cases) {
            let (late, null_link, _, _, stock) = stock_case;
            let native = &native_case.4;
            let spacing: Vec<_> =
                stock.iter().filter(|(_, text)| text.contains("Accessed None: textureSpell")).collect();
            let expected_spacing = if matches!(null_link, NullLink::Level) { 1 } else { *late };
            assert_eq!(
                spacing.len(),
                expected_spacing,
                "stock null-context diagnostics: {warning_outputs:?}"
            );
            assert!(
                spacing.iter().all(|(_, text)| text.contains("SpellSelector.RenderHudItemManager")),
                "stock spacing diagnostic must retain its function identity: {warning_outputs:?}"
            );
            let diagnostics = |all: &Vec<(i32, String)>| {
                all.iter()
                    .filter(|(category, _)| diagnostic_categories.contains(category))
                    .cloned()
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                diagnostics(native),
                diagnostics(stock),
                "native warning categories, full function/cursor identity and order must match stock: {warning_outputs:?}"
            );
        }
    }
}
