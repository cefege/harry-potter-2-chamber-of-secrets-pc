//! The in-game HUD drawn with `hp2-ui`, starting with the cutscene letterbox and subtitles.
//!
//! The HUD scripts keep their state machines (when a cutscene starts, what is said, when it
//! ends); only their drawing is taken over by script pre-call hooks:
//! * `CutSceneManager.DrawBorder`: the letterbox;
//! * `HPHud.DrawCutStyleText`: every cutscene subtitle and folio card description, with real word
//!   wrapping, centred lines and a drop shadow (the stock code guessed line counts with a fixed
//!   "+90" fudge factor and could overflow the border);
//! * `CutSceneManager.SlideIn/SlideOut.SetCurrBorderHeight`: the border used to slide 1/25 of its
//!   height per *rendered frame* (0.17 s at 144 fps, 0.8 s at 30 fps); it now slides at the
//!   30-fps speed whatever the frame rate.
//!
//! * `StatusItem.DrawItem` / `DrawCount`: every status counter (beans, potions, keys, cards...)
//!   that does not draw itself; counts get a contrasting shadow.
//!
//! `HP2_STOCK_HUD=1` restores the stock drawing.
use std::{cell::RefCell, collections::HashMap, ffi::c_void, ptr};

use hp2_abi::engine::generated::{UFunction, UObject};
use hp2_core::{
    ScriptPreCallDecision,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    name_owner::FindName,
};
use hp2_ui::{BlendMode, Color, Font, Rect, Size, Store, TextAlign, Ui, col, label};

#[path = "ui_spell_selector.rs"]
mod spell_selector;

#[path = "ui_countdown.rs"]
mod countdown;
#[path = "ui_magic_strength.rs"]
mod magic_strength;

#[path = "ui_challenge_score.rs"]
mod challenge_score;
#[path = "ui_cutscene.rs"]
mod cutscene;
#[path = "ui_enemy_health.rs"]
mod enemy_health;
#[path = "ui_pickups.rs"]
mod pickups;
#[path = "ui_player_health.rs"]
mod player_health;
#[path = "ui_popups.rs"]
mod popups;
#[path = "ui_quidditch_bar.rs"]
mod quidditch_bar;
#[path = "ui_quidditch_score.rs"]
mod quidditch_score;
#[path = "ui_spell_lesson.rs"]
mod spell_lesson;
#[path = "ui_status_groups.rs"]
mod status_groups;
#[path = "ui_vendor.rs"]
mod vendor;

pub(crate) unsafe fn install_cutscene_trace(a: CoreAccess<'_>) -> RuntimeResult<Option<impl Drop + '_>> {
    unsafe { cutscene::install_trace(a) }
}
#[path = "ui_ceremony.rs"]
mod ceremony;
#[path = "ui_extra_hud.rs"]
mod extra_hud;
#[path = "ui_muggle_meter.rs"]
mod muggle_meter;
#[path = "ui_weapon_overlay.rs"]
mod weapon_overlay;

use crate::{
    stock_graphics_menu::{field, live, object, prop, read_boolean},
    ui_host::{DrawTarget, HostMetrics, find_texture, name_of, render_commands},
};

/// Stock border slide: 25 steps at the 30 fps the game was tuned for.
const SLIDE_SECONDS: f32 = 25. / 30.;
const SUBTITLE_SHADOW: Color = Color(0, 0, 0, 255);

fn enabled() -> bool {
    std::env::var_os("HP2_STOCK_HUD").is_none()
}

fn draw_cinematic_border(enabled: bool, draw: impl FnOnce() -> RuntimeResult<()>) -> RuntimeResult<()> {
    if enabled { draw() } else { Ok(()) }
}

struct HudGuards<A, B> {
    _pre: A,
    _components: B,
}
impl<A, B> Drop for HudGuards<A, B> {
    fn drop(&mut self) {}
}

fn warn(a: CoreAccess<'_>, error: &impl std::fmt::Display) {
    if let Ok(category) = a.intern_str("Warning", FindName::Add) {
        let _ =
            a.emit_log(category, &format!("Rust HUD: {error}").chars().map(u32::from).collect::<Vec<_>>());
    }
}

unsafe fn f32_of(a: CoreAccess<'_>, o: *mut UObject, name: &str) -> RuntimeResult<f32> {
    Ok(unsafe { prop(a, o, name, "Core.FloatProperty", 4)?.cast::<f32>().read_unaligned() })
}
unsafe fn set_f32(a: CoreAccess<'_>, o: *mut UObject, name: &str, value: f32) -> RuntimeResult<()> {
    unsafe { prop(a, o, name, "Core.FloatProperty", 4)?.cast::<f32>().write_unaligned(value) };
    Ok(())
}
unsafe fn int_of(a: CoreAccess<'_>, o: *mut UObject, name: &str) -> RuntimeResult<i32> {
    Ok(unsafe { prop(a, o, name, "Core.IntProperty", 4)?.cast::<i32>().read_unaligned() })
}

/// A HUD canvas: draws in pixels with the canvas' own natives.
struct CanvasTarget {
    canvas: *mut UObject,
    /// Render style for tiles; `None` keeps the canvas' current style (as `DrawIcon` does).
    tile_style: Option<u8>,
    /// Font slots: 0 big, 1 medium, 2 small, 3 tiny (the console's localized fonts).
    fonts: [*mut UObject; 4],
}

impl CanvasTarget {
    unsafe fn set_pos(&self, a: CoreAccess<'_>, x: f32, y: f32) -> RuntimeResult<()> {
        unsafe {
            set_f32(a, self.canvas, "CurX", x)?;
            set_f32(a, self.canvas, "CurY", y)?;
        }
        Ok(())
    }
    unsafe fn set_color(&self, a: CoreAccess<'_>, color: [u8; 4]) -> RuntimeResult<()> {
        unsafe {
            prop(a, self.canvas, "DrawColor", "Core.StructProperty", 4)?
                .cast::<[u8; 4]>()
                .write_unaligned(color)
        };
        Ok(())
    }
    unsafe fn set_font(&self, a: CoreAccess<'_>, font: Font) -> RuntimeResult<()> {
        let slot = match font {
            Font::Slot(n) => usize::from(n).min(3),
            Font::Bold | Font::Heading => 0,
            Font::Normal => 1,
        };
        unsafe {
            prop(a, self.canvas, "Font", "Core.ObjectProperty", size_of::<*mut UObject>())?
                .cast::<*mut UObject>()
                .write_unaligned(self.fonts[slot])
        };
        Ok(())
    }
    unsafe fn text_size(&self, a: CoreAccess<'_>, text: &str, font: Font) -> RuntimeResult<(f32, f32)> {
        unsafe { self.set_font(a, font)? };
        // Canvas natives read their arguments from script bytecode, so call their Rust bodies directly.
        let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
        let size = unsafe { crate::canvas_owner::native_text_size(a, self.canvas.cast(), &units)? };
        Ok(size.map_or((0., 0.), |(w, h)| (w as f32, h as f32)))
    }
    /// `ERenderStyle`: 1 normal, 2 masked (what the stock HUD text uses).
    unsafe fn set_style(&self, a: CoreAccess<'_>, style: u8) -> RuntimeResult<()> {
        unsafe { prop(a, self.canvas, "Style", "Core.ByteProperty", 1)?.write(style) };
        Ok(())
    }
    unsafe fn tile(&self, a: CoreAccess<'_>, tex: *mut UObject, dest: Rect, src: Rect) -> RuntimeResult<()> {
        unsafe {
            if let Some(style) = self.tile_style {
                self.set_style(a, style)?;
            }
            self.set_pos(a, dest.x, dest.y)?;
            crate::canvas_owner::native_draw_tile(
                a,
                self.canvas.cast(),
                tex.cast(),
                dest.w,
                dest.h,
                src.x,
                src.y,
                src.w,
                src.h,
            )?;
        }
        Ok(())
    }
}

impl DrawTarget for CanvasTarget {
    unsafe fn fill(&self, a: CoreAccess<'_>, rect: Rect, color: [u8; 4]) -> RuntimeResult<()> {
        let white = unsafe { find_texture(a, "UWindow.WhiteTexture")? };
        unsafe {
            self.set_color(a, color)?;
            self.tile(a, white, rect, Rect::new(0., 0., 1., 1.))
        }
    }
    unsafe fn texture_object(&self, a: CoreAccess<'_>, name: &str) -> RuntimeResult<*mut UObject> {
        if let Some(index) = name.strip_prefix('#').and_then(|i| i.parse::<i32>().ok()) {
            let object = a.object_at(index).cast::<UObject>();
            return if object.is_null() { Err(RuntimeError::new("HUD texture is gone")) } else { Ok(object) };
        }
        unsafe { find_texture(a, name) }
    }
    unsafe fn segment(
        &self,
        a: CoreAccess<'_>,
        tex: *mut UObject,
        dest: Rect,
        src: Rect,
        color: [u8; 4],
        blend: BlendMode,
    ) -> RuntimeResult<()> {
        unsafe {
            self.set_color(a, color)?;
            if let Some(style) = crate::ui_host::canvas_blend(blend) {
                self.set_style(a, style)?;
                self.set_pos(a, dest.x, dest.y)?;
                crate::canvas_owner::native_draw_tile(
                    a,
                    self.canvas.cast(),
                    tex.cast(),
                    dest.w,
                    dest.h,
                    src.x,
                    src.y,
                    src.w,
                    src.h,
                )
            } else {
                self.tile(a, tex, dest, src)
            }
        }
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
        unsafe {
            self.set_font(a, font)?;
            self.set_color(a, color)?;
            self.set_style(a, 2)?;
            self.set_pos(a, x, y)?;
            let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
            crate::canvas_owner::draw_text(a, self.canvas.cast(), &units, false, 0)?;
        }
        Ok(())
    }
}

/// Saves the canvas state the stock HUD code expects to find unchanged, and restores it.
struct CanvasState {
    canvas: *mut UObject,
    font: *mut UObject,
    color: [u8; 4],
    style: u8,
    pos: (f32, f32),
    line_height: f32,
}

impl CanvasState {
    unsafe fn save(a: CoreAccess<'_>, canvas: *mut UObject) -> RuntimeResult<Self> {
        unsafe {
            Ok(Self {
                canvas,
                font: object(a, canvas, "Font")?,
                color: prop(a, canvas, "DrawColor", "Core.StructProperty", 4)?
                    .cast::<[u8; 4]>()
                    .read_unaligned(),
                style: prop(a, canvas, "Style", "Core.ByteProperty", 1)?.read(),
                pos: (f32_of(a, canvas, "CurX")?, f32_of(a, canvas, "CurY")?),
                line_height: f32_of(a, canvas, "CurYL")?,
            })
        }
    }
    unsafe fn restore(&self, a: CoreAccess<'_>) -> RuntimeResult<()> {
        unsafe {
            prop(a, self.canvas, "Font", "Core.ObjectProperty", size_of::<*mut UObject>())?
                .cast::<*mut UObject>()
                .write_unaligned(self.font);
            prop(a, self.canvas, "DrawColor", "Core.StructProperty", 4)?
                .cast::<[u8; 4]>()
                .write_unaligned(self.color);
            prop(a, self.canvas, "Style", "Core.ByteProperty", 1)?.write(self.style);
            set_f32(a, self.canvas, "CurX", self.pos.0)?;
            set_f32(a, self.canvas, "CurY", self.pos.1)?;
            set_f32(a, self.canvas, "CurYL", self.line_height)?;
        }
        Ok(())
    }
}

/// Splits `text` into lines no wider than `width`. Words wider than a line stay on their own line.
fn wrap(text: &str, width: f32, measure: &mut dyn FnMut(&str) -> f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
            if !line.is_empty() && measure(&candidate) > width {
                lines.push(std::mem::replace(&mut line, word.to_owned()));
            } else {
                line = candidate;
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
    }
    lines
}

thread_local! {
    static METRICS: HostMetrics = HostMetrics::default();
    /// Last game time each manager's border slide was advanced at.
    static SLIDE_CLOCK: RefCell<HashMap<i32, f32>> = RefCell::new(HashMap::new());
}

unsafe fn player_fonts(a: CoreAccess<'_>, pawn: *mut UObject) -> RuntimeResult<[*mut UObject; 4]> {
    if !live(a, pawn) {
        return Err(RuntimeError::new("HUD owner unavailable"));
    }
    let player = unsafe { object(a, pawn, "Player")? };
    let console = unsafe { object(a, player, "Console")? };
    if !live(a, console) {
        return Err(RuntimeError::new("HUD console unavailable"));
    }
    let font = |name: &str| unsafe { object(a, console, name) };
    Ok([font("LocalBigFont")?, font("LocalMedFont")?, font("LocalSmallFont")?, font("LocalTinyFont")?])
}

/// Completion-owned toast; it never takes input or changes the world's pause state.
pub(crate) unsafe fn draw_save_notification(a: CoreAccess<'_>, canvas: *mut UObject) -> RuntimeResult<()> {
    let Some(presentation) = crate::save_notification::presentation(a) else { return Ok(()) };
    let viewport = unsafe { object(a, canvas, "Viewport")? };
    if !live(a, viewport) {
        return Ok(());
    }
    let pawn = unsafe { object(a, viewport, "Actor")? };
    if !live(a, pawn) {
        return Ok(());
    }
    let player = unsafe { object(a, pawn, "Player")? };
    if !live(a, player) {
        return Ok(());
    }
    let console = unsafe { object(a, player, "Console")? };
    if !live(a, console) {
        return Ok(());
    }
    let book = unsafe { object(a, console, "menuBook")? };
    if live(a, book) && !unsafe { read_boolean(a, book, "bGamePlaying")? } {
        return Ok(());
    }
    const TEXT: [u16; 11] = {
        let bytes = b"Game Saved";
        let mut units = [0; 11];
        let mut i = 0;
        while i < bytes.len() {
            units[i] = bytes[i] as u16;
            i += 1;
        }
        units
    };
    let mut saved = unsafe { CanvasState::save(a, canvas)? };
    let font_slot = &raw mut saved.font;
    let paint = || -> RuntimeResult<()> {
        let target = CanvasTarget { canvas, tile_style: Some(1), fonts: unsafe { player_fonts(a, pawn)? } };
        unsafe { target.set_font(a, Font::Normal)? };
        let Some((text_w, text_h)) =
            (unsafe { crate::canvas_owner::native_text_size(a, canvas.cast(), &TEXT)? })
        else {
            return Err(RuntimeError::new("Save notification font unavailable"));
        };
        let scale = crate::display_options::hud_scale(a);
        let margin = 16. * scale;
        let padding = 12. * scale;
        let width = text_w as f32 + 2. * padding + 3. * scale;
        let height = text_h as f32 + 2. * padding;
        let screen_w = unsafe { int_of(a, canvas, "SizeX")? } as f32;
        // Legacy Canvas tiles ignore per-vertex alpha. Slide the complete toast
        // instead of pretending their DrawColor alpha provides an opacity fade.
        let x = (screen_w - margin - width).max(0.) + (width + margin) * (1. - presentation.alpha);
        let y = 40. * scale;
        unsafe {
            target.fill(a, Rect::new(x, y, width, height), [22, 17, 13, 255])?;
            target.fill(a, Rect::new(x, y, 3. * scale, height), [189, 148, 73, 255])?;
            target.set_color(a, [243, 231, 202, 255])?;
            target.set_style(a, 2)?;
            target.set_pos(a, x + padding + 3. * scale, y + padding)?;
            crate::canvas_owner::draw_text_clipped(a, canvas.cast(), &TEXT, false)?;
        }
        Ok(())
    };
    let result = unsafe {
        a.with_script_roots(&[hp2_core::script_runtime::ScriptRootRegion::Object { slot: font_slot }], paint)
    };
    let restored = unsafe { saved.restore(a) };
    result.and(restored)
}

unsafe fn param_object(
    a: CoreAccess<'_>,
    f: *mut UFunction,
    params: *const u8,
    size: usize,
    name: &str,
) -> Option<*mut UObject> {
    let expected = usize::from(unsafe { (*f).parms_size });
    if params.is_null() || size < expected {
        return None;
    }
    let offset =
        unsafe { field(a, f.cast(), name, "Core.ObjectProperty", size_of::<*mut c_void>(), expected, true) }
            .ok()?;
    Some(unsafe { params.add(offset).cast::<*mut UObject>().read_unaligned() })
}

/// The letterbox borders.
unsafe fn draw_border(a: CoreAccess<'_>, manager: *mut UObject, canvas: *mut UObject) -> RuntimeResult<()> {
    let (w, h) = unsafe { (int_of(a, canvas, "SizeX")? as f32, int_of(a, canvas, "SizeY")? as f32) };
    let height = unsafe { f32_of(a, manager, "fCurrBorderHeight")? };
    let level = unsafe { object(a, manager, "Level")? };
    let harry = unsafe { object(a, level, "PlayerHarryActor")? };
    let captured = live(a, harry) && unsafe { read_boolean(a, harry, "bIsCaptured") }.unwrap_or(false);
    let border = unsafe { object(a, manager, "textureBorder")? };
    let target = CanvasTarget { canvas, tile_style: Some(1), fonts: [ptr::null_mut(); 4] };
    let mut rects = vec![Rect::new(0., h - height, w, height)];
    if captured {
        rects.push(Rect::new(0., 0., w, height));
    }
    for rect in rects {
        if rect.h <= 0. {
            continue;
        }
        if live(a, border) {
            unsafe {
                target.segment(a, border, rect, Rect::new(0., 0., 1., 1.), [255; 4], BlendMode::Inherit)?
            };
        } else {
            unsafe { target.fill(a, rect, [0, 0, 0, 255])? };
        }
    }
    Ok(())
}

/// Draws `text` wrapped and centred inside the band `x0..w - x0`, `top..top + height`, with a
/// drop shadow. The largest of `fonts` whose lines fit the band is used. Short blocks are centred
/// vertically (subtitles); taller ones start at the top (folio card descriptions).
unsafe fn draw_wrapped(
    a: CoreAccess<'_>,
    target: &CanvasTarget,
    text: &str,
    x0: f32,
    top: f32,
    height: f32,
    color: Color,
    fonts: &[Font],
) -> RuntimeResult<()> {
    let (w, h) =
        unsafe { (int_of(a, target.canvas, "SizeX")? as f32, int_of(a, target.canvas, "SizeY")? as f32) };
    if text.trim().is_empty() || height <= 0. {
        return Ok(());
    }
    // Like the stock routine, lines are centred in `0..w - x0`.
    let band = (w - x0).max(1.);
    let margin = (w * 0.04).max(16.);
    let mut chosen = None;
    for &font in fonts {
        let mut error = None;
        let mut measure = |s: &str| match unsafe { target.text_size(a, s, font) } {
            Ok((tw, _)) => tw,
            Err(e) => {
                error = Some(e);
                0.
            }
        };
        let lines = wrap(text, band - 2. * margin, &mut measure);
        if let Some(e) = error {
            return Err(e);
        }
        let line_h = unsafe { target.text_size(a, "Ag", font)? }.1;
        let fits = line_h * lines.len() as f32 <= height - 2.;
        chosen = Some((font, lines, line_h));
        if fits {
            break;
        }
    }
    let Some((font, lines, line_h)) = chosen else { return Ok(()) };
    let block_h = line_h * lines.len() as f32;
    // Subtitle-sized bands are centred vertically; larger areas start at the top, as before.
    let y0 = if height <= 4. * line_h && block_h <= height { top + (height - block_h) / 2. } else { top };
    // Plain data, so the view can be rebuilt (the Ui builds once at creation and again on resize).
    let mut rows: Vec<(String, Color, f32, f32)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let y = y0 + line_h * i as f32;
        rows.push((line.clone(), SUBTITLE_SHADOW, 1.5, y + 1.5));
        rows.push((line.clone(), color, 0., y));
    }
    let width = band;
    let metrics = METRICS.with(Clone::clone);
    let view = move || {
        col().children(rows.iter().map(|(text, color, x, y)| {
            label(text)
                .font(font)
                .color(*color)
                .text_align(TextAlign::Center)
                .at(*x, *y)
                .width(Size::Px(width))
                .height(Size::Px(line_h))
        }))
    };
    let mut ui = Ui::new(Store::new(), view, metrics.clone());
    ui.resize(w, h);
    for (text, font) in ui.text_requests() {
        if !metrics.knows(&text, font) {
            metrics.learn(&text, font, unsafe { target.text_size(a, &text, font)? });
        }
    }
    ui.relayout();
    let commands = ui.draw();
    unsafe { render_commands(target, a, &commands, &metrics) }
}

/// `HPHud.DrawCutStyleText(Canvas, strText, nXPos, nYPos, nHeight, colorText, optional fontText)`.
unsafe fn draw_cut_style_text(
    a: CoreAccess<'_>,
    hud: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
    canvas: *mut UObject,
) -> RuntimeResult<()> {
    let expected = usize::from(unsafe { (*function).parms_size });
    if params.is_null() || size < expected {
        return Err(RuntimeError::new("DrawCutStyleText frame"));
    }
    let at = |name: &str, kind: &str, width: usize| unsafe {
        field(a, function.cast(), name, kind, width, expected, true)
    };
    let text = unsafe {
        params
            .add(at("strText", "Core.StrProperty", size_of::<hp2_abi::engine::generated::TArrayRaw>())?)
            .cast::<hp2_abi::engine::generated::TArrayRaw>()
            .read_unaligned()
    };
    let text: String = if text.num > 0 && !text.data.is_null() && text.num < 8192 {
        unsafe { std::slice::from_raw_parts(text.data.cast::<u32>(), text.num as usize) }
            .iter()
            .take_while(|&&c| c != 0)
            .filter_map(|&c| char::from_u32(c))
            .collect()
    } else {
        String::new()
    };
    let x = unsafe { params.add(at("nXPos", "Core.IntProperty", 4)?).cast::<i32>().read_unaligned() } as f32;
    let y = unsafe { params.add(at("nYPos", "Core.IntProperty", 4)?).cast::<i32>().read_unaligned() } as f32;
    let height =
        unsafe { params.add(at("nHeight", "Core.IntProperty", 4)?).cast::<i32>().read_unaligned() } as f32;
    let color =
        unsafe { params.add(at("colorText", "Core.StructProperty", 4)?).cast::<[u8; 4]>().read_unaligned() };
    let given = unsafe {
        params
            .add(at("fontText", "Core.ObjectProperty", size_of::<*mut UObject>())?)
            .cast::<*mut UObject>()
            .read_unaligned()
    };
    let owner = unsafe { object(a, hud, "Owner")? };
    let mut target = CanvasTarget { canvas, tile_style: Some(1), fonts: unsafe { player_fonts(a, owner)? } };
    // A caller-chosen font is tried first; the stock fallbacks follow (medium, small, tiny).
    let mut fonts = vec![Font::Slot(1), Font::Slot(2), Font::Slot(3)];
    if live(a, given) {
        target.fonts[0] = given;
        fonts.insert(0, Font::Slot(0));
    }
    unsafe { draw_wrapped(a, &target, &text, x, y, height, Color(color[0], color[1], color[2], 255), &fonts) }
}

/// Typed counter composition; unsupported routes decline before callbacks or painting.
unsafe fn status_callback(
    a: CoreAccess<'_>,
    item: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
    canvas: *mut UObject,
    name: &str,
) -> RuntimeResult<ScriptPreCallDecision> {
    let with_icon = name == "DrawItem";
    let prepared = (|| -> RuntimeResult<Option<(i32, i32, f32, i32)>> {
        let expected = usize::from(unsafe { (*function).parms_size });
        if params.is_null() || size < expected {
            return Ok(None);
        }
        let at = |name: &str, kind: &str| unsafe { field(a, function.cast(), name, kind, 4, expected, true) };
        let x = unsafe { params.add(at("nCurrX", "Core.IntProperty")?).cast::<i32>().read_unaligned() };
        let y = unsafe { params.add(at("nCurrY", "Core.IntProperty")?).cast::<i32>().read_unaligned() };
        let scale =
            unsafe { params.add(at("fScaleFactor", "Core.FloatProperty")?).cast::<f32>().read_unaligned() };
        let supported = if with_icon {
            unsafe { status_groups::admits_item(a, item, canvas)? }
        } else {
            unsafe { status_groups::admits_specified_count(a, item, canvas)? }
        };
        if !supported {
            return Ok(None);
        }
        let count = if name == "DrawSpecifiedCount" {
            unsafe { params.add(at("nLocalCount", "Core.IntProperty")?).cast::<i32>().read_unaligned() }
        } else if with_icon {
            0
        } else {
            unsafe { int_of(a, item, "nCount")? }
        };
        Ok(Some((x, y, scale, count)))
    })();
    let (x, y, scale, count) = match prepared {
        Ok(Some(prepared)) => prepared,
        Ok(None) | Err(_) => return Ok(ScriptPreCallDecision::Continue),
    };
    if with_icon {
        unsafe { status_groups::draw_item(a, item, canvas, x, y, scale)? };
    } else {
        unsafe { status_groups::draw_specified_count(a, item, canvas, x, y, scale, count)? };
    }
    Ok(ScriptPreCallDecision::Consume)
}

/// Frame-rate independent replacement of the state functions `SlideIn/SlideOut.SetCurrBorderHeight`.
unsafe fn slide(
    a: CoreAccess<'_>,
    manager: *mut UObject,
    canvas: *mut UObject,
    growing: bool,
) -> RuntimeResult<()> {
    // The script's own maximum (retail scales it with the resolution).
    let mut max = 0_f32;
    unsafe {
        crate::ui_vm::invoke_virtual(
            a,
            manager,
            "GetMaxBorderHeight",
            &[("Canvas", crate::ui_vm::V::Obj(canvas))],
            &[],
            (&raw mut max).cast(),
        )?
    };
    if !max.is_finite() || max <= 0. {
        max = unsafe { int_of(a, canvas, "SizeY")? } as f32 / 8.;
    }
    let level = unsafe { object(a, manager, "Level")? };
    let now = unsafe { f32_of(a, level, "TimeSeconds")? };
    let index = unsafe { (*manager).index } * if growing { 1 } else { -1 };
    let dt = SLIDE_CLOCK.with(|clock| {
        let mut clock = clock.borrow_mut();
        let previous = clock.insert(index, now);
        clock.remove(&-index);
        previous.map_or(1. / 30., |p| (now - p).clamp(0., 0.25))
    });
    let step = max * dt / SLIDE_SECONDS;
    let current = unsafe { f32_of(a, manager, "fCurrBorderHeight")? };
    let next = if growing { (current + step).min(max) } else { (current - step).max(0.) };
    unsafe { set_f32(a, manager, "fCurrBorderHeight", next) }
}

/// Retail countdown placement. Keep the script's f32 order and int conversion.
fn timer_origin(size_x: i32, size_y: i32, scale: f32) -> (f32, f32) {
    let x = (size_x as f32 - 8.0 * scale - 205.0 * scale) as i32;
    let y = (size_y as f32 - 8.0 * scale - 58.0 * scale) as i32;
    (x as f32, y as f32)
}

fn timer_segment(remaining: f32, duration: f32) -> f32 {
    (remaining / duration) * 118.0
}

unsafe fn callback(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    if receiver.is_null() || !live(a, receiver) {
        return Ok(ScriptPreCallDecision::Continue);
    }
    let name = name_of(a, function.cast());
    let Some(canvas) = (unsafe {
        param_object(a, function, params, size, "canvas")
            .or_else(|| param_object(a, function, params, size, "Canvas"))
    }) else {
        return Ok(ScriptPreCallDecision::Continue);
    };
    if !live(a, canvas) {
        return Ok(ScriptPreCallDecision::Continue);
    }
    if matches!(name.as_str(), "DrawItem" | "DrawCount" | "DrawSpecifiedCount") {
        return unsafe { status_callback(a, receiver, function, params, size, canvas, &name) };
    }
    let border_enabled = name != "DrawBorder" || crate::display_options::cinematic_black_bars(a);
    // Read-only admission ends before callbacks, measurements or painting.
    let admitted = (|| -> RuntimeResult<()> {
        unsafe {
            CanvasState::save(a, canvas)?;
            for field_name in ["SizeX", "SizeY"] {
                int_of(a, canvas, field_name)?;
            }
            for field_name in ["CurYL", "OrgX", "OrgY", "ClipX", "ClipY"] {
                f32_of(a, canvas, field_name)?;
            }
            match name.as_str() {
                "DrawBorder" => {
                    if border_enabled {
                        f32_of(a, receiver, "fCurrBorderHeight")?;
                        let level = object(a, receiver, "Level")?;
                        if !live(a, level) {
                            return Err(RuntimeError::new("HUD level unavailable"));
                        }
                        object(a, level, "PlayerHarryActor")?;
                        let border = object(a, receiver, "textureBorder")?;
                        if !live(a, border) {
                            find_texture(a, "UWindow.WhiteTexture")?;
                        }
                    }
                }
                "DrawCutStyleText" => {
                    for (field_name, kind, width) in [
                        ("strText", "Core.StrProperty", size_of::<hp2_abi::engine::generated::TArrayRaw>()),
                        ("nXPos", "Core.IntProperty", 4),
                        ("nYPos", "Core.IntProperty", 4),
                        ("nHeight", "Core.IntProperty", 4),
                        ("colorText", "Core.StructProperty", 4),
                        ("fontText", "Core.ObjectProperty", size_of::<*mut UObject>()),
                    ] {
                        field(a, function.cast(), field_name, kind, width, size, true)?;
                    }
                    let fonts = player_fonts(a, object(a, receiver, "Owner")?)?;
                    if fonts[1..].iter().any(|&font| !live(a, font)) {
                        return Err(RuntimeError::new("HUD fonts unavailable"));
                    }
                }
                "SetCurrBorderHeight" => {
                    f32_of(a, receiver, "fCurrBorderHeight")?;
                    let level = object(a, receiver, "Level")?;
                    if !live(a, level) {
                        return Err(RuntimeError::new("HUD level unavailable"));
                    }
                    f32_of(a, level, "TimeSeconds")?;
                    if a.find_object_function_by_name(
                        receiver,
                        a.intern_str("GetMaxBorderHeight", FindName::Find)?,
                        false,
                    )?
                    .is_null()
                    {
                        return Err(RuntimeError::new("HUD border callback unavailable"));
                    }
                }
                _ => return Err(RuntimeError::new("Unsupported HUD drawing route")),
            }
        }
        Ok(())
    })();
    if let Err(error) = admitted {
        warn(a, &error);
        return Ok(ScriptPreCallDecision::Continue);
    }
    let result = (|| -> RuntimeResult<()> {
        match name.as_str() {
            "DrawBorder" | "DrawCutStyleText" => {
                let mut saved = unsafe { CanvasState::save(a, canvas)? };
                // Bitmap font pages can synchronously notify script and collect.
                let font_slot = &raw mut saved.font;
                let paint = || {
                    if name == "DrawBorder" {
                        draw_cinematic_border(border_enabled, || unsafe { draw_border(a, receiver, canvas) })
                    } else {
                        unsafe { draw_cut_style_text(a, receiver, function, params, size, canvas) }
                    }
                };
                let drawn = unsafe {
                    a.with_script_roots(
                        &[hp2_core::script_runtime::ScriptRootRegion::Object { slot: font_slot }],
                        paint,
                    )
                };
                unsafe { saved.restore(a)? };
                if name == "DrawBorder" {
                    // The stock border leaves the canvas in normal style (it drew tiles); retail's
                    // subtitle text that follows relies on that.
                    unsafe { prop(a, canvas, "Style", "Core.ByteProperty", 1)?.write(1) };
                }
                drawn
            }
            "SetCurrBorderHeight" => {
                let state =
                    name_of(a, unsafe { object(a, function.cast(), "Outer") }.unwrap_or(ptr::null_mut()));
                unsafe { slide(a, receiver, canvas, state == "SlideIn") }
            }
            _ => Ok(()),
        }
    })();
    result?;
    Ok(ScriptPreCallDecision::Consume)
}

unsafe fn find_function(
    a: CoreAccess<'_>,
    owner_path: &str,
    owner_class: &str,
    name: &str,
) -> RuntimeResult<*mut UFunction> {
    let Some(owner) = (unsafe {
        a.find_object_by_name(
            a.native_class(owner_class)?,
            &owner_path.chars().map(u32::from).collect::<Vec<_>>(),
        )?
    }) else {
        return Ok(ptr::null_mut());
    };
    Ok(unsafe {
        a.find_field(owner.cast(), a.intern_str(name, FindName::Find)?, a.native_class("Core.Function")?)
    }
    .cast::<UFunction>())
}

/// Take over the cutscene letterbox and subtitles for one draw.
pub(crate) unsafe fn install(a: CoreAccess<'_>) -> RuntimeResult<Option<impl Drop + '_>> {
    if !enabled() {
        return Ok(None);
    }
    let mut functions = Vec::new();
    for (owner, class, names) in [
        ("HGame.CutSceneManager", "Core.Class", &["DrawBorder"][..]),
        ("HGame.HPHud", "Core.Class", &["DrawCutStyleText"][..]),
        ("HGame.StatusItem", "Core.Class", &["DrawItem", "DrawCount", "DrawSpecifiedCount"][..]),
        ("HGame.CutSceneManager.SlideIn", "Core.State", &["SetCurrBorderHeight"][..]),
        ("HGame.CutSceneManager.SlideOut", "Core.State", &["SetCurrBorderHeight"][..]),
    ] {
        for name in names {
            let f = unsafe { find_function(a, owner, class, name)? };
            // Only functions this state or class declares itself (not an inherited empty stub).
            if !f.is_null()
                && unsafe { object(a, f.cast(), "Outer") }
                    .ok()
                    .is_some_and(|o| name_of(a, o) == owner.rsplit('.').next().unwrap_or_default())
                && !functions.contains(&f)
            {
                functions.push(f);
            }
        }
    }
    let pre = if functions.is_empty() {
        None
    } else {
        Some(unsafe { a.install_script_pre_observer("ui-hud", &functions, callback)? })
    };
    let selector = unsafe { spell_selector::install(a)? };
    let magic = unsafe { magic_strength::install(a)? };
    let timer = unsafe { countdown::install(a)? };
    let player_health = unsafe { player_health::install(a)? };
    let enemy_health = unsafe { enemy_health::install(a)? };
    let status = unsafe { status_groups::install(a)? };
    let vendor = unsafe { vendor::install(a)? };
    let pickups = unsafe { pickups::install(a)? };
    let popups = unsafe { popups::install(a)? };
    let quidditch_bar = unsafe { quidditch_bar::install(a)? };
    let quidditch_score = unsafe { quidditch_score::install(a)? };
    let challenge = unsafe { challenge_score::install(a)? };
    let lesson = unsafe { spell_lesson::install(a)? };
    let cutscene = unsafe { cutscene::install(a)? };
    let muggle = unsafe { muggle_meter::install(a)? };
    let extra = unsafe { extra_hud::install(a)? };
    let ceremony = unsafe { ceremony::install(a)? };
    let weapon = unsafe { weapon_overlay::install(a)? };
    if pre.is_none()
        && selector.is_none()
        && magic.is_none()
        && timer.is_none()
        && player_health.is_none()
        && enemy_health.is_none()
        && status.is_none()
        && vendor.is_none()
        && pickups.is_none()
        && popups.is_none()
        && quidditch_bar.is_none()
        && quidditch_score.is_none()
        && challenge.is_none()
        && lesson.is_none()
        && cutscene.is_none()
        && muggle.is_none()
        && extra.is_none()
        && ceremony.is_none()
        && weapon.is_none()
    {
        return Ok(None);
    }
    Ok(Some(HudGuards {
        _pre: pre,
        _components: (
            (selector, magic, timer),
            (player_health, enemy_health),
            (status, vendor, pickups, popups),
            (quidditch_bar, quidditch_score, challenge, lesson),
            (cutscene, muggle, extra, ceremony, weapon),
        ),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "compiled-script-catalog")]
    #[test]
    #[ignore = "requires verified retail data and HP2_ARTIFACT_DIR"]
    fn retail_slide_hook_uses_canvas_and_releases_to_stock() {
        use hp2_core::core_access::{CoreOptions, CoreProcessMode};
        use std::{fs, path::Path};

        thread_local! {
            static FAIL_FUNCTION: std::cell::Cell<*mut UFunction> = const { std::cell::Cell::new(ptr::null_mut()) };
        }
        fn fail_nested_max(
            _: CoreAccess<'_>,
            observation: hp2_core::core_access::VmObservation,
        ) -> RuntimeResult<()> {
            if let hp2_core::core_access::VmObservation::FunctionEnter { function, .. } = observation
                && FAIL_FUNCTION.with(|target| target.get() == function)
            {
                return Err(RuntimeError::new("HUD nested max observer failure"));
            }
            Ok(())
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

        assert!(std::env::var_os("HP2_STOCK_HUD").is_none());
        let data =
            std::path::PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("verified retail data"));
        let root =
            std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
                .join(format!("hud-slide-{}", std::process::id()));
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
        unsafe {
            for package in ["Engine.u", "HGame.u"] {
                a.load_package(&root.join("System").join(package), 1).unwrap();
            }
            let class = a
                .static_load_class(
                    a.native_class("Engine.Actor").unwrap(),
                    ptr::null_mut(),
                    &"HGame.CutSceneManager".chars().map(u32::from).chain([0]).collect::<Vec<_>>(),
                    2,
                )
                .unwrap();
            assert!(!class.is_null());
            let manager = a.construct_object(class, a.transient_package(), 0, 0, ptr::null_mut()).unwrap();
            let level = a
                .construct_object(
                    a.native_class("Engine.LevelInfo").unwrap(),
                    a.transient_package(),
                    0,
                    0,
                    ptr::null_mut(),
                )
                .unwrap();
            let canvas = a
                .construct_object(
                    a.native_class("Engine.Canvas").unwrap(),
                    a.transient_package(),
                    0,
                    0,
                    ptr::null_mut(),
                )
                .unwrap();
            prop(a, manager, "Level", "Core.ObjectProperty", size_of::<*mut UObject>())
                .unwrap()
                .cast::<*mut UObject>()
                .write_unaligned(level);
            // Actor ClassOps deliberately skips events before the world begins play.
            (*level.cast::<hp2_abi::engine::generated::ALevelInfo>()).set_b_begun_play(true);
            let world = a
                .construct_object(
                    a.native_class("Engine.Level").unwrap(),
                    a.transient_package(),
                    0,
                    0,
                    ptr::null_mut(),
                )
                .unwrap();
            (*manager.cast::<hp2_abi::engine::generated::AActor>()).x_level = world.cast();
            prop(a, canvas, "SizeY", "Core.IntProperty", 4).unwrap().cast::<i32>().write_unaligned(720);
            set_f32(a, manager, "fCurrBorderHeight", 0.).unwrap();
            let function =
                find_function(a, "HGame.CutSceneManager.SlideIn", "Core.State", "SetCurrBorderHeight")
                    .unwrap();
            assert!(!function.is_null());
            let guard = install(a).unwrap().expect("retail HUD observer");
            let max = a
                .find_object_function_by_name(
                    manager,
                    a.intern_str("GetMaxBorderHeight", FindName::Find).unwrap(),
                    false,
                )
                .unwrap();
            assert!(!max.is_null());
            FAIL_FUNCTION.with(|target| target.set(max));
            a.set_vm_observer(Some(fail_nested_max));
            let error = crate::ui_vm::invoke_resolved(
                a,
                manager,
                function,
                &[("Canvas", crate::ui_vm::V::Obj(canvas))],
                &[],
                ptr::null_mut(),
            )
            .unwrap_err();
            a.clear_vm_observer(fail_nested_max);
            FAIL_FUNCTION.with(|target| target.set(ptr::null_mut()));
            assert!(error.to_string().contains("HUD nested max observer failure"), "{error}");
            assert_eq!(f32_of(a, manager, "fCurrBorderHeight").unwrap(), 0.);
            crate::ui_vm::invoke_resolved(
                a,
                manager,
                function,
                &[("Canvas", crate::ui_vm::V::Obj(canvas))],
                &[],
                ptr::null_mut(),
            )
            .unwrap();
            let hooked = f32_of(a, manager, "fCurrBorderHeight").unwrap();
            assert!((hooked - 3.6).abs() < 0.001, "hooked height {hooked}");
            drop(guard);
            crate::ui_vm::invoke_resolved(
                a,
                manager,
                function,
                &[("Canvas", crate::ui_vm::V::Obj(canvas))],
                &[],
                ptr::null_mut(),
            )
            .unwrap();
            let stock = f32_of(a, manager, "fCurrBorderHeight").unwrap();
            assert!((stock - (hooked + 6.)).abs() < 0.001, "stock height {stock}");
        }
        owner.shutdown().unwrap();
    }

    #[test]
    fn cinematic_border_toggle_skips_only_border_paint_and_propagates_errors() {
        let mut calls = 0;
        draw_cinematic_border(false, || {
            calls += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, 0);
        draw_cinematic_border(true, || {
            calls += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, 1);
        assert!(draw_cinematic_border(true, || Err(RuntimeError::new("draw failed"))).is_err());
    }

    #[test]
    fn magic_meter_retains_signed_geometry_and_tint() {
        magic_strength::assert_view();
    }

    #[test]
    fn countdown_rebuilds_bar_and_elapsed_views_without_clamping() {
        countdown::assert_view();
    }

    #[test]
    fn spell_selector_whole_view_preserves_retail_geometry() {
        spell_selector::assert_view();
    }

    #[test]
    fn player_health_preserves_bolt_count_boundaries_and_signed_regions() {
        player_health::assert_view();
    }

    #[test]
    fn enemy_health_preserves_source_clamp_and_frame_fill_geometry() {
        enemy_health::assert_view();
    }

    #[test]
    fn status_groups_preserve_layout_visibility_and_count_composition() {
        status_groups::assert_view();
    }

    #[test]
    fn vendor_preserves_whole_bar_geometry() {
        vendor::assert_view();
    }

    #[test]
    fn popups_preserve_pages_and_warning_branches() {
        popups::assert_view();
    }

    #[test]
    fn quidditch_bar_preserves_signed_progress_and_flash_geometry() {
        quidditch_bar::assert_view();
    }

    #[test]
    fn quidditch_score_preserves_opponent_and_tally_views() {
        quidditch_score::assert_view();
    }

    #[test]
    fn challenge_score_preserves_points_and_star_views() {
        challenge_score::assert_view();
    }

    #[test]
    fn spell_lesson_preserves_integer_half_centering() {
        spell_lesson::assert_view();
    }

    #[test]
    fn cutscene_preserves_comment_and_fast_forward_view() {
        cutscene::assert_view();
    }

    #[test]
    fn accessibility_options_and_palette_contracts() {
        crate::ui_accessibility::assert_contracts();
    }

    #[test]
    fn console_preserves_source_text_and_image_geometry() {
        crate::ui_console_views::assert_view();
    }

    #[test]
    fn ceremony_preserves_integer_centered_scripted_texture_score() {
        ceremony::assert_view();
    }

    #[test]
    fn weapon_overlay_geometry_clock_edges() {
        weapon_overlay::assert_edges();
    }

    #[cfg(feature = "compiled-script-catalog")]
    #[test]
    fn empty_caption_preserves_actual_canvas_position_and_line_height() {
        use hp2_abi::engine::generated::UCanvas;
        let root = std::env::var_os("HP2_ARTIFACT_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join(format!("hp2-ui-{}", std::process::id())))
            .join("empty-caption");
        std::fs::create_dir_all(root.join("System")).unwrap();
        std::fs::write(root.join("System/Default.ini"), "").unwrap();
        std::fs::write(root.join("System/DefUser.ini"), "").unwrap();
        let owner = crate::EngineOwner::new(hp2_core::core_access::CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: root.join("System/Default.ini"),
            user_ini: root.join("System/DefUser.ini"),
            command_line: Vec::new(),
            output: |_, _, _| Ok(()),
            log_file: Some(std::fs::File::create(root.join("runtime.log")).unwrap()),
        })
        .unwrap();
        let a = owner.access();
        unsafe {
            let canvas = a
                .construct_object(
                    a.native_class("Engine.Canvas").unwrap(),
                    a.transient_package(),
                    0,
                    0,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UCanvas>();
            let font = a
                .construct_object(
                    a.native_class("Engine.Font").unwrap(),
                    a.transient_package(),
                    0,
                    0,
                    ptr::null_mut(),
                )
                .unwrap();
            (*canvas).cur_x = 100.;
            (*canvas).cur_y = 101.;
            (*canvas).cur_yl = 7.;
            let target = CanvasTarget { canvas: canvas.cast(), tile_style: None, fonts: [font; 4] };
            let metrics = HostMetrics::default();
            metrics.learn("", Font::Slot(0), (0., 0.));
            let mut ui = Ui::new(
                Store::new(),
                || {
                    col().children([label("")
                        .font(Font::Slot(0))
                        .at(20., 30.)
                        .width(Size::Px(0.))
                        .height(Size::Px(0.))])
                },
                metrics.clone(),
            );
            ui.resize(100., 100.);
            ui.relayout();
            render_commands(&target, a, &ui.draw(), &metrics).unwrap();
            assert_eq!(((*canvas).cur_x, (*canvas).cur_y, (*canvas).cur_yl), (20., 30., 7.));
            assert_eq!(ptr::addr_of!((*canvas).font).read_unaligned(), font.cast());
        }
    }

    #[test]
    fn muggle_meter_preserves_signed_detection_geometry() {
        muggle_meter::assert_view();
    }

    #[test]
    fn extra_hud_preserves_hoops_and_distinct_spell_icon() {
        extra_hud::assert_view();
    }

    #[test]
    fn retail_timer_origin_truncates_after_scaled_subtractions() {
        assert_eq!(timer_origin(1280, 720, 2.0), (854.0, 588.0));
        assert_eq!(timer_origin(640, 480, 0.75), (480.0, 430.0));
    }

    #[test]
    fn timer_segment_does_not_clamp_or_hide_zero_division() {
        assert_eq!(timer_segment(30.0, 60.0), 59.0);
        assert_eq!(timer_segment(90.0, 60.0), 177.0);
        assert!(timer_segment(1.0, 0.0).is_infinite());
        assert!(timer_segment(0.0, 0.0).is_nan());
    }

    #[test]
    fn wrap_breaks_on_words_and_keeps_long_words_whole() {
        let mut width = |s: &str| s.len() as f32;
        assert_eq!(wrap("the quick brown fox", 10., &mut width), vec!["the quick", "brown fox"]);
        assert_eq!(
            wrap("antidisestablishment is long", 10., &mut width),
            vec!["antidisestablishment", "is long"]
        );
        assert_eq!(wrap("a\nb", 10., &mut width), vec!["a", "b"]);
        assert!(wrap("   ", 10., &mut width).is_empty());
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
        Err(RuntimeError::new("subtitle saved-font collecting status query failure"))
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
    fn retail_subtitle_saved_canvas_font_survives_indirect_scripted_texture_gc() {
        assert!(std::env::var_os("HP2_STOCK_HUD").is_none());
        let data =
            std::path::PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("verified retail data"));
        let root =
            std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
                .join(format!("subtitle-canvas-font-gc-{}", std::process::id()));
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
            let hud_class = load("HGame.HPHud", "Engine.Actor");
            let ceremony_class = load("HGame.CeremonySTextures", "Engine.Actor");
            let harry_class = load("HGame.harry", "Engine.Actor");
            let manager_class = load("HGame.StatusManager", "Engine.Actor");
            let group_class = load("HGame.StatusGroupHousePoints", "Engine.Actor");
            for name in [
                "HGame.StatusItemGryffindorPts",
                "HGame.StatusItemSlytherinPts",
                "HGame.StatusItemHufflepuffPts",
                "HGame.StatusItemRavenclawPts",
            ] {
                load(name, "Engine.Actor");
            }
            let console_class = load("HGame.HPConsole", "Engine.Console");
            let construct =
                |class| a.construct_object(class, a.transient_package(), 0, 0, ptr::null_mut()).unwrap();
            let hud = construct(hud_class);
            let ceremony = construct(ceremony_class);
            let harry = construct(harry_class);
            let manager = construct(manager_class);
            let group = construct(group_class);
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
            (*level.cast::<ALevelInfo>()).set_b_begun_play(true);
            let actors = ptr::addr_of_mut!((*world.cast::<ULevel>()).base.actors).cast::<TArrayRaw>();
            let actor_list = [level, hud, ceremony, harry, manager, group];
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
                (hud, "Owner", harry),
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
            let parent = find_function(a, "HGame.HPHud", "Core.Class", "DrawCutStyleText").unwrap();
            let render = find_function(a, "HGame.CeremonySTextures", "Core.Class", "RenderTexture").unwrap();
            let query = crate::ui_console_views::resolved(a, manager, "GetStatusGroup").unwrap();
            assert!(!parent.is_null() && !render.is_null() && !query.is_null());
            assert_eq!(crate::ui_console_views::resolved(a, hud, "DrawCutStyleText").unwrap(), parent);
            for function in [parent, render, query] {
                a.add_root(function.cast());
            }
            let scope =
                a.install_script_scope_observer("subtitle-canvas-font-gc", &[parent], body_scope).unwrap();
            for modern in [false, true] {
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
                };
                CALL.with(|state| state.set(Some(call)));
                let guard = if modern { install(a).unwrap() } else { None };
                assert!(!modern || guard.is_some());
                let before =
                    crate::render_device_owner::draw_stats(device.cast::<UWgpuRenderDevice>()).unwrap();
                a.set_vm_observer(Some(collect_at_query));
                let result = crate::ui_vm::invoke_resolved(
                    a,
                    hud,
                    parent,
                    &[
                        ("Canvas", crate::ui_vm::V::Obj(canvas)),
                        ("strText", crate::ui_vm::V::S("A")),
                        ("nXPos", crate::ui_vm::V::I(0)),
                        ("nYPos", crate::ui_vm::V::I(0)),
                        ("nHeight", crate::ui_vm::V::I(100)),
                    ],
                    &[],
                    ptr::null_mut(),
                );
                a.clear_vm_observer(collect_at_query);
                let observed = CALL.with(|state| state.replace(None)).unwrap();
                result.expect_err("the inner script query must unwind the bitmap draw");
                assert_eq!(observed.body_entries, usize::from(!modern), "stock body without replay");
                assert_eq!(
                    (observed.render_entries, observed.query_entries),
                    (1, 1),
                    "one real nested ceremony and manager query"
                );
                assert!(
                    observed.drawing_font_installed,
                    "Canvas.Font changed to the separate retail font before GC"
                );
                assert!(observed.sentinel_collected, "nested GC must collect the unrooted sentinel");
                assert_eq!(
                    crate::render_device_owner::draw_stats(device.cast::<UWgpuRenderDevice>()).unwrap(),
                    before,
                    "offscreen glyph must not reach the uninitialized GPU"
                );
                assert_eq!(object(a, texture, "NotifyActor").unwrap(), ceremony);
                assert_eq!(object(a, ceremony, "stexGryffindor").unwrap(), texture);
                if !modern {
                    assert_eq!(
                        object(a, canvas, "Font").unwrap(),
                        font,
                        "stock error unwinds before restoring the font assignment"
                    );
                }
                // Stock and modern have different error restoration semantics.
                // Clear even a stale restored pointer before the next collection.
                set_object(canvas, "Font", ptr::null_mut());
                drop(guard);
                a.collect_garbage(0, 0, &|_| Ok(())).unwrap();
                outcomes.push((modern, observed.font_survived, a.object_at(call.font_index).is_null()));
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
}
