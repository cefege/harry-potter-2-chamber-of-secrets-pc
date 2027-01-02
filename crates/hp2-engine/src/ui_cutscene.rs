//! The complete CutSceneManager.DrawText view. Hold/SlideIn/SlideOut remain
//! script dispatchers; existing time-based border policy is not replaced here.
use std::{cell::RefCell, mem::size_of, ptr};

use hp2_abi::engine::generated::{TArrayRaw, UFunction, UObject};
use hp2_core::{
    ScriptPreCallDecision,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
};
use hp2_ui::{
    BlendMode, Color, Fit, Font, Node, Rect, Signal, Size, Store, TextAlign, TextMetrics, TextureRef, Ui,
    col, image, label,
};

use super::{CanvasTarget, SUBTITLE_SHADOW, param_object, player_fonts, wrap};
use crate::{
    stock_graphics_menu::{Weak, is_a, live, object, prop, read_boolean},
    ui_console_views::{
        self as console, array_slot, declared, float, int, need, parameter, read_string, resolved, set_object,
    },
    ui_host::{HostMetrics, find_class, render_commands},
    ui_vm::{self, V},
};

#[derive(Clone, PartialEq)]
struct Subtitle {
    width: f32,
    line_height: f32,
    font: Font,
    rows: Vec<(String, Color, f32, f32)>,
    /// Darkening strip (top, height) behind enlarged text that outgrows the border bar.
    backing: Option<(f32, f32)>,
}
fn subtitle_view(model: &Subtitle) -> Node {
    let backing = model.backing.map(|(y, h)| {
        image(TextureRef("UWindow.WhiteTexture".to_owned()), Fit::Stretch)
            .color(Color(24, 24, 24, 255))
            .blend(BlendMode::Modulated)
            .at(0., y)
            .width(Size::Px(model.width))
            .height(Size::Px(h))
    });
    col().children(backing.into_iter().chain(model.rows.iter().map(|(text, color, x, y)| {
        label(text)
            .font(model.font)
            .color(*color)
            .text_align(TextAlign::Center)
            .at(*x, *y)
            .width(Size::Px(model.width))
            .height(Size::Px(model.line_height))
    })))
}
struct Retained {
    manager: Weak,
    model: Signal<Subtitle>,
    ui: Ui,
    metrics: HostMetrics,
    previous_metrics: Vec<Option<(f32, f32)>>,
}
thread_local! { static VIEWS: RefCell<Vec<Retained>> = const { RefCell::new(Vec::new()) }; }

#[cfg(test)]
#[test]
fn subtitle_metrics_remeasure_and_invalidate() {
    let mut model = Subtitle {
        width: 800.,
        line_height: 18.,
        font: Font::Slot(1),
        rows: vec![
            ("first".to_owned(), SUBTITLE_SHADOW, 1.5, 1.5),
            ("first".to_owned(), Color(255, 255, 255, 255), 0., 0.),
            ("second".to_owned(), SUBTITLE_SHADOW, 1.5, 19.5),
        ],
        backing: None,
    };
    let metrics = HostMetrics::default();
    let mut previous = Vec::new();
    let calls = RefCell::new(Vec::new());
    let mut measure = |text: &str, font| {
        calls.borrow_mut().push((text.to_owned(), font));
        Ok((text.len() as f32, 18.))
    };
    assert!(refresh_metrics(&metrics, &model, &mut previous, &mut measure).unwrap());
    assert_eq!(*calls.borrow(), [("first".to_owned(), model.font), ("second".to_owned(), model.font)]);
    calls.borrow_mut().clear();
    assert!(!refresh_metrics(&metrics, &model, &mut previous, &mut measure).unwrap());
    assert_eq!(calls.borrow().len(), 2, "unchanged text must still be measured");
    assert!(
        refresh_metrics(&metrics, &model, &mut previous, |text, _| Ok((text.len() as f32 + 1., 18.)))
            .unwrap()
    );
    model.font = Font::Slot(2);
    assert!(
        refresh_metrics(&metrics, &model, &mut previous, |text, _| Ok((text.len() as f32 + 1., 18.)))
            .unwrap()
    );
    assert!(
        refresh_metrics(&metrics, &model, &mut previous, |_, _| Err(RuntimeError::new("measurement failed")))
            .is_err()
    );
}

fn refresh_metrics(
    metrics: &HostMetrics,
    model: &Subtitle,
    previous: &mut Vec<Option<(f32, f32)>>,
    mut measure: impl FnMut(&str, Font) -> RuntimeResult<(f32, f32)>,
) -> RuntimeResult<bool> {
    // Keep every native measurement and its ordering, including the effects and
    // errors of TextSize. Only the subsequent toolkit relayout can be reused.
    previous.clear();
    previous.extend(
        model.rows.iter().map(|(text, _, _, _)| {
            metrics.knows(text, model.font).then(|| metrics.text_size(text, model.font))
        }),
    );
    metrics.clear();
    let mut changed = false;
    for ((text, _, _, _), &old) in model.rows.iter().zip(previous.iter()) {
        if !metrics.knows(text, model.font) {
            let size = measure(text, model.font)?;
            changed |= old != Some(size);
            metrics.learn(text, model.font, size);
        }
    }
    Ok(changed)
}

/// Preserve the existing deliberate wrapping, fallback fonts and shadow policy,
/// rather than silently reverting subtitles to the retail unwrapped formula.
unsafe fn subtitle(
    a: CoreAccess<'_>,
    manager: *mut UObject,
    hud: *mut UObject,
    c: *mut UObject,
    text: &str,
    top: f32,
    height: f32,
    tint: [u8; 4],
    scaled: bool,
) -> RuntimeResult<()> {
    if text.trim().is_empty() || height <= 0. {
        return Ok(());
    }
    unsafe {
        let saved_font = object(a, c, "Font")?;
        let saved_color = console::color(a, c)?;
        let saved_style = prop(a, c, "Style", "Core.ByteProperty", 1)?.read();
        let result = (|| -> RuntimeResult<()> {
            let fonts = player_fonts(a, object(a, hud, "Owner")?)?;
            let target = CanvasTarget { canvas: c, tile_style: None, fonts };
            let width = int(a, c, "SizeX")? as f32;
            let margin = (width * 0.04).max(16.);
            let mut chosen = None;
            for font in [Font::Slot(1), Font::Slot(2), Font::Slot(3)] {
                let mut error = None;
                let mut measure = |value: &str| match target.text_size(a, value, font) {
                    Ok(size) => size.0,
                    Err(e) => {
                        error = Some(e);
                        0.
                    }
                };
                let lines = wrap(text, width.max(1.) - 2. * margin, &mut measure);
                if let Some(error) = error {
                    return Err(error);
                }
                let line_height = target.text_size(a, "Ag", font)?.1;
                let fits = line_height * lines.len() as f32 <= height - 2.;
                chosen = Some((font, lines, line_height));
                if fits {
                    break;
                }
            }
            let Some((font, lines, line_height)) = chosen else {
                return Ok(());
            };
            // The font slot is chosen at the original size; the size option then scales that font
            // (re-wrapping at the larger size) and an overflowing block grows upward from the
            // bottom of the band instead of dropping below the screen.
            let factor = if scaled { crate::ui_accessibility::subtitle_factor(a) } else { 1. };
            crate::canvas_text::with_extra_hud_text_scale(factor, || -> RuntimeResult<()> {
                let (lines, line_height) = if factor == 1. {
                    (lines, line_height)
                } else {
                    let mut error = None;
                    let mut measure = |value: &str| match target.text_size(a, value, font) {
                        Ok(size) => size.0,
                        Err(e) => {
                            error = Some(e);
                            0.
                        }
                    };
                    let lines = wrap(text, width.max(1.) - 2. * margin, &mut measure);
                    if let Some(error) = error {
                        return Err(error);
                    }
                    (lines, target.text_size(a, "Ag", font)?.1)
                };
                let block_height = line_height * lines.len() as f32;
                let y0 = if height <= 4. * line_height && block_height <= height {
                    top + (height - block_height) / 2.
                } else if factor > 1. {
                    (top + height - block_height - line_height * 0.25).max(0.)
                } else {
                    top
                };
                let mut rows = Vec::with_capacity(lines.len() * 2);
                for (index, line) in lines.into_iter().enumerate() {
                    let y = y0 + line_height * index as f32;
                    rows.push((line.clone(), SUBTITLE_SHADOW, 1.5, y + 1.5));
                    rows.push((line, Color(tint[0], tint[1], tint[2], 255), 0., y));
                }
                let backing = (factor > 1. && block_height > height).then(|| {
                    let top = (y0 - line_height * 0.2).max(0.);
                    (top, y0 + block_height + line_height * 0.2 - top)
                });
                let model = Subtitle { width: width.max(1.), line_height, font, rows, backing };
                let mut retained = VIEWS.with(|views| {
                    let mut views = views.borrow_mut();
                    views.retain(|v| v.manager.live(a));
                    views.iter().position(|v| v.manager.p == manager).map(|i| views.swap_remove(i))
                });
                let metrics = retained.as_ref().map_or_else(HostMetrics::default, |v| v.metrics.clone());
                let mut previous =
                    retained.as_mut().map(|v| std::mem::take(&mut v.previous_metrics)).unwrap_or_default();
                let metrics_changed = refresh_metrics(&metrics, &model, &mut previous, |text, font| {
                    target.text_size(a, text, font)
                })?;
                let mut retained = retained.unwrap_or_else(|| {
                    let store = Store::new();
                    let current = store.signal(model.clone());
                    let observed = current.clone();
                    Retained {
                        manager: Weak::new(manager),
                        model: current,
                        ui: Ui::new(store, move || subtitle_view(&observed.get()), metrics.clone()),
                        metrics: metrics.clone(),
                        previous_metrics: Vec::new(),
                    }
                });
                retained.previous_metrics = previous;
                retained.model.set(model);
                retained.ui.resize(width, int(a, c, "SizeY")? as f32);
                if metrics_changed {
                    retained.ui.relayout();
                }
                let result = render_commands(&target, a, &retained.ui.draw(), &metrics);
                if retained.manager.live(a) {
                    VIEWS.with(|views| views.borrow_mut().push(retained));
                }
                result
            })
        })();
        // Retail saves these three fields, not CurX/CurY/CurYL. The toolkit's
        // bitmap-native cursor and line-height effects remain observable.
        let restored = (|| -> RuntimeResult<()> {
            set_object(a, c, "Font", saved_font)?;
            prop(a, c, "DrawColor", "Core.StructProperty", 4)?.cast::<[u8; 4]>().write_unaligned(saved_color);
            prop(a, c, "Style", "Core.ByteProperty", 1)?.write(saved_style);
            Ok(())
        })();
        result?;
        restored
    }
}
unsafe fn harry_hud(a: CoreAccess<'_>, manager: *mut UObject) -> RuntimeResult<*mut UObject> {
    unsafe {
        need(a, manager)?;
        let level = object(a, manager, "Level")?;
        need(a, level)?;
        let harry = object(a, level, "PlayerHarryActor")?;
        need(a, harry)?;
        let hud = object(a, harry, "myHUD")?;
        need(a, hud)?;
        let Some(class) = find_class(a, "HGame.HPHud")? else {
            return Err(RuntimeError::new("Cutscene HUD class unavailable"));
        };
        if !is_a(a, hud, class) {
            return Err(RuntimeError::new("Cutscene HUD cast unavailable"));
        }
        Ok(hud)
    }
}
unsafe fn max_height(a: CoreAccess<'_>, manager: *mut UObject, c: *mut UObject) -> RuntimeResult<i32> {
    unsafe {
        let mut height = 0f32;
        ui_vm::invoke_virtual(
            a,
            manager,
            "GetMaxBorderHeight",
            &[("Canvas", V::Obj(c))],
            &[],
            (&raw mut height).cast(),
        )?;
        need(a, manager)?;
        need(a, c)?;
        Ok(height as i32)
    }
}
unsafe fn subtitle_layout(a: CoreAccess<'_>, f: *mut UFunction) -> RuntimeResult<()> {
    unsafe {
        parameter(a, f, "Canvas", "Core.ObjectProperty", size_of::<*mut UObject>())?;
        parameter(a, f, "strText", "Core.StrProperty", size_of::<TArrayRaw>())?;
        for n in ["nXPos", "nYPos", "nHeight"] {
            parameter(a, f, n, "Core.IntProperty", 4)?;
        }
        parameter(a, f, "colorText", "Core.StructProperty", 4)?;
        Ok(())
    }
}
/// This is one typed existing callback's parameter frame, not a callback
/// language or an instruction driver. Custom DrawCutStyleText executes once.
unsafe fn custom_subtitle(
    a: CoreAccess<'_>,
    hud: *mut UObject,
    c: *mut UObject,
    f: *mut UFunction,
    text: &str,
    y: i32,
    height: i32,
    tint: [u8; 4],
) -> RuntimeResult<()> {
    unsafe {
        subtitle_layout(a, f)?;
        let mut frame = vec![0u64; usize::from((*f).parms_size).div_ceil(8).max(1)];
        let base = frame.as_mut_ptr().cast::<u8>();
        let string_offset = parameter(a, f, "strText", "Core.StrProperty", size_of::<TArrayRaw>())?;
        let mut value: TArrayRaw = std::mem::zeroed();
        a.assign_fstring(&mut value, &text.chars().map(u32::from).chain([0]).collect::<Vec<_>>())?;
        base.add(string_offset).cast::<TArrayRaw>().write_unaligned(value);
        base.add(parameter(a, f, "Canvas", "Core.ObjectProperty", size_of::<*mut UObject>())?)
            .cast::<*mut UObject>()
            .write_unaligned(c);
        for (n, v) in [("nXPos", 0), ("nYPos", y), ("nHeight", height)] {
            base.add(parameter(a, f, n, "Core.IntProperty", 4)?).cast::<i32>().write_unaligned(v);
        }
        base.add(parameter(a, f, "colorText", "Core.StructProperty", 4)?)
            .cast::<[u8; 4]>()
            .write_unaligned(tint);
        let result = a.execute_event(hud, f, base.cast(), ptr::null_mut());
        let mut final_value = base.add(string_offset).cast::<TArrayRaw>().read_unaligned();
        let cleaned = a.destroy_owned_fstring(&mut final_value);
        result?;
        cleaned?;
        need(a, c)
    }
}
#[expect(
    clippy::too_many_arguments,
    reason = "forwards the subtitle event's parameters to either the canonical or the script-overridden draw"
)]
unsafe fn draw_subtitle(
    a: CoreAccess<'_>,
    manager: *mut UObject,
    hud: *mut UObject,
    c: *mut UObject,
    f: *mut UFunction,
    text: &str,
    y: i32,
    height: i32,
    tint: [u8; 4],
    canonical: *mut UFunction,
    scaled: bool,
) -> RuntimeResult<()> {
    unsafe {
        need(a, hud)?;
        if !canonical.is_null() && f == canonical {
            subtitle(a, manager, hud, c, text, y as f32, height as f32, tint, scaled)
        } else {
            custom_subtitle(a, hud, c, f, text, y, height, tint)
        }
    }
}
fn icon_index(counter: i32, drawn: bool) -> i32 {
    let value = if drawn { counter / 10 } else { counter };
    (value as f32 % 3.) as i32
}
unsafe fn icon(a: CoreAccess<'_>, manager: *mut UObject, index: i32) -> RuntimeResult<*mut UObject> {
    unsafe {
        Ok(array_slot(
            a,
            manager,
            "textureFFIcons",
            "Core.ObjectProperty",
            size_of::<*mut UObject>(),
            3,
            index,
        )?
        .cast::<*mut UObject>()
        .read_unaligned())
    }
}
unsafe fn load_icons(a: CoreAccess<'_>, manager: *mut UObject) -> RuntimeResult<()> {
    unsafe {
        if !icon(a, manager, 0)?.is_null() {
            return Ok(());
        }
        let f = declared(a, "Core.Object.DynamicLoadObject")?;
        let Some(texture_class) = find_class(a, "Engine.Texture")? else {
            return Err(RuntimeError::new("Fast-forward texture class unavailable"));
        };
        for (i, path) in
            ["HP2_Menu.Icons.ff1", "HP2_Menu.Icons.ff2", "HP2_Menu.Icons.ff3"].into_iter().enumerate()
        {
            let mut texture: *mut UObject = ptr::null_mut();
            ui_vm::invoke_resolved(
                a,
                manager,
                f,
                &[("ObjectName", V::S(path)), ("ObjectClass", V::Obj(texture_class.cast()))],
                &[],
                (&raw mut texture).cast(),
            )?;
            need(a, manager)?;
            // Preserve the Texture cast, including a failed/null load.
            if !texture.is_null() && !is_a(a, texture, texture_class) {
                texture = ptr::null_mut();
            }
            array_slot(
                a,
                manager,
                "textureFFIcons",
                "Core.ObjectProperty",
                size_of::<*mut UObject>(),
                3,
                i as i32,
            )?
            .cast::<*mut UObject>()
            .write_unaligned(texture);
        }
        Ok(())
    }
}
unsafe fn draw(
    a: CoreAccess<'_>,
    manager: *mut UObject,
    c: *mut UObject,
    canonical: *mut UFunction,
) -> RuntimeResult<()> {
    unsafe {
        // Argument snapshots are deliberately separated by callbacks. In
        // particular, comment/FF state is not hoisted before the first subtitle.
        {
            let mut hud = harry_hud(a, manager)?;
            let hud_slot = &raw mut hud;
            // The VM protects the selected context before evaluating arguments,
            // including the height query on a different receiver.
            a.with_script_roots(
                &[hp2_core::script_runtime::ScriptRootRegion::Object { slot: hud_slot }],
                || {
                    let painter = resolved(a, hud_slot.read(), "DrawCutStyleText")?;
                    let first = read_string(a, manager, "strText")?;
                    let y =
                        ((int(a, c, "SizeY")? as f32 - float(a, manager, "fCurrBorderHeight")?) + 1.) as i32;
                    let height = max_height(a, manager, c)?;
                    let tint = prop(a, manager, "colorCutTextBlue", "Core.StructProperty", 4)?
                        .cast::<[u8; 4]>()
                        .read_unaligned();
                    draw_subtitle(
                        a,
                        manager,
                        hud_slot.read(),
                        c,
                        painter,
                        &first,
                        y,
                        height,
                        tint,
                        canonical,
                        true,
                    )
                },
            )?;
        }
        need(a, manager)?;
        need(a, c)?;
        if !read_string(a, manager, "strCutCommentText")?.is_empty() {
            let mut hud = harry_hud(a, manager)?;
            let hud_slot = &raw mut hud;
            a.with_script_roots(
                &[hp2_core::script_runtime::ScriptRootRegion::Object { slot: hud_slot }],
                || {
                    let painter = resolved(a, hud_slot.read(), "DrawCutStyleText")?;
                    let comment = read_string(a, manager, "strCutCommentText")?;
                    let height = max_height(a, manager, c)?;
                    let tint = prop(a, manager, "colorCutTextBlue", "Core.StructProperty", 4)?
                        .cast::<[u8; 4]>()
                        .read_unaligned();
                    draw_subtitle(
                        a,
                        manager,
                        hud_slot.read(),
                        c,
                        painter,
                        &comment,
                        5,
                        height,
                        tint,
                        canonical,
                        false,
                    )
                },
            )?;
            need(a, manager)?;
            need(a, c)?;
        }
        if read_boolean(a, manager, "bShowFF")? {
            load_icons(a, manager)?;
            let counter = int(a, manager, "curFFIcon")?;
            let centering = icon(a, manager, icon_index(counter, false))?;
            need(a, centering)?;
            let (w, h) = (int(a, centering, "USize")?, int(a, centering, "VSize")?);
            let x = (int(a, c, "SizeX")? / 2) as f32 - (w / 2) as f32;
            let y = (int(a, c, "SizeY")? / 2) as f32 - (h / 2) as f32;
            console::set_pos(a, c, x, y)?;
            let texture = icon(a, manager, icon_index(int(a, manager, "curFFIcon")?, true))?;
            // DrawIcon(None) returns before the tile native; it still follows
            // SetPos, and the icon counter still advances.
            if !texture.is_null() {
                need(a, texture)?;
                let w = int(a, texture, "USize")? as f32;
                let h = int(a, texture, "VSize")? as f32;
                console::tile(a, manager, c, texture, Rect::new(x, y, w, h), Rect::new(0., 0., w, h), false)?;
            }
            prop(a, manager, "curFFIcon", "Core.IntProperty", 4)?
                .cast::<i32>()
                .write_unaligned(int(a, manager, "curFFIcon")?.wrapping_add(1));
        }
        Ok(())
    }
}
unsafe fn preflight(
    a: CoreAccess<'_>,
    manager: *mut UObject,
    c: *mut UObject,
) -> RuntimeResult<*mut UFunction> {
    unsafe {
        need(a, manager)?;
        need(a, c)?;
        for n in ["CurX", "CurY", "CurYL", "OrgX", "OrgY", "ClipX", "ClipY"] {
            float(a, c, n)?;
        }
        int(a, c, "SizeX")?;
        int(a, c, "SizeY")?;
        object(a, c, "Font")?;
        console::color(a, c)?;
        prop(a, c, "Style", "Core.ByteProperty", 1)?;
        for n in ["strText", "strCutCommentText"] {
            read_string(a, manager, n)?;
        }
        float(a, manager, "fCurrBorderHeight")?;
        prop(a, manager, "colorCutTextBlue", "Core.StructProperty", 4)?;
        read_boolean(a, manager, "bShowFF")?;
        int(a, manager, "curFFIcon")?;
        for i in 0..3 {
            let texture = icon(a, manager, i)?;
            if !texture.is_null() {
                need(a, texture)?;
                int(a, texture, "USize")?;
                int(a, texture, "VSize")?;
            }
        }
        let max = resolved(a, manager, "GetMaxBorderHeight")?;
        parameter(a, max, "Canvas", "Core.ObjectProperty", size_of::<*mut UObject>())?;
        parameter(a, max, "ReturnValue", "Core.FloatProperty", 4)?;
        let hud = harry_hud(a, manager)?;
        let canonical = declared(a, "HGame.HPHud.DrawCutStyleText")?;
        let child = resolved(a, hud, "DrawCutStyleText")?;
        subtitle_layout(a, child)?;
        if child == canonical && !canonical.is_null() {
            let fonts = player_fonts(a, object(a, hud, "Owner")?)?;
            if fonts[1..].iter().any(|&font| !live(a, font)) {
                return Err(RuntimeError::new("Cutscene fonts unavailable"));
            }
        }
        let load = declared(a, "Core.Object.DynamicLoadObject")?;
        parameter(a, load, "ObjectName", "Core.StrProperty", size_of::<TArrayRaw>())?;
        parameter(a, load, "ObjectClass", "Core.ObjectProperty", size_of::<*mut UObject>())?;
        if find_class(a, "Engine.Texture")?.is_none() {
            return Err(RuntimeError::new("Cutscene texture class unavailable"));
        }
        if read_boolean(a, manager, "bShowFF")? {
            // Invalid source indices remain a whole-stock route before effects.
            let n = int(a, manager, "curFFIcon")?;
            let centering = icon(a, manager, icon_index(n, false))?;
            icon(a, manager, icon_index(n, true))?;
            if !icon(a, manager, 0)?.is_null() && centering.is_null() {
                return Err(RuntimeError::new("Fast-forward centering texture is null"));
            }
        }
        Ok(canonical)
    }
}
unsafe fn callback(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    _function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    if std::env::var_os("HP2_STOCK_HUD").is_some() || !live(a, receiver) {
        return Ok(ScriptPreCallDecision::Continue);
    }
    let Some(c) = (unsafe { param_object(a, _function, params, size, "Canvas") }) else {
        return Ok(ScriptPreCallDecision::Continue);
    };
    let Ok(canonical) = (unsafe { preflight(a, receiver, c) }) else {
        return Ok(ScriptPreCallDecision::Continue);
    };
    unsafe {
        draw(a, receiver, c, canonical)?;
    }
    Ok(ScriptPreCallDecision::Consume)
}

thread_local! { static TRACE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

unsafe fn trace_selector(
    a: CoreAccess<'_>,
    _receiver: *mut UObject,
    function: *mut UFunction,
) -> RuntimeResult<bool> {
    if function.is_null() || TRACE_COUNT.with(|count| count.get() >= 1000) {
        return Ok(false);
    }
    let name = crate::ui_host::name_of(a, function.cast());
    Ok(["ParseCommand", "DoCutCueNotify", "CutCommand", "CutCommand_Animate", "AnimEnd"]
        .iter()
        .any(|candidate| name.eq_ignore_ascii_case(candidate)))
}

unsafe fn trace_callback(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
    phase: hp2_core::ScriptScopePhase,
) -> RuntimeResult<()> {
    if !matches!(phase, hp2_core::ScriptScopePhase::Enter) || !live(a, receiver) || function.is_null() {
        return Ok(());
    }
    let function_name = crate::ui_host::name_of(a, function.cast());
    let receiver_name = crate::ui_host::name_of(a, receiver);
    if !function_name.eq_ignore_ascii_case("ParseCommand")
        && !receiver_name.eq_ignore_ascii_case("dobby0")
        && !receiver_name.eq_ignore_ascii_case("harry1")
    {
        return Ok(());
    }
    let allowed = TRACE_COUNT.with(|count| {
        let value = count.get();
        if value >= 1000 {
            false
        } else {
            count.set(value + 1);
            true
        }
    });
    if !allowed {
        return Ok(());
    }
    let argument = |name| -> Option<String> {
        let offset =
            unsafe { parameter(a, function, name, "Core.StrProperty", size_of::<TArrayRaw>()) }.ok()?;
        if params.is_null() || offset.checked_add(size_of::<TArrayRaw>())? > size {
            return None;
        }
        let raw = unsafe { params.add(offset).cast::<TArrayRaw>().read_unaligned() };
        if raw.num < 0 || raw.num > 4096 {
            return None;
        }
        unsafe { console::string_value(a, &raw) }.ok()
    };
    let pending = unsafe { read_string(a, receiver, "sCutNotifyCue") }.unwrap_or_default();
    eprintln!(
        "<HP2_CUTSCENE_TRACE> receiver={receiver_name:?} function={function_name:?} command={:?} cue={:?} pending={pending:?}",
        argument("command"),
        argument("cue")
    );
    Ok(())
}

pub(super) unsafe fn install_trace(a: CoreAccess<'_>) -> RuntimeResult<Option<impl Drop + '_>> {
    if std::env::var_os("HP2_CUTSCENE_TRACE").is_none() {
        return Ok(None);
    }
    Ok(Some(unsafe {
        a.install_resolved_script_scope_observer("cutscene-trace", trace_selector, trace_callback)?
    }))
}
pub(super) unsafe fn install(a: CoreAccess<'_>) -> RuntimeResult<Option<impl Drop + '_>> {
    if std::env::var_os("HP2_STOCK_HUD").is_some() {
        return Ok(None);
    }
    let f = unsafe { declared(a, "HGame.CutSceneManager.DrawText")? };
    if f.is_null() {
        return Ok(None);
    }
    Ok(Some(unsafe { a.install_script_pre_observer("ui-cutscene-text", &[f], callback)? }))
}

#[cfg(test)]
pub(super) fn assert_view() {
    assert_eq!((icon_index(11, false), icon_index(11, true)), (2, 1));
    assert_eq!((icon_index(29, false), icon_index(29, true)), (2, 2));
    assert_eq!((icon_index(30, false), icon_index(30, true)), (0, 0));
    // Odd texture dimensions use integer halves before float conversion.
    assert_eq!((801 / 2) as f32 - (65 / 2) as f32, 368.);
    let model = Subtitle {
        width: 800.,
        line_height: 18.,
        font: Font::Slot(1),
        rows: vec![
            ("caption".to_owned(), SUBTITLE_SHADOW, 1.5, 41.5),
            ("caption".to_owned(), Color(1, 2, 3, 255), 0., 40.),
        ],
        backing: None,
    };
    let metrics = HostMetrics::default();
    metrics.learn("caption", Font::Slot(1), (70., 18.));
    let mut ui = Ui::new(Store::new(), move || subtitle_view(&model), metrics);
    ui.resize(800., 600.);
    let commands = ui.draw();
    assert_eq!(commands.iter().filter(|c| matches!(c, hp2_ui::DrawCmd::Text { .. })).count(), 2);
    assert!(!commands.iter().any(|c| matches!(c, hp2_ui::DrawCmd::Image { .. })));
    // Enlarged text adds one modulating strip behind the rows, before them in paint order.
    let backed = Subtitle {
        width: 800.,
        line_height: 18.,
        font: Font::Slot(1),
        rows: vec![("caption".to_owned(), Color(1, 2, 3, 255), 0., 40.)],
        backing: Some((30., 40.)),
    };
    let metrics = HostMetrics::default();
    metrics.learn("caption", Font::Slot(1), (70., 18.));
    let mut ui = Ui::new(Store::new(), move || subtitle_view(&backed), metrics);
    ui.resize(800., 600.);
    let commands = ui.draw();
    let strip = commands.iter().position(|c| matches!(c, hp2_ui::DrawCmd::Image { blend: BlendMode::Modulated, rect, .. } if rect.y == 30. && rect.h == 40.));
    let text = commands.iter().position(|c| matches!(c, hp2_ui::DrawCmd::Text { .. }));
    assert!(strip.is_some() && strip < text);
}

#[cfg(all(test, feature = "compiled-script-catalog"))]
mod gc_witness {
    use super::*;
    use hp2_abi::engine::generated::{AActor, ALevelInfo, ULevel};
    use hp2_core::{
        array_storage::{self, Hp2ArraySlots},
        core_access::{CoreOptions, CoreProcessMode, VmObservation},
    };
    use std::{cell::Cell, fs, path::Path};

    #[derive(Clone, Copy)]
    struct CollectingCall {
        parent: *mut UFunction,
        query: *mut UFunction,
        manager: *mut UObject,
        harry: *mut UObject,
        hud: *mut UObject,
        hud_index: i32,
        actor_slot: *mut *mut AActor,
        first_hud: *mut UObject,
        first_index: i32,
        first_actor_slot: *mut *mut AActor,
        fail_at_comment: bool,
        first_survived: bool,
        first_released: bool,
        sentinel_index: i32,
        body_entries: usize,
        query_entries: usize,
        hud_survived: bool,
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

    fn collect_at_height(a: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
        let (receiver, function) = match event {
            VmObservation::FunctionEnter { object, function, .. }
            | VmObservation::CompiledCall {
                phase: hp2_core::core_access::CompiledCallPhase::FunctionEnter,
                object,
                function,
                ..
            } => (object, function),
            _ => return Ok(()),
        };
        let Some(mut call) = CALL.with(Cell::get) else {
            return Ok(());
        };
        if function != call.query {
            return Ok(());
        }
        assert_eq!(
            receiver, call.manager,
            "the height query must execute on the manager, not the selected HUD"
        );
        assert_ne!(receiver, call.hud);
        call.query_entries += 1;
        if call.fail_at_comment && call.query_entries == 1 {
            // Retarget reflected lookup owners during the first arguments. That
            // invocation must retain its old receiver, not reread the new HUD.
            unsafe {
                for (owner, name) in [(call.harry, "myHUD"), (call.manager, "Owner")] {
                    prop(a, owner, name, "Core.ObjectProperty", size_of::<*mut UObject>())?
                        .cast::<*mut UObject>()
                        .write_unaligned(call.hud);
                }
                call.first_actor_slot.write(ptr::null_mut());
            }
            a.collect_garbage(0, 0, &|_| Ok(()))?;
            call.first_survived = a.object_at(call.first_index) == call.first_hud;
            call.sentinel_collected = a.object_at(call.sentinel_index).is_null();
            CALL.with(|state| state.set(Some(call)));
            return Ok(());
        }
        // SAFETY: the manager, Harry and Level actor array remain rooted by the
        // fixture. These are the three incoming owners of the selected HUD.
        unsafe {
            for (owner, name) in [(call.harry, "myHUD"), (call.manager, "Owner")] {
                prop(a, owner, name, "Core.ObjectProperty", size_of::<*mut UObject>())?
                    .cast::<*mut UObject>()
                    .write_unaligned(ptr::null_mut());
            }
            call.actor_slot.write(ptr::null_mut());
        }
        a.collect_garbage(0, 0, &|_| Ok(()))?;
        call.hud_survived = a.object_at(call.hud_index) == call.hud;
        call.sentinel_collected |= a.object_at(call.sentinel_index).is_null();
        if call.fail_at_comment {
            call.first_released = a.object_at(call.first_index).is_null();
        }
        CALL.with(|state| state.set(Some(call)));
        Err(RuntimeError::new("subtitle height collecting callback failure"))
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
    fn retail_subtitle_receiver_survives_collecting_height_argument_error() {
        assert!(std::env::var_os("HP2_STOCK_HUD").is_none());
        let data =
            std::path::PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("verified retail data"));
        let root =
            std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
                .join(format!("subtitle-receiver-gc-{}", std::process::id()));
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
        // SAFETY: this EngineOwner owns the objects, reflected fields and Level
        // actor allocation. The selected HUD and sentinel are never fixture roots.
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
            let manager_class = load("HGame.CutSceneManager", "Engine.Actor");
            let harry_class = load("HGame.harry", "Engine.Actor");
            let hud_class = load("HGame.HPHud", "Engine.Actor");
            let console_class = load("HGame.HPConsole", "Engine.Console");
            let construct =
                |class| a.construct_object(class, a.transient_package(), 0, 0, ptr::null_mut()).unwrap();
            let manager = construct(manager_class);
            let harry = construct(harry_class);
            let console = construct(console_class);
            // Use the initialized viewport resource owner, not a network Player
            // subclass whose teardown requires an initialized connection driver.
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
            let level = construct(a.native_class("Engine.LevelInfo").unwrap());
            let world = construct(a.native_class("Engine.Level").unwrap());
            let canvas = construct(a.native_class("Engine.Canvas").unwrap());
            let font = construct(a.native_class("Engine.Font").unwrap());
            let set_ref = |owner, name, value| {
                prop(a, owner, name, "Core.ObjectProperty", size_of::<*mut UObject>())
                    .unwrap()
                    .cast::<*mut UObject>()
                    .write_unaligned(value);
            };
            (*level.cast::<ALevelInfo>()).set_b_begun_play(true);
            for actor in [level, manager, harry] {
                (*actor.cast::<AActor>()).x_level = world.cast();
                set_ref(actor, "Level", level);
            }
            let actors = ptr::addr_of_mut!((*world.cast::<ULevel>()).base.actors).cast::<TArrayRaw>();
            array_storage::add(
                Hp2ArraySlots {
                    data: &raw mut (*actors).data,
                    num: &raw mut (*actors).num,
                    max: &raw mut (*actors).max,
                },
                5,
                size_of::<*mut AActor>() as i32,
                ptr::null(),
                array_storage::system_allocator(),
            )
            .unwrap();
            for (index, actor) in [level, manager, harry].into_iter().enumerate() {
                (*actors).data.cast::<*mut AActor>().add(index).write(actor.cast());
            }
            let actor_slot = (*actors).data.cast::<*mut AActor>().add(3);
            actor_slot.write(ptr::null_mut());
            let comment_slot = (*actors).data.cast::<*mut AActor>().add(4);
            comment_slot.write(ptr::null_mut());
            for object in [world, manager, harry, level, canvas, client, player, console] {
                a.add_root(object);
            }
            set_ref(level, "PlayerHarryActor", harry);
            set_ref(harry, "Player", player);
            set_ref(player, "Actor", harry);
            set_ref(player, "Console", console);
            for name in ["LocalBigFont", "LocalMedFont", "LocalSmallFont", "LocalTinyFont"] {
                set_ref(console, name, font);
            }
            for (name, value) in [("SizeX", 640), ("SizeY", 480)] {
                prop(a, canvas, name, "Core.IntProperty", 4).unwrap().cast::<i32>().write_unaligned(value);
            }
            let parent = declared(a, "HGame.CutSceneManager.DrawText").unwrap();
            let query = resolved(a, manager, "GetMaxBorderHeight").unwrap();
            let canonical = declared(a, "HGame.HPHud.DrawCutStyleText").unwrap();
            assert!(!parent.is_null() && !query.is_null() && !canonical.is_null());
            assert_eq!(resolved(a, manager, "DrawText").unwrap(), parent);
            for function in [parent, query, canonical] {
                a.add_root(function.cast());
            }
            let scope =
                a.install_script_scope_observer("subtitle-receiver-gc-body", &[parent], body_scope).unwrap();
            let mut outcomes = Vec::new();
            for (fail_at_comment, modern) in [(false, false), (false, true), (true, false), (true, true)] {
                let first_hud = construct(hud_class);
                let hud = if fail_at_comment { construct(hud_class) } else { first_hud };
                for receiver in [first_hud, hud] {
                    (*receiver.cast::<AActor>()).x_level = world.cast();
                    set_ref(receiver, "Level", level);
                    set_ref(receiver, "Owner", harry);
                    assert_eq!(resolved(a, receiver, "DrawCutStyleText").unwrap(), canonical);
                }
                set_ref(harry, "myHUD", first_hud);
                set_ref(manager, "Owner", first_hud);
                actor_slot.write(first_hud.cast());
                comment_slot.write(if fail_at_comment { hud.cast() } else { ptr::null_mut() });
                for (name, value) in [
                    ("strText", if fail_at_comment { "" } else { "Subtitle receiver witness" }),
                    ("strCutCommentText", if fail_at_comment { "Comment receiver witness" } else { "" }),
                ] {
                    let text = prop(a, manager, name, "Core.StrProperty", size_of::<TArrayRaw>())
                        .unwrap()
                        .cast::<TArrayRaw>();
                    a.assign_fstring(text, &value.chars().map(u32::from).chain([0]).collect::<Vec<_>>())
                        .unwrap();
                }
                assert_eq!(
                    preflight(a, manager, canvas).unwrap(),
                    canonical,
                    "canonical painter and actual player font graph must pass installed preflight"
                );
                let sentinel = construct(a.native_class("Core.Object").unwrap());
                let call = CollectingCall {
                    parent,
                    query,
                    manager,
                    harry,
                    hud,
                    hud_index: (*hud).index,
                    actor_slot: if fail_at_comment { comment_slot } else { actor_slot },
                    first_hud,
                    first_index: (*first_hud).index,
                    first_actor_slot: actor_slot,
                    fail_at_comment,
                    first_survived: false,
                    first_released: false,
                    sentinel_index: (*sentinel).index,
                    body_entries: 0,
                    query_entries: 0,
                    hud_survived: false,
                    sentinel_collected: false,
                };
                CALL.with(|state| state.set(Some(call)));
                let guard = if modern { crate::ui_hud::install(a).unwrap() } else { None };
                assert!(!modern || guard.is_some());
                a.set_vm_observer(Some(collect_at_height));
                let result = ui_vm::invoke_resolved(
                    a,
                    manager,
                    parent,
                    &[("Canvas", V::Obj(canvas))],
                    &[],
                    ptr::null_mut(),
                );
                a.clear_vm_observer(collect_at_height);
                let observed = CALL.with(|state| state.replace(None)).unwrap();
                let error = result.unwrap_err();
                assert!(error.to_string().contains("subtitle height collecting callback failure"), "{error}");
                assert_eq!(
                    observed.body_entries,
                    usize::from(!modern),
                    "body scope, not pre-consumption notification"
                );
                assert_eq!(
                    observed.query_entries,
                    if fail_at_comment { 2 } else { 1 },
                    "each real height query executes once without stock replay"
                );
                assert!(observed.sentinel_collected, "nested garbage collection must reclaim the sentinel");
                assert!(
                    object(a, harry, "myHUD").unwrap().is_null()
                        && object(a, manager, "Owner").unwrap().is_null()
                        && actor_slot.read().is_null()
                        && comment_slot.read().is_null(),
                    "all three callback owner removals survive the error"
                );
                if fail_at_comment {
                    assert!(
                        observed.first_survived && observed.first_released,
                        "old receiver survives its own normal argument callback but releases before the separate late comment receiver; modern={modern}, first_survived={}, first_released={}",
                        observed.first_survived,
                        observed.first_released
                    );
                }
                drop(guard);
                a.collect_garbage(0, 0, &|_| Ok(())).unwrap();
                let released = a.object_at(call.hud_index).is_null();
                outcomes.push((fail_at_comment, modern, observed.hud_survived, released));
            }
            drop(scope);
            assert!(
                outcomes.iter().all(|(_, _, survived, released)| *survived && *released),
                "selected HUD must survive its argument callback and be collectible after unwind; (comment, modern, survived, released)={outcomes:?}"
            );
        }
        owner.shutdown().unwrap();
    }
}
