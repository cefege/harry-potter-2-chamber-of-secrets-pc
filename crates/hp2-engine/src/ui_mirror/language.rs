//! Dialogue-browser presentation. Native windows keep focus, scrolling, selection,
//! subtitle/audio actions, BeforePaint and Resized; only admitted painting is replaced.
use super::*;
use crate::ui_console_views::{declared, parameter, resolved, string_value};
use hp2_ui::Node;
use std::{
    cell::{Cell, RefCell},
    ops::Range,
    ptr,
    rc::Rc,
};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Browser,
    Grid,
    Client,
    Column,
    Vertical,
    Horizontal,
    Up,
    Down,
    Left,
    Right,
}
const WINDOWS: &[(&str, &str, Kind)] = &[
    ("HGame.FESoundBrowser", "HGame.FESoundBrowser.Paint", Kind::Browser),
    ("HGame.FELangGrid", "UWindow.UWindowGrid.Paint", Kind::Grid),
    ("UWindow.UWindowGridClient", "UWindow.UWindowWindow.Paint", Kind::Client),
    ("UWindow.UWindowGridColumn", "UWindow.UWindowGridColumn.Paint", Kind::Column),
    ("UWindow.UWindowVScrollBar", "UWindow.UWindowVScrollBar.Paint", Kind::Vertical),
    ("UWindow.UWindowHScrollBar", "UWindow.UWindowHScrollBar.Paint", Kind::Horizontal),
    ("UWindow.UWindowSBUpButton", "UWindow.UWindowButton.Paint", Kind::Up),
    ("UWindow.UWindowSBDownButton", "UWindow.UWindowButton.Paint", Kind::Down),
    ("UWindow.UWindowSBLeftButton", "UWindow.UWindowButton.Paint", Kind::Left),
    ("UWindow.UWindowSBRightButton", "UWindow.UWindowButton.Paint", Kind::Right),
];
struct Window {
    owner: Weak,
    parent: *mut UObject,
    class: *mut UClass,
    paint: *mut UFunction,
    kind: Kind,
}
struct Browser {
    root: Weak,
    grid: Weak,
    manager: Weak,
    windows: Vec<Window>,
    active: Cell<bool>,
}
#[derive(Clone, PartialEq)]
struct Text {
    value: String,
    rect: Rect,
    font: Font,
    color: Color,
}
#[derive(Clone, Default, PartialEq)]
struct Drawing {
    width: f32,
    height: f32,
    rectangles: Vec<(Rect, Color)>,
    text: Vec<Text>,
}
struct Layer {
    owner: Weak,
    channel: u8,
    ui: Ui,
    drawing: Signal<Drawing>,
    metrics: HostMetrics,
    fitted: Vec<(String, Font, u32, String)>,
}
thread_local! {
    static ROOT_PAINT: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static BROWSERS: RefCell<Vec<Rc<Browser>>> = const { RefCell::new(Vec::new()) };
    static LAYERS: RefCell<Vec<Layer>> = const { RefCell::new(Vec::new()) };
}
fn invalid() -> RuntimeError {
    RuntimeError::new("Dialogue browser presentation contract changed")
}
unsafe fn float(a: CoreAccess<'_>, o: *mut UObject, name: &str) -> RuntimeResult<f32> {
    let v = unsafe { prop(a, o, name, "Core.FloatProperty", 4)?.cast::<f32>().read_unaligned() };
    if v.is_finite() { Ok(v) } else { Err(invalid()) }
}
unsafe fn integer(a: CoreAccess<'_>, o: *mut UObject, name: &str) -> RuntimeResult<i32> {
    Ok(unsafe { prop(a, o, name, "Core.IntProperty", 4)?.cast::<i32>().read_unaligned() })
}
unsafe fn canvas_arg(a: CoreAccess<'_>, f: *mut UFunction) -> RuntimeResult<&'static str> {
    for name in ["C", "Canvas"] {
        if unsafe { parameter(a, f, name, "Core.ObjectProperty", size_of::<*mut UObject>()) }.is_ok() {
            return Ok(name);
        }
    }
    Err(invalid())
}
unsafe fn canonical(a: CoreAccess<'_>, o: *mut UObject, name: &str, path: &str) -> RuntimeResult<()> {
    let expected = unsafe { declared(a, path)? };
    if expected.is_null() || unsafe { resolved(a, o, name)? } != expected {
        return Err(invalid());
    }
    Ok(())
}
unsafe fn link(a: CoreAccess<'_>, o: *mut UObject, name: &str) -> RuntimeResult<*mut UObject> {
    if !live(a, o) {
        return Err(invalid());
    }
    let next = unsafe { object(a, o, name)? };
    if !live(a, next) {
        return Err(invalid());
    }
    Ok(next)
}
unsafe fn model_count(a: CoreAccess<'_>, root: *mut UObject) -> RuntimeResult<usize> {
    let count = usize::try_from(unsafe { integer(a, root, "MasterCount")? }).map_err(|_| invalid())?;
    for field in ["status", "MasterList", "MasterText"] {
        if count > unsafe { fixed_array(a, root, field, "Core.StrProperty", size_of::<TArrayRaw>())? }.1 {
            return Err(invalid());
        }
    }
    Ok(count)
}
unsafe fn admit(a: CoreAccess<'_>, root: *mut UObject) -> RuntimeResult<Browser> {
    // A complete, bounded walk: truncated/error-tolerant `children` is unsuitable
    // for deciding whether an entire composite may stop drawing stock chrome.
    let mut pending = vec![(root, ptr::null_mut::<UObject>())];
    let mut windows = Vec::with_capacity(12);
    while let Some((o, parent)) = pending.pop() {
        if !live(a, o) || windows.len() >= 16 || windows.iter().any(|w: &Window| w.owner.p == o) {
            return Err(invalid());
        }
        let mut known = None;
        for &(class, paint, kind) in WINDOWS {
            if unsafe { find_class(a, class)? }.is_some_and(|c| unsafe { (*o).class.cast::<UClass>() } == c) {
                let f = unsafe { declared(a, paint)? };
                if f.is_null() || unsafe { resolved(a, o, "Paint")? } != f {
                    return Err(invalid());
                }
                unsafe {
                    canvas_arg(a, f)?;
                }
                known = Some((f, kind));
                break;
            }
        }
        let (paint, kind) = known.ok_or_else(invalid)?;
        if !parent.is_null() && unsafe { object(a, o, "ParentWindow")? } != parent {
            return Err(invalid());
        }
        for field in ["WinLeft", "WinTop", "WinWidth", "WinHeight"] {
            unsafe {
                float(a, o, field)?;
            }
        }
        windows.push(Window {
            owner: unsafe { Weak::new(o) },
            parent,
            class: unsafe { (*o).class.cast() },
            paint,
            kind,
        });
        let mut child = unsafe { object(a, o, "FirstChildWindow")? };
        let mut siblings = 0;
        while !child.is_null() {
            siblings += 1;
            if siblings > 16 || !live(a, child) {
                return Err(invalid());
            }
            pending.push((child, o));
            child = unsafe { object(a, child, "NextSiblingWindow")? };
        }
    }
    if windows.iter().filter(|w| w.kind == Kind::Browser).count() != 1
        || windows.iter().filter(|w| w.kind == Kind::Column).count() != 3
    {
        return Err(invalid());
    }
    let grid = unsafe { object(a, root, "langGrid")? };
    if !windows.iter().any(|w| w.owner.p == grid && w.kind == Kind::Grid && w.parent == root)
        || unsafe { object(a, grid, "browser")? } != root
    {
        return Err(invalid());
    }
    unsafe {
        model_count(a, root)?;
        canonical(a, grid, "PaintColumn", "HGame.FELangGrid.PaintColumn")?;
    }
    let column_paint = unsafe { resolved(a, grid, "PaintColumn")? };
    unsafe {
        parameter(a, column_paint, "Column", "Core.ObjectProperty", size_of::<*mut UObject>())?;
        canvas_arg(a, column_paint)?;
    }
    for name in ["MouseX", "MouseY"] {
        unsafe {
            parameter(a, column_paint, name, "Core.FloatProperty", 4)?;
        }
    }
    if !unsafe { object(a, root, "BackPageButton")? }.is_null() {
        return Err(invalid());
    }
    let scrollbar = unsafe { object(a, grid, "VertSB")? };
    if !windows.iter().any(|w| w.owner.p == scrollbar && w.kind == Kind::Vertical) {
        return Err(invalid());
    }
    unsafe {
        canonical(a, scrollbar, "SetRange", "UWindow.UWindowVScrollBar.SetRange")?;
    }
    let range = unsafe { resolved(a, scrollbar, "SetRange")? };
    for field in ["NewMaxPos", "NewMaxVisible"] {
        unsafe {
            parameter(a, range, field, "Core.FloatProperty", 4)?;
        }
    }
    unsafe {
        prop(a, grid, "TopRow", "Core.IntProperty", 4)?;
        float(a, grid, "RowHeight")?;
        integer(a, grid, "SelectedRow")?;
    }
    for w in &windows {
        if matches!(w.kind, Kind::Browser | Kind::Column) {
            for name in ["X", "Y"] {
                unsafe {
                    parameter(a, w.paint, name, "Core.FloatProperty", 4)?;
                }
            }
        }
        let look = unsafe { link(a, w.owner.p, "LookAndFeel")? };
        unsafe {
            integer(a, look, "ColumnHeadingHeight")?;
            float(a, look, "Size_ScrollbarWidth")?;
        }
        if matches!(w.kind, Kind::Vertical | Kind::Horizontal) {
            unsafe {
                float(a, w.owner.p, "ThumbStart")?;
                read_boolean(a, w.owner.p, "bDisabled")?;
            }
            unsafe {
                float(a, w.owner.p, if w.kind == Kind::Vertical { "ThumbHeight" } else { "ThumbWidth" })?;
            }
        }
        if w.kind == Kind::Column {
            let n = unsafe { integer(a, w.owner.p, "ColumnNum")? };
            if !(0..3).contains(&n)
                || windows
                    .iter()
                    .filter(|other| {
                        other.kind == Kind::Column
                            && unsafe { integer(a, other.owner.p, "ColumnNum") }.ok() == Some(n)
                    })
                    .count()
                    != 1
            {
                return Err(invalid());
            }
            unsafe {
                canonical(a, w.owner.p, "IsActive", "UWindow.UWindowWindow.IsActive")?;
            }
        }
    }
    let ui_root = unsafe { link(a, root, "Root")? };
    for slot in [0, 1, 4] {
        if !live(a, unsafe { crate::ui_host::root_font(a, ui_root, slot)? }) {
            return Err(invalid());
        }
    }
    let console = unsafe { link(a, ui_root, "Console")? };
    let viewport = unsafe { link(a, console, "Viewport")? };
    let player = unsafe { link(a, viewport, "Actor")? };
    let hud = unsafe { link(a, player, "myHUD")? };
    let manager = unsafe { link(a, hud, "managerCutScene")? };
    let render = unsafe { resolved(a, manager, "RenderHudItemManager")? };
    unsafe {
        parameter(a, render, "Canvas", "Core.ObjectProperty", size_of::<*mut UObject>())?;
    }
    for name in ["bMenuMode", "bFullCutMode", "bHalfCutMode"] {
        unsafe {
            parameter(a, render, name, "Core.BoolProperty", 4)?;
        }
    }
    let base = unsafe { declared(a, "HGame.baseFEPage.Paint")? };
    if base.is_null() {
        return Err(invalid());
    }
    unsafe {
        canvas_arg(a, base)?;
    }
    for name in ["X", "Y"] {
        unsafe {
            parameter(a, base, name, "Core.FloatProperty", 4)?;
        }
    }
    Ok(Browser {
        root: unsafe { Weak::new(root) },
        grid: unsafe { Weak::new(grid) },
        manager: unsafe { Weak::new(manager) },
        windows,
        active: Cell::new(false),
    })
}
/// Revalidate the complete live tree without allocating a new admission plan
/// every frame. Focus may reorder siblings, but cannot introduce unseen windows.
unsafe fn still_admitted(a: CoreAccess<'_>, b: &Browser) -> RuntimeResult<()> {
    let mut pending = [ptr::null_mut(); 16];
    pending[0] = b.root.p;
    let (mut count, mut seen) = (1, 0_u16);
    while count != 0 {
        count -= 1;
        let o = pending[count];
        let (index, w) = b.windows.iter().enumerate().find(|(_, w)| w.owner.p == o).ok_or_else(invalid)?;
        let bit = 1_u16 << index;
        if seen & bit != 0
            || !w.owner.live(a)
            || unsafe { (*o).class.cast::<UClass>() } != w.class
            || unsafe { resolved(a, o, "Paint")? } != w.paint
        {
            return Err(invalid());
        }
        seen |= bit;
        if !w.parent.is_null() && unsafe { object(a, o, "ParentWindow")? } != w.parent {
            return Err(invalid());
        }
        let mut child = unsafe { object(a, o, "FirstChildWindow")? };
        let mut siblings = 0;
        while !child.is_null() {
            siblings += 1;
            if siblings > 16 || count == pending.len() || !live(a, child) {
                return Err(invalid());
            }
            pending[count] = child;
            count += 1;
            child = unsafe { object(a, child, "NextSiblingWindow")? };
        }
    }
    if seen.count_ones() as usize != b.windows.len()
        || !b.manager.live(a)
        || unsafe { object(a, b.root.p, "langGrid")? } != b.grid.p
        || unsafe { object(a, b.grid.p, "browser")? } != b.root.p
    {
        return Err(invalid());
    }
    unsafe {
        model_count(a, b.root.p)?;
    }
    Ok(())
}

fn view(drawing: &Drawing) -> Node {
    let mut root = col().width(Size::Px(drawing.width)).height(Size::Px(drawing.height));
    for &(r, color) in &drawing.rectangles {
        root = root.child(col().at(r.x, r.y).width(Size::Px(r.w)).height(Size::Px(r.h)).background(color));
    }
    for t in &drawing.text {
        root = root.child(
            label(&t.value)
                .font(t.font)
                .color(t.color)
                .at(t.rect.x, t.rect.y)
                .width(Size::Px(t.rect.w))
                .height(Size::Px(t.rect.h)),
        );
    }
    root
}
fn fitted_text(
    value: &str,
    width: f32,
    mut measure: impl FnMut(&str) -> RuntimeResult<f32>,
) -> RuntimeResult<String> {
    // Measure complete prefixes: adding individual glyph advances loses kerning.
    let (mut low, mut high) = (0, value.len());
    let mut fitted = String::new();
    while low <= high {
        let middle = low + (high - low) / 2;
        let mut end = middle;
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        let candidate = format!("{}...", &value[..end]);
        if measure(&candidate)? <= width {
            fitted = candidate;
            low = middle + 1;
        } else {
            if end == 0 {
                break;
            }
            high = end - 1;
        }
    }
    Ok(fitted)
}

unsafe fn draw(
    a: CoreAccess<'_>,
    owner: *mut UObject,
    canvas: *mut UObject,
    channel: u8,
    mut drawing: Drawing,
) -> RuntimeResult<()> {
    let surface = unsafe { Surface::new(a, owner, canvas, TEXTURES.with(Rc::clone))? };
    LAYERS.with(|layers| -> RuntimeResult<()> {
        let mut layers = layers.try_borrow_mut().map_err(|_| invalid())?;
        layers.retain(|layer| layer.owner.live(a));
        if !layers.iter().any(|layer| layer.owner.p == owner && layer.channel == channel) {
            let store = Store::new();
            let signal = store.signal(Drawing::default());
            let model = signal.clone();
            let metrics = HostMetrics::default();
            let ui = Ui::new(store, move || view(&model.get()), metrics.clone());
            layers.push(Layer {
                owner: unsafe { Weak::new(owner) },
                channel,
                ui,
                drawing: signal,
                metrics,
                fitted: Vec::new(),
            });
        }
        let layer = layers
            .iter_mut()
            .find(|layer| layer.owner.p == owner && layer.channel == channel)
            .ok_or_else(invalid)?;
        for text in &mut drawing.text {
            let value = &text.value;
            if !layer.metrics.knows(value, text.font) {
                layer.metrics.learn(value, text.font, unsafe { surface.text_size(a, value, text.font)? });
            }
            if layer.metrics.text_size(value, text.font).0 > text.rect.w {
                if let Some((_, _, _, fitted)) = layer.fitted.iter().find(|(source, font, width, _)| {
                    source == value && *font == text.font && *width == text.rect.w.to_bits()
                }) {
                    text.value = fitted.clone();
                    continue;
                }
                let fitted = fitted_text(value, text.rect.w, |candidate| {
                    if !layer.metrics.knows(candidate, text.font) {
                        layer.metrics.learn(candidate, text.font, unsafe {
                            surface.text_size(a, candidate, text.font)?
                        });
                    }
                    Ok(layer.metrics.text_size(candidate, text.font).0)
                })?;
                if layer.fitted.len() == 128 {
                    layer.fitted.remove(0);
                }
                layer.fitted.push((value.clone(), text.font, text.rect.w.to_bits(), fitted.clone()));
                text.value = fitted;
            }
        }
        layer.ui.resize(drawing.width, drawing.height);
        if layer.drawing.get() != drawing {
            layer.drawing.set(drawing);
        }
        layer.ui.update();
        unsafe { surface.render(a, &layer.ui.draw(), &layer.metrics) }
    })
}
fn text(value: impl Into<String>, x: f32, y: f32, width: f32, height: f32, font: Font, color: Color) -> Text {
    Text { value: value.into(), rect: Rect::new(x, y, width, height), font, color }
}
// PaintColumn skips integral indices until index >= the possibly fractional Pos.
fn rows(position: f32, count: usize, height: f32, row_height: f32) -> Range<usize> {
    let first = (position.max(0.).ceil() as usize).min(count);
    let shown = ((height - 1.).max(0.) / row_height).ceil() as usize;
    first..first.saturating_add(shown).min(count)
}
unsafe fn paint(
    a: CoreAccess<'_>,
    b: &Browser,
    owner: *mut UObject,
    function: *mut UFunction,
    canvas: *mut UObject,
    params: *const u8,
    size: usize,
) -> RuntimeResult<()> {
    let name = name_of(a, function.cast());
    let window = b.windows.iter().find(|w| w.owner.p == owner).ok_or_else(invalid)?;
    let (width, height) = unsafe { (float(a, owner, "WinWidth")?, float(a, owner, "WinHeight")?) };
    let mut drawing = Drawing { width, height, ..Drawing::default() };
    if name == "PaintColumn" {
        let column = unsafe {
            param(a, function, params, size, "Column", "Core.ObjectProperty", size_of::<*mut UObject>())
        }
        .ok_or_else(invalid)?;
        let column = unsafe { column.cast::<*mut UObject>().read_unaligned() };
        if !b.windows.iter().any(|w| w.owner.p == column && w.kind == Kind::Column) {
            return Err(invalid());
        }
        let look = unsafe { link(a, owner, "LookAndFeel")? };
        let top = unsafe { integer(a, look, "ColumnHeadingHeight")? } as f32;
        let bottom = if unsafe { read_boolean(a, owner, "bShowHorizSB")? } {
            unsafe { float(a, look, "Size_ScrollbarWidth")? }.trunc()
        } else {
            0.
        };
        let row_height = unsafe { float(a, owner, "RowHeight")? };
        if row_height < 1. {
            return Err(invalid());
        }
        let count = unsafe { model_count(a, b.root.p)? };
        let scrollbar = unsafe { link(a, owner, "VertSB")? };
        unsafe {
            invoke(
                a,
                scrollbar,
                "SetRange",
                &[
                    ("NewMaxPos", V::F(count as f32 + 1.)),
                    ("NewMaxVisible", V::F(((height - top - bottom) / row_height).trunc())),
                ],
                &[],
                ptr::null_mut(),
            )?;
        }
        let position = unsafe { float(a, scrollbar, "Pos")? };
        unsafe {
            prop(a, owner, "TopRow", "Core.IntProperty", 4)?.cast::<i32>().write_unaligned(position as i32);
        }
        let number = unsafe { integer(a, column, "ColumnNum")? } as usize;
        let field = ["status", "MasterList", "MasterText"][number];
        let (values, _) =
            unsafe { fixed_array(a, b.root.p, field, "Core.StrProperty", size_of::<TArrayRaw>())? };
        let selected = unsafe { integer(a, owner, "SelectedRow")? };
        drawing.width = unsafe { float(a, column, "WinWidth")? };
        for (row, index) in rows(position, count, height - top - bottom, row_height).enumerate() {
            let y = 1. + row as f32 * row_height + top;
            let h = row_height.min((height - bottom - y).max(0.));
            let color = if selected == index as i32 {
                crate::ui_theme::CONTROL
            } else if index % 2 == 0 {
                crate::ui_theme::PANEL
            } else {
                crate::ui_theme::BACKGROUND
            };
            drawing.rectangles.push((Rect::new(0., y, drawing.width, h), color));
            let raw =
                unsafe { values.add(index * size_of::<TArrayRaw>()).cast::<TArrayRaw>().read_unaligned() };
            drawing.text.push(text(
                unsafe { string_value(a, &raw)? },
                4.,
                y,
                (drawing.width - 8.).max(0.),
                h,
                Font::Slot(0),
                if selected == index as i32 { crate::ui_theme::ACCENT } else { crate::ui_theme::TEXT },
            ));
        }
        return unsafe { draw(a, column, canvas, 1, drawing) };
    }
    match window.kind {
        Kind::Browser => unsafe {
            place(a, b.grid.p, Rect::new(28., 96., 584., 318.))?;
            prop(a, b.grid.p, "RowHeight", "Core.FloatProperty", 4)?.cast::<f32>().write_unaligned(20.);
            for column in b.windows.iter().filter(|w| w.kind == Kind::Column) {
                let number = integer(a, column.owner.p, "ColumnNum")? as usize;
                prop(a, column.owner.p, "WinWidth", "Core.FloatProperty", 4)?
                    .cast::<f32>()
                    .write_unaligned([50., 172., 350.][number]);
            }
            let base = declared(a, "HGame.baseFEPage.Paint")?;
            let x = param(a, function, params, size, "X", "Core.FloatProperty", 4)
                .ok_or_else(invalid)?
                .cast::<f32>()
                .read_unaligned();
            let y = param(a, function, params, size, "Y", "Core.FloatProperty", 4)
                .ok_or_else(invalid)?
                .cast::<f32>()
                .read_unaligned();
            crate::ui_vm::invoke_resolved(
                a,
                owner,
                base,
                &[(canvas_arg(a, base)?, V::Obj(canvas)), ("X", V::F(x)), ("Y", V::F(y))],
                &[],
                ptr::null_mut(),
            )?;
            drawing.rectangles.extend([
                (Rect::new(0., 0., width, 414.), crate::ui_theme::BACKGROUND),
                (Rect::new(28., 28., 584., 2.), crate::ui_theme::ACCENT),
            ]);
            drawing.text.push(text(
                "Language browser",
                28.,
                48.,
                584.,
                34.,
                Font::Slot(4),
                crate::ui_theme::ACCENT,
            ));
            let font_slot = prop(a, canvas, "Font", "Core.ObjectProperty", size_of::<*mut UObject>())?
                .cast::<*mut UObject>();
            let color_slot = prop(a, canvas, "DrawColor", "Core.StructProperty", 4)?.cast::<u32>();
            let (font, color) = (font_slot.read_unaligned(), color_slot.read_unaligned());
            draw(a, owner, canvas, 0, drawing)?;
            font_slot.write_unaligned(font);
            color_slot.write_unaligned(color);
            if !b.manager.live(a) {
                return Err(invalid());
            }
            crate::ui_vm::invoke_virtual(
                a,
                b.manager.p,
                "RenderHudItemManager",
                &[
                    ("Canvas", V::Obj(canvas)),
                    ("bMenuMode", V::Bool(false)),
                    ("bFullCutMode", V::Bool(true)),
                    ("bHalfCutMode", V::Bool(false)),
                ],
                &[],
                ptr::null_mut(),
            )?;
            return Ok(());
        },
        Kind::Column => unsafe {
            let grid = b.grid.p;
            let x = param(a, function, params, size, "X", "Core.FloatProperty", 4)
                .ok_or_else(invalid)?
                .cast::<f32>()
                .read_unaligned();
            let y = param(a, function, params, size, "Y", "Core.FloatProperty", 4)
                .ok_or_else(invalid)?
                .cast::<f32>()
                .read_unaligned();
            crate::ui_vm::invoke_virtual(
                a,
                grid,
                "PaintColumn",
                &[("C", V::Obj(canvas)), ("Column", V::Obj(owner)), ("MouseX", V::F(x)), ("MouseY", V::F(y))],
                &[],
                ptr::null_mut(),
            )?;
            let mut active = 0_u32;
            crate::ui_vm::invoke_virtual(a, owner, "IsActive", &[], &[], (&mut active as *mut u32).cast())?;
            let look = link(a, owner, "LookAndFeel")?;
            let top = integer(a, look, "ColumnHeadingHeight")? as f32;
            drawing.rectangles.push((Rect::new(0., 0., width, top), crate::ui_theme::CONTROL));
            drawing.text.push(text(
                read_string(a, owner, "ColumnHeading")?,
                4.,
                0.,
                (width - 8.).max(0.),
                top,
                Font::Slot(0),
                crate::ui_theme::ACCENT,
            ));
        },
        Kind::Grid => unsafe {
            drawing.rectangles.push((Rect::new(0., 0., width, height), crate::ui_theme::PANEL));
            if model_count(a, b.root.p)? == 0 {
                drawing.text.push(text(
                    "No dialogue entries available in this game data.",
                    12.,
                    42.,
                    width - 36.,
                    36.,
                    Font::Slot(1),
                    crate::ui_theme::TEXT,
                ));
            }
        },
        Kind::Client => return Ok(()),
        Kind::Vertical | Kind::Horizontal => unsafe {
            drawing.rectangles.push((Rect::new(0., 0., width, height), crate::ui_theme::BACKGROUND));
            if !read_boolean(a, owner, "bDisabled")? {
                let start = float(a, owner, "ThumbStart")?;
                let r = if window.kind == Kind::Vertical {
                    Rect::new(2., start, (width - 4.).max(0.), float(a, owner, "ThumbHeight")?)
                } else {
                    Rect::new(start, 2., float(a, owner, "ThumbWidth")?, (height - 4.).max(0.))
                };
                drawing.rectangles.push((r, crate::ui_theme::ACCENT));
            }
        },
        Kind::Up | Kind::Down | Kind::Left | Kind::Right => {
            drawing.rectangles.push((Rect::new(0., 0., width, height), crate::ui_theme::CONTROL));
            let symbol = match window.kind {
                Kind::Up => "^",
                Kind::Down => "v",
                Kind::Left => "<",
                _ => ">",
            };
            drawing.text.push(text(
                symbol,
                2.,
                0.,
                (width - 4.).max(0.),
                height,
                Font::Slot(0),
                crate::ui_theme::TEXT,
            ));
        }
    }
    unsafe { draw(a, owner, canvas, 0, drawing) }
}

pub(super) unsafe fn extend_functions(
    a: CoreAccess<'_>,
    functions: &mut Vec<*mut UFunction>,
) -> RuntimeResult<()> {
    let root_paint = unsafe { declared(a, "HGame.FESoundBrowser.Paint")? };
    let after_paint = unsafe { declared(a, "HGame.baseFEPage.AfterPaint")? };
    if !after_paint.is_null() && !functions.contains(&after_paint) {
        functions.push(after_paint);
    }
    ROOT_PAINT.with(|slot| slot.set(root_paint));
    for path in WINDOWS
        .iter()
        .map(|(_, path, _)| *path)
        .chain(["HGame.FELangGrid.PaintColumn", "UWindow.UWindowWindow.AfterPaint"])
    {
        let f = unsafe { declared(a, path)? };
        if !f.is_null() && !functions.contains(&f) {
            functions.push(f);
        }
    }
    Ok(())
}
pub(super) unsafe fn before(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<bool> {
    if function != ROOT_PAINT.with(Cell::get) && BROWSERS.with(|all| all.borrow().is_empty()) {
        return Ok(false);
    }
    let name = name_of(a, function.cast());
    let mut browser = BROWSERS.with(|all| {
        let mut all = all.borrow_mut();
        all.retain(|b| b.root.live(a));
        all.iter().find(|b| b.windows.iter().any(|w| w.owner.p == receiver && w.owner.live(a))).cloned()
    });
    if name == "AfterPaint" {
        if let Some(b) = browser
            && b.root.p == receiver
        {
            b.active.set(false);
        }
        return Ok(false);
    }
    if function == ROOT_PAINT.with(Cell::get) {
        // All rejection is before state changes, callbacks, resource loads or draws.
        if let Some(b) = &browser {
            if unsafe { still_admitted(a, b) }.is_err() {
                b.active.set(false);
                return Ok(false);
            }
            b.active.set(true);
        } else {
            let admitted = match unsafe { admit(a, receiver) } {
                Ok(admitted) => admitted,
                Err(error) => {
                    if std::env::var_os("HP2_UI_DEBUG").is_some() {
                        eprintln!("HP2_UI_LANGUAGE fallback: {error}");
                    }
                    return Ok(false);
                }
            };
            if std::env::var_os("HP2_UI_DEBUG").is_some() {
                eprintln!(
                    "HP2_UI_LANGUAGE admitted entries={} windows={}",
                    unsafe { model_count(a, receiver)? },
                    admitted.windows.len()
                );
            }
            let b = Rc::new(admitted);
            b.active.set(true);
            BROWSERS.with(|all| all.borrow_mut().push(b.clone()));
            browser = Some(b);
        }
    }
    let Some(b) = browser.filter(|b| b.active.get()) else {
        return Ok(false);
    };
    if !b.windows.iter().all(|w| w.owner.live(a) && unsafe { (*w.owner.p).class.cast::<UClass>() } == w.class)
    {
        return Err(invalid());
    }
    let w = b.windows.iter().find(|w| w.owner.p == receiver).ok_or_else(invalid)?;
    if function != w.paint && !(receiver == b.grid.p && name == "PaintColumn") {
        return Ok(false);
    }
    let canvas = unsafe {
        param(
            a,
            function,
            params,
            size,
            canvas_arg(a, function)?,
            "Core.ObjectProperty",
            size_of::<*mut UObject>(),
        )
    }
    .ok_or_else(invalid)?;
    let canvas = unsafe { canvas.cast::<*mut UObject>().read_unaligned() };
    if !live(a, canvas) {
        return Err(invalid());
    }
    unsafe {
        paint(a, &b, receiver, function, canvas, params, size)?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::{fitted_text, rows};
    #[test]
    fn narrow_cells_keep_unicode_boundaries_and_complete_prefix_kerning() {
        let measure =
            |text: &str| Ok(text.chars().count() as f32 * 8. - if text.starts_with("AV") { 4. } else { 0. });
        assert_eq!(fitted_text("AV猫犬XX", 38., measure).unwrap(), "AV...");
        assert_eq!(fitted_text("猫犬鳥犬XX", 40., measure).unwrap(), "猫犬...");
        assert_eq!(fitted_text("猫犬鳥", 10., measure).unwrap(), "");
    }
    #[test]
    fn fractional_scroll_keeps_native_first_row_and_partial_last_row() {
        assert_eq!(rows(1.25, 100, 62., 20.), 2..6);
        assert_eq!(rows(4., 6, 62., 20.), 4..6);
        assert_eq!(rows(0., 0, 62., 20.), 0..0);
    }
}
