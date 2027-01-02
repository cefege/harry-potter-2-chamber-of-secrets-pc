//! Spell-page and warning presentation; popup dispatch and lifetime remain script-owned.
use super::{CanvasTarget, f32_of, find_function, int_of, param_object, player_fonts, set_f32};
use crate::{
    stock_graphics_menu::{Weak, boolean, is_a, live, object, prop, read_boolean},
    ui_host::{DrawTarget, HostMetrics, render_commands},
};
use hp2_abi::engine::generated::{TArrayRaw, UFunction, UObject, UProperty};
use hp2_core::{
    ScriptPreCallDecision,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    name_owner::FindName,
};
use hp2_ui::{
    BlendMode, Color, Fit, Font, Node, Rect, Signal, Size, Store, TextureRef, Ui, col, image, label,
};
use std::{cell::RefCell, ptr};

#[derive(Clone, Debug, PartialEq)]
struct Piece {
    texture: TextureRef,
    dest: Rect,
    source: Rect,
}
#[derive(Clone, Debug, PartialEq)]
struct Caption {
    text: String,
    at: (f32, f32),
    size: (f32, f32),
    font: Font,
}
#[derive(Clone, Debug, PartialEq)]
struct Popup {
    size: (i32, i32),
    pieces: Vec<Piece>,
    caption: Option<Caption>,
    color: [u8; 4],
}
struct Retained {
    owner: Weak,
    model: Signal<Popup>,
    ui: Ui,
    metrics: HostMetrics,
}
thread_local! { static VIEWS: RefCell<Vec<Retained>> = const { RefCell::new(Vec::new()) }; }

fn view(model: &Popup) -> Node {
    let color = Color(model.color[0], model.color[1], model.color[2], model.color[3]);
    let mut children = Vec::with_capacity(model.pieces.len() + usize::from(model.caption.is_some()));
    for p in &model.pieces {
        children.push(
            image(p.texture.clone(), Fit::Region(p.source.x, p.source.y, p.source.w, p.source.h))
                .color(color)
                .at(p.dest.x, p.dest.y)
                .width(Size::Px(p.dest.w))
                .height(Size::Px(p.dest.h)),
        );
    }
    if let Some(c) = &model.caption {
        children.push(
            label(&c.text)
                .font(c.font)
                .color(color)
                .at(c.at.0, c.at.1)
                .width(Size::Px(c.size.0))
                .height(Size::Px(c.size.1)),
        );
    }
    col().children(children)
}
struct Target(CanvasTarget);
impl DrawTarget for Target {
    unsafe fn fill(&self, _: CoreAccess<'_>, _: Rect, _: [u8; 4]) -> RuntimeResult<()> {
        Err(RuntimeError::new("Unexpected popup fill"))
    }
    unsafe fn texture_object(&self, a: CoreAccess<'_>, name: &str) -> RuntimeResult<*mut UObject> {
        unsafe { self.0.texture_object(a, name) }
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
        // SAFETY: admitted live Canvas and resources are used synchronously.
        unsafe { self.0.segment(a, texture, dest, src, color, blend) }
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
        // SAFETY: use the actual Canvas text routine, preserving incoming Style and cursor effects.
        unsafe {
            self.0.set_font(a, font)?;
            self.0.set_color(a, color)?;
            self.0.set_pos(a, x, y)?;
            let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
            crate::canvas_owner::draw_text(a, self.0.canvas.cast(), &units, false, 0)
        }
    }
}
unsafe fn paint(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    target: &Target,
    model: Popup,
    metrics: HostMetrics,
) -> RuntimeResult<()> {
    // SAFETY: no retained-state borrow crosses rendering or script/native calls.
    unsafe {
        let mut retained = VIEWS
            .with(|views| {
                let mut views = views.borrow_mut();
                views.retain(|v| v.owner.live(a));
                views.iter().position(|v| v.owner.p == receiver).map(|i| views.swap_remove(i))
            })
            .unwrap_or_else(|| {
                let store = Store::new();
                let signal = store.signal(model.clone());
                let observed = signal.clone();
                Retained {
                    owner: Weak::new(receiver),
                    model: signal,
                    ui: Ui::new(store, move || view(&observed.get()), metrics.clone()),
                    metrics: metrics.clone(),
                }
            });
        // Font/provider-dependent sizes are relearned on every invocation.
        if let Some(c) = &model.caption {
            retained.metrics.learn(&c.text, c.font, c.size);
        }
        retained.ui.resize(model.size.0 as f32, model.size.1 as f32);
        retained.model.set(model);
        retained.ui.relayout();
        let result = render_commands(target, a, &retained.ui.draw(), &retained.metrics);
        if retained.owner.live(a) {
            VIEWS.with(|views| views.borrow_mut().push(retained));
        }
        result
    }
}
unsafe fn color(a: CoreAccess<'_>, canvas: *mut UObject) -> RuntimeResult<[u8; 4]> {
    unsafe { Ok(prop(a, canvas, "DrawColor", "Core.StructProperty", 4)?.cast::<[u8; 4]>().read_unaligned()) }
}
unsafe fn string(a: CoreAccess<'_>, receiver: *mut UObject, name: &str) -> RuntimeResult<String> {
    // SAFETY: reflected FString owns the validated scalar buffer throughout this synchronous read.
    unsafe {
        let s = prop(a, receiver, name, "Core.StrProperty", size_of::<TArrayRaw>())?
            .cast::<TArrayRaw>()
            .read_unaligned();
        if s.num < 0 || s.max < s.num || (s.num > 0 && s.data.is_null()) {
            return Err(RuntimeError::new("Invalid popup string"));
        }
        if s.num == 0 {
            return Ok(String::new());
        }
        let units = std::slice::from_raw_parts(s.data.cast::<u32>(), s.num as usize);
        if units.last() != Some(&0) {
            return Err(RuntimeError::new("Unterminated popup string"));
        }
        units[..units.len() - 1]
            .iter()
            .copied()
            .map(char::from_u32)
            .collect::<Option<_>>()
            .ok_or_else(|| RuntimeError::new("Invalid popup Unicode"))
    }
}
unsafe fn page_pieces(a: CoreAccess<'_>, receiver: *mut UObject) -> RuntimeResult<[*mut UObject; 4]> {
    // SAFETY: validate the complete fixed array before accessing any element.
    unsafe {
        let p = a
            .find_field(
                (*receiver).class.cast(),
                a.intern_str("pagePieces", FindName::Find)?,
                a.native_class("Core.ObjectProperty")?,
            )
            .cast::<UProperty>();
        if p.is_null()
            || (*p).array_dim != 4
            || (*p).element_size as usize != size_of::<*mut UObject>()
            || (*p).offset < 0
        {
            return Err(RuntimeError::new("Invalid spell-page pieces"));
        }
        let size = (*(*receiver).class.cast::<hp2_abi::engine::generated::UClass>()).properties_size;
        let offset = (*p).offset as usize;
        if offset.checked_add(4 * size_of::<*mut UObject>()).is_none_or(|end| end > size as usize) {
            return Err(RuntimeError::new("Spell-page array bounds"));
        }
        Ok(receiver.cast::<u8>().add(offset).cast::<[*mut UObject; 4]>().read_unaligned())
    }
}
fn page_rects(size: (i32, i32), offset: i32, width: i32) -> [(f32, f32); 4] {
    // Retail does integer division before conversion, with fixed 256-pixel piece anchors.
    let x = (size.0 / 2) as f32 - (width / 2) as f32;
    let y = size.1.wrapping_sub(offset) as f32;
    [(x, y), (x + 256., y), (x, y + 256.), (x + 256., y + 256.)]
}
unsafe fn page_preflight(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    canvas: *mut UObject,
) -> RuntimeResult<i32> {
    unsafe {
        let pieces = page_pieces(a, receiver)?;
        if !live(a, pieces[0]) || !live(a, pieces[1]) || pieces.iter().any(|p| !p.is_null() && !live(a, *p)) {
            return Err(RuntimeError::new("Spell-page resource unavailable"));
        }
        int_of(a, canvas, "SizeX")?;
        int_of(a, canvas, "SizeY")?;
        int_of(a, receiver, "yOffset")?;
        for texture in pieces.into_iter().filter(|p| !p.is_null()) {
            int_of(a, texture, "USize")?;
            int_of(a, texture, "VSize")?;
        }
        Ok(int_of(a, pieces[0], "USize")?.wrapping_add(int_of(a, pieces[1], "USize")?))
    }
}
unsafe fn draw_page(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    canvas: *mut UObject,
    width: i32,
) -> RuntimeResult<()> {
    unsafe {
        let target = Target(CanvasTarget { canvas, tile_style: None, fonts: [ptr::null_mut(); 4] });
        for i in 0..4 {
            if !live(a, receiver) || !live(a, canvas) {
                return Err(RuntimeError::new("Spell page destroyed during artwork callback"));
            }
            if i >= 2 && page_pieces(a, receiver)?[i].is_null() {
                continue;
            }
            // Width is a source local; viewport, offset and the next texture are not.
            let size = (int_of(a, canvas, "SizeX")?, int_of(a, canvas, "SizeY")?);
            let at = page_rects(size, int_of(a, receiver, "yOffset")?, width)[i];
            target.0.set_pos(a, at.0, at.1)?;
            let texture = page_pieces(a, receiver)?[i];
            if texture.is_null() {
                continue;
            }
            if !live(a, texture) {
                return Err(RuntimeError::new("Spell-page artwork destroyed"));
            }
            let w = int_of(a, texture, "USize")? as f32;
            let h = int_of(a, texture, "VSize")? as f32;
            let piece = Piece {
                texture: TextureRef(format!("#{}", (*texture).index)),
                dest: Rect::new(at.0, at.1, w, h),
                source: Rect::new(0., 0., w, h),
            };
            paint(
                a,
                receiver,
                &target,
                Popup { size, pieces: vec![piece], caption: None, color: color(a, canvas)? },
                HostMetrics::default(),
            )?;
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Flash {
    show: bool,
    time: f32,
    draw: bool,
    reset: bool,
}
fn flash(show: bool, time: f32) -> Flash {
    // Both retail branches assign TRUE. Do not turn this unusual policy into a toggle.
    let reset = time > if show { 1. } else { 0.5 };
    Flash { show: if reset { true } else { show }, time: if reset { 0. } else { time }, draw: show, reset }
}
struct Warning {
    model: Popup,
    fonts: [*mut UObject; 4],
    background: *mut UObject,
    saved_font: *mut UObject,
    transition: Flash,
}
unsafe fn warning_snapshot(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    canvas: *mut UObject,
) -> RuntimeResult<Warning> {
    unsafe {
        let show = read_boolean(a, receiver, "bShow")?;
        let time = f32_of(a, receiver, "fFlashTime")?;
        let saved_font = object(a, canvas, "Font")?;
        let mut model = Popup {
            size: (int_of(a, canvas, "SizeX")?, int_of(a, canvas, "SizeY")?),
            pieces: Vec::new(),
            caption: None,
            color: color(a, canvas)?,
        };
        let mut fonts = [ptr::null_mut(); 4];
        let mut background = ptr::null_mut();
        if show {
            let harry = object(a, receiver, "PlayerHarry")?;
            if !live(a, harry) {
                return Err(RuntimeError::new("Warning player unavailable"));
            }
            let player = object(a, harry, "Player")?;
            if !live(a, player) {
                return Err(RuntimeError::new("Warning viewport unavailable"));
            }
            let console = object(a, player, "Console")?;
            if !live(a, console) {
                return Err(RuntimeError::new("Warning console unavailable"));
            }
            fonts = player_fonts(a, harry)?;
            if fonts[..3].iter().any(|f| !live(a, *f)) {
                return Err(RuntimeError::new("Warning font unavailable"));
            }
            background = super::find_texture(a, "HGame.Icons.leftPanel")?;
            if !live(a, background) {
                return Err(RuntimeError::new("Warning panel unavailable"));
            }
            prop(a, background, "Alpha", "Core.FloatProperty", 4)?;
            read_boolean(a, background, "bTransparent")?;
            model.caption = Some(Caption {
                text: string(a, receiver, "DisplayText")?,
                at: (0., 16.),
                size: (0., 0.),
                font: Font::Slot(0),
            });
        }
        Ok(Warning { model, fonts, background, saved_font, transition: flash(show, time) })
    }
}
unsafe fn draw_warning(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    canvas: *mut UObject,
    mut warning: Warning,
) -> RuntimeResult<()> {
    // SAFETY: complete branch preflight preceded these inseparable presentation assignments.
    unsafe {
        let mut saved_font = warning.saved_font;
        let saved_font_slot = &raw mut saved_font;
        a.with_script_roots(
            &[hp2_core::script_runtime::ScriptRootRegion::Object { slot: saved_font_slot }],
            || {
                if warning.transition.reset {
                    boolean(a, receiver, "bShow", warning.transition.show)?;
                    set_f32(a, receiver, "fFlashTime", warning.transition.time)?;
                }
                if warning.transition.draw {
                    set_f32(a, warning.background, "Alpha", 0.5)?;
                    boolean(a, warning.background, "bTransparent", true)?;
                    let target = Target(CanvasTarget { canvas, tile_style: None, fonts: warning.fonts });
                    let caption = warning.model.caption.as_mut().expect("visible warning has caption");
                    for slot in 0..3 {
                        caption.font = Font::Slot(slot);
                        caption.size = target.0.text_size(a, &caption.text, caption.font)?;
                        if caption.size.0 <= warning.model.size.0.wrapping_sub(32) as f32 {
                            break;
                        }
                    }
                    let x = (warning.model.size.0 / 2) as f32 - caption.size.0 / 2.;
                    caption.at = (x, 16.);
                    warning.model.pieces.push(Piece {
                        texture: TextureRef(format!("#{}", (*warning.background).index)),
                        dest: Rect::new(x - 8., 8., caption.size.0 + 16., caption.size.1 + 16.),
                        source: Rect::new(0., 0., 1., 1.),
                    });
                    let metrics = HostMetrics::default();
                    metrics.learn(&caption.text, caption.font, caption.size);
                    paint(a, receiver, &target, warning.model, metrics)?;
                }
                prop(a, canvas, "Font", "Core.ObjectProperty", size_of::<*mut UObject>())?
                    .cast::<*mut UObject>()
                    .write_unaligned(saved_font);
                Ok(())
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
    if !live(a, receiver) {
        return Ok(ScriptPreCallDecision::Continue);
    }
    // SAFETY: Core supplies live invocation metadata; unsupported routes remain script-owned before effects.
    unsafe {
        let Some(canvas) = param_object(a, function, params, size, "Canvas") else {
            return Ok(ScriptPreCallDecision::Continue);
        };
        if !live(a, canvas) {
            return Ok(ScriptPreCallDecision::Continue);
        }
        let draw = a.find_object_function_by_name(receiver, a.intern_str("Draw", FindName::Find)?, false)?;
        if draw != function {
            return Ok(ScriptPreCallDecision::Continue);
        }
        let page = find_function(a, "HGame.baseSpellPage", "Core.Class", "Draw")?;
        let warning = find_function(a, "HGame.baseWarning", "Core.Class", "Draw")?;
        let canvas_ready = (|| -> RuntimeResult<()> {
            if !is_a(a, canvas, a.native_class("Engine.Canvas")?) {
                return Err(RuntimeError::new("Popup Canvas unsupported"));
            }
            for name in ["CurX", "CurY", "CurYL"] {
                f32_of(a, canvas, name)?;
            }
            prop(a, canvas, "Style", "Core.ByteProperty", 1)?;
            object(a, canvas, "Font")?;
            color(a, canvas)?;
            Ok(())
        })();
        if let Err(error) = canvas_ready {
            super::warn(a, &error);
            return Ok(ScriptPreCallDecision::Continue);
        }
        if function == page {
            let prepared = page_preflight(a, receiver, canvas);
            let width = match prepared {
                Ok(v) => v,
                Err(e) => {
                    super::warn(a, &e);
                    return Ok(ScriptPreCallDecision::Continue);
                }
            };
            draw_page(a, receiver, canvas, width)?;
        } else if function == warning {
            let prepared = warning_snapshot(a, receiver, canvas);
            let prepared = match prepared {
                Ok(v) => v,
                Err(e) => {
                    super::warn(a, &e);
                    return Ok(ScriptPreCallDecision::Continue);
                }
            };
            draw_warning(a, receiver, canvas, prepared)?;
        } else {
            return Ok(ScriptPreCallDecision::Continue);
        }
        Ok(ScriptPreCallDecision::Consume)
    }
}
pub(super) unsafe fn install(a: CoreAccess<'_>) -> RuntimeResult<Option<impl Drop + '_>> {
    // SAFETY: the guard retains canonical metadata and is installed only by ui_hud.
    unsafe {
        if !super::enabled() {
            return Ok(None);
        }
        let mut functions = Vec::with_capacity(2);
        for class in ["HGame.baseSpellPage", "HGame.baseWarning"] {
            let f = find_function(a, class, "Core.Class", "Draw")?;
            if !f.is_null() {
                functions.push(f);
            }
        }
        if functions.is_empty() {
            return Ok(None);
        }
        Ok(Some(a.install_script_pre_observer("ui-popups", &functions, callback)?))
    }
}
#[cfg(test)]
pub(super) fn assert_view() {
    assert_eq!(page_rects((801, 601), 301, 511), [(145., 300.), (401., 300.), (145., 556.), (401., 556.)]);
    assert_eq!(flash(false, 0.5), Flash { show: false, time: 0.5, draw: false, reset: false });
    assert_eq!(flash(false, 0.5001), Flash { show: true, time: 0., draw: false, reset: true });
    assert_eq!(flash(true, 1.0001), Flash { show: true, time: 0., draw: true, reset: true });
    assert_eq!(flash(true, 1.), Flash { show: true, time: 1., draw: true, reset: false });
    let transition = flash(false, 0.5001);
    assert!(!transition.draw, "the visibility assignment must not paint in its own branch");
    assert!(flash(transition.show, transition.time).draw, "the next invocation observes the assignment");
    let model = Popup {
        size: (800, 600),
        pieces: vec![Piece {
            texture: TextureRef("panel".into()),
            dest: Rect::new(20., 8., 100., 30.),
            source: Rect::new(0., 0., 1., 1.),
        }],
        caption: None,
        color: [3, 7, 11, 13],
    };
    let mut ui = Ui::new(Store::new(), move || view(&model), HostMetrics::default());
    ui.resize(800., 600.);
    ui.relayout();
    assert!(
        ui.draw().iter().any(|cmd| matches!(cmd, hp2_ui::DrawCmd::Image { color: Color(3, 7, 11, 13), .. })),
        "panel preserves incoming tint"
    );
    for indices in [[0, 1, 2, 3].as_slice(), [0, 1, 3].as_slice(), [0, 1, 2].as_slice()] {
        let positions = page_rects((800, 600), 300, 512);
        let pieces = indices
            .iter()
            .map(|&i| Piece {
                texture: TextureRef(format!("page{i}")),
                dest: Rect::new(positions[i].0, positions[i].1, 80., 40.),
                source: Rect::new(0., 0., 80., 40.),
            })
            .collect();
        let page = Popup { size: (800, 600), pieces, caption: None, color: [255; 4] };
        let mut ui = Ui::new(Store::new(), move || view(&page), HostMetrics::default());
        ui.resize(800., 600.);
        ui.relayout();
        let actual: Vec<_> = ui
            .draw()
            .into_iter()
            .filter_map(|cmd| match cmd {
                hp2_ui::DrawCmd::Image { texture, rect, .. } => {
                    Some((texture.0, rect.x, rect.y, rect.w, rect.h))
                }
                _ => None,
            })
            .collect();
        let expected: Vec<_> =
            indices.iter().map(|&i| (format!("page{i}"), positions[i].0, positions[i].1, 80., 40.)).collect();
        assert_eq!(actual, expected, "optional page pieces must retain their own position and paint order");
    }
}

#[cfg(all(test, feature = "compiled-script-catalog"))]
mod popup_lesson_gc_witness {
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
    #[cfg(feature = "renderer-wgpu")]
    use std::io::{BufWriter, Write};
    use std::{cell::Cell, fs, path::Path};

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
        font_index: i32,
        sentinel_index: i32,
        body_entries: usize,
        render_entries: usize,
        query_entries: usize,
        drawing_font_installed: bool,
        font_survived: bool,
        sentinel_collected: bool,
        fail_query: bool,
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
        // The actual drawing path has already replaced the only reflected
        // owner of the saved font. Do not remove the distinct drawing font.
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
        CALL.with(|state| state.set(Some(call)));
        if call.fail_query {
            Err(RuntimeError::new("popup/lesson saved-font collecting status query failure"))
        } else {
            Ok(())
        }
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

    fn witness(lesson: bool, gpu: bool) {
        assert!(std::env::var_os("HP2_STOCK_HUD").is_none());
        let data =
            std::path::PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("verified retail data"));
        let root = std::path::PathBuf::from(
            std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"),
        )
        .join(format!(
            "popup-lesson-canvas-font-{}-{lesson}-{}",
            if gpu { "gpu" } else { "gc" },
            std::process::id()
        ));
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
        let wide = |s: &str| s.chars().map(u32::from).collect::<Vec<_>>();
        a.config_set_units(&wide("Display"), &wide("NativeText"), &wide("False")).unwrap();
        let mut outcomes = Vec::new();
        #[cfg(feature = "renderer-wgpu")]
        let mut images = Vec::new();
        assert!(!gpu || cfg!(feature = "renderer-wgpu"));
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
            let parent_class_name = if lesson { "HGame.SpellLessonTrigger" } else { "HGame.baseWarning" };
            let parent_name = if lesson { "DrawRoundText" } else { "Draw" };
            let hud_class = load(parent_class_name, "Engine.Actor");
            let ceremony_class = load("HGame.CeremonySTextures", "Engine.Actor");
            let harry_class = load("HGame.harry", "Engine.Actor");
            let manager_class = load("HGame.StatusManager", "Engine.Actor");
            let group_class = load("HGame.StatusGroupHousePoints", "Engine.Actor");
            let item_classes = [
                "HGame.StatusItemGryffindorPts",
                "HGame.StatusItemSlytherinPts",
                "HGame.StatusItemHufflepuffPts",
                "HGame.StatusItemRavenclawPts",
            ]
            .map(|name| load(name, "Engine.Actor"));
            let console_class = load("HGame.HPConsole", "Engine.Console");
            let construct =
                |class| a.construct_object(class, a.transient_package(), 0, 0, ptr::null_mut()).unwrap();
            let hud = construct(hud_class);
            let ceremony = construct(ceremony_class);
            let harry = construct(harry_class);
            let manager = construct(manager_class);
            let group = construct(group_class);
            let items = if gpu { item_classes.map(&construct) } else { [ptr::null_mut(); 4] };
            let level = construct(a.native_class("Engine.LevelInfo").unwrap());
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
                    if gpu {
                        hp2_core::lit!("HGame.HugeInkFont")
                    } else {
                        hp2_core::lit!("HGame.BigInkFont")
                    },
                    0,
                )
                .unwrap();
            assert!(!font.is_null(), "retail bitmap font must load");
            assert!(
                !ptr::addr_of!((*texture.cast::<UScriptedTexture>()).palette_map).read_unaligned().is_null()
            );
            // Only the outer glyph page is replaced below. The actual ceremony
            // must read its normal BigInkFont page, not recursively lock the
            // ScriptedTexture that it is currently painting.
            let score_font = if gpu {
                a.static_load_object(
                    a.native_class("Engine.Font").unwrap(),
                    ptr::null_mut(),
                    hp2_core::lit!("HGame.BigInkFont"),
                    0,
                )
                .unwrap()
            } else {
                font
            };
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
            (*level.cast::<ALevelInfo>()).set_b_begun_play(true);
            let actors = ptr::addr_of_mut!((*world.cast::<ULevel>()).base.actors).cast::<TArrayRaw>();
            let actor_list =
                [level, hud, ceremony, harry, manager, group, items[0], items[1], items[2], items[3]];
            let actor_list = &actor_list[..if gpu { 10 } else { 6 }];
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
            for (index, &actor) in actor_list.iter().enumerate() {
                (*actors).data.cast::<*mut AActor>().add(index).write(actor.cast());
                (*actor.cast::<AActor>()).x_level = world.cast();
                set_object(actor, "Level", level);
            }
            if gpu {
                // CreateStartupItems normally establishes this concrete house
                // list before a ceremony score texture is first painted.
                set_object(group, "siList", items[0]);
                for item in items {
                    set_object(item, "sgParent", group);
                }
                for pair in items.windows(2) {
                    set_object(pair[0], "siNext", pair[1]);
                }
            }
            for (owner, name, value) in [
                (hud, "PlayerHarry", harry),
                (level, "PlayerHarryActor", harry),
                (harry, "Player", player),
                (player, "Actor", harry),
                (player, "Console", console),
                (harry, "managerStatus", manager),
                (manager, "PlayerHarry", harry),
                (manager, "sgList", group),
                (group, "smParent", manager),
                (ceremony, "stexGryffindor", texture),
                (texture, "NotifyActor", ceremony),
            ] {
                set_object(owner, name, value);
            }
            for name in ["LocalBigFont", "LocalMedFont", "LocalSmallFont", "LocalTinyFont"] {
                set_object(console, name, font);
            }
            set_object(console, "IntMedFont", score_font);
            let text_property = if lesson { "strCurrRound" } else { "DisplayText" };
            let text_slot = prop(a, hud, text_property, "Core.StrProperty", size_of::<TArrayRaw>())
                .unwrap()
                .cast::<TArrayRaw>();
            a.assign_fstring(text_slot, &[u32::from(b'A'), 0]).unwrap();
            if !lesson {
                boolean(a, hud, "bShow", true).unwrap();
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
            frame.fx2 = 320.;
            frame.fy2 = 240.;
            if gpu {
                frame.effective_fov_angle =
                    (*harry.cast::<hp2_abi::engine::generated::APlayerPawn>()).base.fov_angle;
                frame.coords.x_axis.x = 1.;
                frame.coords.y_axis.y = 1.;
                frame.coords.z_axis.z = 1.;
                frame.uncoords = frame.coords;
            }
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
            (*cv).org_x = if gpu { 0. } else { -4096. };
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
            let mut glyph = u32::from(b'A');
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
                assert!(index >= 0 && index < pairs.num, "retail A glyph must be mapped");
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
                "retail A glyph needs concrete metrics fitting the fixture"
            );
            let original_texture = ptr::addr_of!((*page).texture).read_unaligned().cast::<UObject>();
            assert!(!original_texture.is_null());
            for object in [world, canvas, client, player, console, device, font, texture, original_texture] {
                a.add_root(object);
            }
            if !original_notify.is_null() {
                a.add_root(original_notify);
            }
            ptr::addr_of_mut!((*page).texture).write_unaligned(texture.cast());
            let parent = find_function(a, parent_class_name, "Core.Class", parent_name).unwrap();
            let render = find_function(a, "HGame.CeremonySTextures", "Core.Class", "RenderTexture").unwrap();
            let query = crate::ui_console_views::resolved(a, manager, "GetStatusGroup").unwrap();
            assert!(!parent.is_null() && !render.is_null() && !query.is_null());
            assert_eq!(crate::ui_console_views::resolved(a, hud, parent_name).unwrap(), parent);
            for function in [parent, render, query] {
                a.add_root(function.cast());
            }
            let scope = a
                .install_script_scope_observer("popup-lesson-canvas-font-gc", &[parent], body_scope)
                .unwrap();
            for modern in [false, true] {
                if gpu {
                    crate::canvas_owner::update(a, cv, &raw mut frame).unwrap();
                }
                let saved_font = construct(a.native_class("Engine.Font").unwrap());
                let sentinel = construct(a.native_class("Core.Object").unwrap());
                set_object(canvas, "Font", saved_font);
                ptr::addr_of_mut!((*texture.cast::<UScriptedTexture>()).base.base.__last_update_time)
                    .write_unaligned(0i64.to_ne_bytes());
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
                    font_index: (*saved_font).index,
                    sentinel_index: (*sentinel).index,
                    body_entries: 0,
                    render_entries: 0,
                    query_entries: 0,
                    drawing_font_installed: false,
                    font_survived: false,
                    sentinel_collected: false,
                    fail_query: !gpu,
                };
                CALL.with(|state| state.set(Some(call)));
                let before =
                    crate::render_device_owner::draw_stats(device.cast::<UWgpuRenderDevice>()).unwrap();
                a.set_vm_observer(Some(collect_at_query));
                let invoke = || {
                    crate::ui_vm::invoke_resolved(
                        a,
                        hud,
                        parent,
                        &[("Canvas", crate::ui_vm::V::Obj(canvas))],
                        &[],
                        ptr::null_mut(),
                    )
                };
                let paint = || {
                    if lesson {
                        let guard =
                            if modern { super::super::spell_lesson::install(a).unwrap() } else { None };
                        assert!(!modern || guard.is_some());
                        invoke().map(|_| ())
                    } else {
                        let guard = if modern { install(a).unwrap() } else { None };
                        assert!(!modern || guard.is_some());
                        invoke().map(|_| ())
                    }
                };
                #[cfg(feature = "renderer-wgpu")]
                let result = if gpu {
                    crate::render_device_owner::contract_offscreen_frame(a, device.cast(), 640, 480, || {
                        crate::render_device_owner::set_scene_node(a, device.cast(), &raw mut frame)?;
                        paint()
                    })
                    .map(|pixels| {
                        let mut ppm = BufWriter::new(
                            fs::File::create(root.join(format!("paint-{modern}.ppm"))).unwrap(),
                        );
                        ppm.write_all(b"P6\n640 480\n255\n").unwrap();
                        for pixel in pixels.as_chunks::<4>().0 {
                            ppm.write_all(&pixel[..3]).unwrap();
                        }
                        ppm.flush().unwrap();
                        images.push(pixels);
                    })
                } else {
                    paint()
                };
                #[cfg(not(feature = "renderer-wgpu"))]
                let result = paint();
                a.clear_vm_observer(collect_at_query);
                let observed = CALL.with(|state| state.replace(None)).unwrap();
                if gpu {
                    let depth = ptr::addr_of!((*cv).z).read_unaligned();
                    let style = ptr::addr_of!((*cv).style).read_unaligned();
                    let fov = frame.effective_fov_angle;
                    let stats =
                        crate::render_device_owner::draw_stats(device.cast::<UWgpuRenderDevice>()).unwrap();
                    fs::write(root.join(format!("callback-{modern}.txt")), format!(
                        "modern={modern}\nresult_ok={}\nparent_bodies={}\nrender_entries={}\nquery_entries={}\ndrawing_font_installed={}\nfont_survived={}\nsentinel_collected={}\nCanvas_Z={depth}\nCanvas_Style={style}\neffective_fov={fov}\ndraw_stats={stats:?}\n",
                        result.is_ok(), observed.body_entries, observed.render_entries, observed.query_entries,
                        observed.drawing_font_installed, observed.font_survived, observed.sentinel_collected,
                    )).unwrap();
                }
                if gpu {
                    result.expect("the actual collecting text paint must complete");
                    let after =
                        crate::render_device_owner::draw_stats(device.cast::<UWgpuRenderDevice>()).unwrap();
                    assert!(
                        after.set_scene_node > before.set_scene_node
                            && after.draw_tile - before.draw_tile >= if lesson { 1 } else { 2 },
                        "the actual driver must draw the glyph and, for a warning, its background"
                    );
                } else {
                    result.expect_err("the inner script query must unwind the bitmap draw");
                }
                assert_eq!(observed.body_entries, usize::from(!modern), "stock body without replay");
                assert!(
                    observed.render_entries >= 1 && observed.query_entries >= 1,
                    "real nested ceremony and manager query must run"
                );
                if !gpu {
                    assert_eq!((observed.render_entries, observed.query_entries), (1, 1));
                }
                assert!(
                    observed.drawing_font_installed,
                    "Canvas.Font changed to the separate retail font before GC"
                );
                assert!(observed.sentinel_collected, "nested GC must collect the unrooted sentinel");
                if !gpu {
                    assert_eq!(
                        crate::render_device_owner::draw_stats(device.cast::<UWgpuRenderDevice>()).unwrap(),
                        before,
                        "offscreen glyph must not reach the uninitialized GPU"
                    );
                } else {
                    assert_eq!(
                        object(a, canvas, "Font").unwrap(),
                        saved_font,
                        "successful stock and native paints restore the incoming font"
                    );
                }
                assert_eq!(object(a, texture, "NotifyActor").unwrap(), ceremony);
                assert_eq!(object(a, ceremony, "stexGryffindor").unwrap(), texture);
                if !modern && !gpu {
                    assert_eq!(
                        object(a, canvas, "Font").unwrap(),
                        font,
                        "stock error unwinds before restoring the font assignment"
                    );
                }
                // Clear Canvas.Font before testing release after unwind.
                set_object(canvas, "Font", ptr::null_mut());
                a.collect_garbage(0, 0, &|_| Ok(())).unwrap();
                outcomes.push((modern, observed.font_survived, a.object_at(call.font_index).is_null()));
            }
            #[cfg(feature = "renderer-wgpu")]
            if gpu {
                assert!(
                    images[0]
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|pixel| pixel[..3].iter().any(|&channel| channel != 0)),
                    "the completed stock bitmap text must produce visible foreground pixels"
                );
                let changed = images[0]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(images[1].as_chunks::<4>().0)
                    .filter(|(a, b)| a != b)
                    .count();
                assert_eq!(changed, 0, "completed native bitmap pixels must match the stock producer");
            }
            drop(scope);
            ptr::addr_of_mut!((*page).texture).write_unaligned(original_texture.cast());
            set_object(texture, "NotifyActor", original_notify);
            ptr::addr_of_mut!((*texture.cast::<UScriptedTexture>()).base.base.__last_update_time)
                .write_unaligned(original_time);
            ptr::addr_of_mut!((*cv).frame).write_unaligned(ptr::null_mut());
            ptr::addr_of_mut!((*viewport).ren_dev).write_unaligned(ptr::null_mut());
            ptr::addr_of_mut!((*device.cast::<URenderDevice>()).viewport).write_unaligned(ptr::null_mut());
        }
        owner.shutdown().unwrap();
        assert!(
            outcomes.iter().all(|(_, survived, released)| *survived && *released),
            "saved Canvas.Font must survive its caller and release after unwind; (modern, survived, released)={outcomes:?}"
        );
    }
    #[test]
    #[ignore = "requires verified retail data and HP2_ARTIFACT_DIR"]
    fn retail_warning_saved_canvas_font_survives_indirect_scripted_texture_gc() {
        witness(false, false);
    }

    #[test]
    #[ignore = "requires verified retail data and HP2_ARTIFACT_DIR"]
    fn retail_lesson_saved_canvas_font_survives_indirect_scripted_texture_gc() {
        witness(true, false);
    }

    #[cfg(feature = "renderer-wgpu")]
    #[test]
    #[ignore = "requires real GPU, verified retail data and HP2_ARTIFACT_DIR"]
    fn retail_warning_collecting_bitmap_paint_completes_on_gpu() {
        witness(false, true);
    }

    #[cfg(feature = "renderer-wgpu")]
    #[test]
    #[ignore = "requires real GPU, verified retail data and HP2_ARTIFACT_DIR"]
    fn retail_lesson_collecting_bitmap_paint_completes_on_gpu() {
        witness(true, true);
    }
}
