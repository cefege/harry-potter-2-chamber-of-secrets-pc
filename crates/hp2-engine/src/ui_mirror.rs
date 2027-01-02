//! Every stock menu page (and the message box) shown through `hp2-ui`.
//!
//! Script controls retain state and execute their own actions. The toolkit supplies flat,
//! readable navigation; collectible cards and map content remain game content.
//! Mirrored control geometry is kept in sync with the visible hit targets.
use std::{cell::RefCell, collections::HashMap, ffi::c_void, rc::Rc};

use hp2_abi::engine::generated::{TArrayRaw, UClass, UFunction, UObject, UProperty};
use hp2_core::{
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    name_owner::FindName,
};
use hp2_ui::{
    BlendMode, ButtonArt, Color, Edges, Fit, Font, ImageButton, Key, PointerButton, Rect, Signal, Size,
    Store, TextAlign, TextMetrics, TextureRef, Ui, button, checkbox, col, image, image_button, label,
    number_input, select, slider,
};

use crate::{
    stock_graphics_menu::{Weak, boolean, children, create_control, field, live, object, prop, read_boolean},
    ui_host::{HostMetrics, Surface, class_name_of, find_class, name_of, read_string},
    ui_vm::{V, invoke},
};

mod folio;
mod language;
mod map;

/// Pages shown through the mirror. Sound/Video has its own hand-written view (`ui_pages`).
const PAGES: &[&str] = &[
    "FEMainPage",
    "FEInGamePage",
    "FEOptionsPage",
    "FEInputPage",
    "FEFolioPage",
    "FEHousepointsPage",
    "FEQuidPage",
    "FEDuelPage",
    "FEChallengesPage",
    "FEMapPage",
    "FECreditsPage",
    "HPMessageBox",
];

#[derive(Clone, Debug, PartialEq)]
enum Item {
    /// `at`: where the stock layout put the text inside the control.
    Label {
        text: String,
        font: u8,
        color: Color,
        at: (f32, f32),
    },
    Check {
        text: String,
        font: u8,
        color: Color,
        checked: bool,
    },
    Slider {
        min: f32,
        max: f32,
        step: f32,
        value: f32,
        caption: String,
        font: u8,
        color: Color,
        at: (f32, f32),
    },
    Combo {
        caption: String,
        font: u8,
        color: Color,
        at: (f32, f32),
        value: String,
        items: Vec<String>,
        edit_w: f32,
        editable: bool,
        edit_color: Color,
    },
    Button {
        art: Box<ImageButton>,
        font: u8,
        color: Color,
    },
    FlatButton {
        text: String,
    },
    Summary {
        text: String,
        clickable: bool,
    },
    Artwork {
        texture: TextureRef,
        fit: Fit,
        blend: BlendMode,
    },
    Wrapped {
        text: String,
        font: u8,
        color: Color,
    },
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    index: i32,
    rect: Rect,
    disabled: bool,
    item: Item,
}

enum Action {
    Click(i32),
    Toggle(i32, bool),
    Slide(i32, f32),
    Pick(i32, usize),
    Edit(i32, String),
}

struct Mirror {
    page: Weak,
    ui: Ui,
    entries: Signal<Vec<Entry>>,
    heading: Signal<&'static str>,
    metrics: HostMetrics,
    queue: Rc<RefCell<Vec<Action>>>,
}

struct Performing;
impl Drop for Performing {
    fn drop(&mut self) {
        PERFORMING.with(|p| p.set(false));
    }
}

thread_local! {
    /// Set while the mirror itself calls stock control functions, which must then run normally.
    static PERFORMING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The classes of the mirrored pages, refreshed when the hooks are installed.
    static PAGE_CLASSES: RefCell<Vec<*mut UClass>> = const { RefCell::new(Vec::new()) };
    static MIRRORS: RefCell<Vec<Mirror>> = const { RefCell::new(Vec::new()) };
    static PREPARED_LAYOUTS: RefCell<Vec<Weak>> = const { RefCell::new(Vec::new()) };
    static TEXTURES: Rc<RefCell<HashMap<String, (*mut UObject, i32)>>> = Rc::new(RefCell::new(HashMap::new()));
}

fn enabled() -> bool {
    std::env::var_os("HP2_STOCK_MENUS").is_none()
}

fn warn(a: CoreAccess<'_>, error: &impl std::fmt::Display) {
    if let Ok(category) = a.intern_str("Warning", FindName::Add) {
        let _ = a.emit_log(
            category,
            &format!("Rust menu mirror: {error}").chars().map(u32::from).collect::<Vec<_>>(),
        );
    }
}

// ---- reading stock controls ---------------------------------------------------------------

unsafe fn f32_of(a: CoreAccess<'_>, o: *mut UObject, name: &str) -> f32 {
    unsafe { prop(a, o, name, "Core.FloatProperty", 4) }
        .map(|p| unsafe { p.cast::<f32>().read_unaligned() })
        .unwrap_or(0.)
}
unsafe fn i32_of(a: CoreAccess<'_>, o: *mut UObject, name: &str) -> i32 {
    unsafe { prop(a, o, name, "Core.IntProperty", 4) }
        .map(|p| unsafe { p.cast::<i32>().read_unaligned() })
        .unwrap_or(0)
}
unsafe fn u8_of(a: CoreAccess<'_>, o: *mut UObject, name: &str) -> u8 {
    unsafe { prop(a, o, name, "Core.ByteProperty", 1) }.map(|p| unsafe { p.read() }).unwrap_or(0)
}
unsafe fn bool_of(a: CoreAccess<'_>, o: *mut UObject, name: &str) -> bool {
    unsafe { read_boolean(a, o, name) }.unwrap_or(false)
}
unsafe fn color_of(a: CoreAccess<'_>, o: *mut UObject, name: &str) -> Color {
    unsafe { prop(a, o, name, "Core.StructProperty", 4) }
        .map(|p| unsafe { p.cast::<[u8; 4]>().read_unaligned() })
        .map(|c| Color(c[0], c[1], c[2], 255))
        .unwrap_or(Color::WHITE)
}
unsafe fn string_of(a: CoreAccess<'_>, o: *mut UObject, name: &str) -> String {
    unsafe { read_string(a, o, name) }.unwrap_or_default()
}
unsafe fn object_of(a: CoreAccess<'_>, o: *mut UObject, name: &str) -> *mut UObject {
    unsafe { object(a, o, name) }.unwrap_or(std::ptr::null_mut())
}
unsafe fn region_of(a: CoreAccess<'_>, o: *mut UObject, name: &str) -> [i32; 4] {
    unsafe { prop(a, o, name, "Core.StructProperty", 16) }
        .map(|p| unsafe { p.cast::<[i32; 4]>().read_unaligned() })
        .unwrap_or_default()
}

fn align_of(value: u8) -> TextAlign {
    match value {
        1 => TextAlign::Right,
        2 => TextAlign::Center,
        _ => TextAlign::Left,
    }
}

unsafe fn is(a: CoreAccess<'_>, o: *mut UObject, class: &str) -> bool {
    a.native_class(class).is_ok_and(|c| unsafe { hp2_core::object_model::is_a(o.cast(), c.cast()) })
}

/// The art a stock `UWindowButton` draws for one state.
unsafe fn button_art(
    a: CoreAccess<'_>,
    button: *mut UObject,
    texture: &str,
    region: &str,
    w: f32,
    h: f32,
) -> Option<ButtonArt> {
    let tex = unsafe { object_of(a, button, texture) };
    if tex.is_null() {
        return None;
    }
    let offset = unsafe { (f32_of(a, button, "ImageX"), f32_of(a, button, "ImageY")) };
    let texture = TextureRef(format!("#{}", unsafe { (*tex).index }));
    if unsafe { bool_of(a, button, "bUseRegion") } {
        let r = unsafe { region_of(a, button, region) };
        let scale = unsafe { f32_of(a, button, "RegionScale") };
        let scale = if scale > 0. { scale } else { 1. };
        return Some(ButtonArt {
            texture,
            fit: Fit::Region(r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32),
            offset,
            size: Some((r[2] as f32 * scale, r[3] as f32 * scale)),
        });
    }
    if unsafe { bool_of(a, button, "bStretched") } {
        return Some(ButtonArt { texture, fit: Fit::Stretch, offset, size: Some((w, h)) });
    }
    Some(ButtonArt { texture, fit: Fit::Native, offset, size: None })
}

/// Reads one stock control. `None` for classes the mirror does not handle.
unsafe fn read_item(a: CoreAccess<'_>, o: *mut UObject, w: f32, h: f32, flat: bool) -> Option<Item> {
    let font = || unsafe { i32_of(a, o, "Font") }.clamp(0, 9) as u8;
    let color = || unsafe { color_of(a, o, "TextColor") };
    let text = || unsafe { string_of(a, o, "Text") };
    let at = || unsafe { (f32_of(a, o, "TextX"), f32_of(a, o, "TextY")) };
    unsafe {
        if is(a, o, "UWindow.UWindowLabelControl") {
            return Some(Item::Label { text: text(), font: font(), color: color(), at: at() });
        }
        if is(a, o, "UWindow.UWindowCheckbox") {
            return Some(Item::Check {
                text: text(),
                font: font(),
                color: color(),
                checked: bool_of(a, o, "bChecked"),
            });
        }
        if is(a, o, "UWindow.UWindowHSliderControl") {
            return Some(Item::Slider {
                min: f32_of(a, o, "MinValue"),
                max: f32_of(a, o, "MaxValue"),
                step: i32_of(a, o, "Step") as f32,
                value: f32_of(a, o, "Value"),
                caption: text(),
                font: font(),
                color: color(),
                at: at(),
            });
        }
        if is(a, o, "UWindow.UWindowComboControl") {
            let edit = object_of(a, o, "EditBox");
            let list = object_of(a, o, "List");
            let mut items = Vec::new();
            if live(a, list) {
                let mut item = object_of(a, object_of(a, list, "Items"), "Next");
                while live(a, item) && items.len() < 64 {
                    items.push(string_of(a, item, "Value"));
                    item = object_of(a, item, "Next");
                }
            }
            let value = if live(a, edit) { string_of(a, edit, "Value") } else { String::new() };
            let edit_color = if live(a, edit) { color_of(a, edit, "TextColor") } else { Color::WHITE };
            return Some(Item::Combo {
                caption: text(),
                font: font(),
                color: color(),
                at: at(),
                value,
                items,
                edit_w: f32_of(a, o, "EditBoxWidth"),
                editable: bool_of(a, o, "bCanEdit"),
                edit_color,
            });
        }
        if is(a, o, "UWindow.UWindowButton") {
            let raised = class_name_of(a, o) == "HPMenuRaisedButton";
            let over_color = bool_of(a, o, "bColorOver").then(|| color_of(a, o, "OverColor"));
            let original_text = text();
            let pad_text = hp2_platform::game_controller::active()
                .then(|| hp2_platform::game_controller::button_labels(&original_text))
                .flatten();
            if flat {
                return Some(Item::FlatButton { text: pad_text.unwrap_or(original_text) });
            }
            let text_pos = pad_text.is_none().then(|| (f32_of(a, o, "TextX"), f32_of(a, o, "TextY")));
            let art = ImageButton {
                up: button_art(a, o, "UpTexture", "UpRegion", w, h),
                over: button_art(a, o, "OverTexture", "OverRegion", w, h),
                down: button_art(a, o, "DownTexture", "DownRegion", w, h),
                disabled: button_art(a, o, "DisabledTexture", "DisabledRegion", w, h),
                text: pad_text.unwrap_or(original_text),
                over_color,
                shadow: bool_of(a, o, "bShadowText"),
                text_align: align_of(u8_of(a, o, "Align")),
                text_inset: if raised { i32_of(a, o, "textOffsetX") as f32 } else { 0. },
                // The stock layout (its own BeforePaint or the page) already placed the caption.
                text_pos,
            };
            return Some(Item::Button { art: Box::new(art), font: font(), color: color() });
        }
    }
    None
}

const PAUSE_COUNTERS: [(&str, &str); 6] = [
    ("BeansButton", "Beans"),
    ("HousepointsButton", "House points"),
    ("PotionsButton", "Wiggenweld potions"),
    ("FMucusButton", "Flobberworm mucus"),
    ("WBarkButton", "Wiggentree bark"),
    ("SecretsButton", "Secrets"),
];
const PAUSE_ACTIONS: [(&str, &str); 8] = [
    ("BackPageButton", "Resume"),
    ("SoundVideoButton", "Options"),
    ("FolioButton", "Wizard cards"),
    ("MapButton", "Map"),
    ("QuidditchButton", "Quidditch"),
    ("DuelButton", "Wizard duelling"),
    ("ChallengesButton", "Challenges"),
    ("QuitButton", "Quit"),
];

unsafe fn place(a: CoreAccess<'_>, control: *mut UObject, rect: Rect) -> RuntimeResult<()> {
    for (name, value) in
        [("WinLeft", rect.x), ("WinTop", rect.y), ("WinWidth", rect.w), ("WinHeight", rect.h)]
    {
        unsafe { prop(a, control, name, "Core.FloatProperty", 4)?.cast::<f32>().write_unaligned(value) };
    }
    Ok(())
}

/// Unlike `prop`, this validates fixed arrays against the complete instance layout.
unsafe fn fixed_array(
    a: CoreAccess<'_>,
    page: *mut UObject,
    name: &str,
    kind: &str,
    element_width: usize,
) -> RuntimeResult<(*const u8, usize)> {
    let class = unsafe { (*page).class.cast::<UClass>() };
    let property =
        unsafe { a.find_field(class.cast(), a.intern_str(name, FindName::Find)?, a.native_class(kind)?) }
            .cast::<UProperty>();
    let invalid = || RuntimeError::new(&format!("Menu array has an invalid layout: {name}"));
    if property.is_null() {
        return Err(invalid());
    }
    let (offset, count, width, size) = unsafe {
        ((*property).offset, (*property).array_dim, (*property).element_size, (*class).properties_size)
    };
    let offset = usize::try_from(offset).map_err(|_| invalid())?;
    let count = usize::try_from(count).map_err(|_| invalid())?;
    let size = usize::try_from(size).map_err(|_| invalid())?;
    if count == 0
        || usize::try_from(width).ok() != Some(element_width)
        || count.checked_mul(element_width).and_then(|n| offset.checked_add(n)).is_none_or(|end| end > size)
    {
        return Err(invalid());
    }
    Ok((unsafe { page.cast::<u8>().add(offset) }, count))
}

unsafe fn object_array(
    a: CoreAccess<'_>,
    page: *mut UObject,
    name: &str,
) -> RuntimeResult<(*const u8, usize)> {
    unsafe { fixed_array(a, page, name, "Core.ObjectProperty", size_of::<*mut UObject>()) }
}

/// AddText stores complete lines in [Tail, Head); Text is the current partial line.
unsafe fn wrapped_text(a: CoreAccess<'_>, control: *mut UObject) -> RuntimeResult<String> {
    let (data, count) =
        unsafe { fixed_array(a, control, "TextArea", "Core.StrProperty", size_of::<TArrayRaw>())? };
    let invalid = || RuntimeError::new("Invalid wrapped menu text buffer");
    let capacity = usize::try_from(unsafe { i32_of(a, control, "BufSize") }).map_err(|_| invalid())?;
    let head = usize::try_from(unsafe { i32_of(a, control, "Head") }).map_err(|_| invalid())?;
    let mut line = usize::try_from(unsafe { i32_of(a, control, "Tail") }).map_err(|_| invalid())?;
    if capacity == 0 || capacity > count || head >= capacity || line >= capacity {
        return Err(invalid());
    }
    let mut text = String::new();
    while line != head {
        let value = unsafe { data.add(line * size_of::<TArrayRaw>()).cast::<TArrayRaw>().read_unaligned() };
        if value.num < 0 || value.num > 4096 || (value.num > 0 && value.data.is_null()) {
            return Err(invalid());
        }
        if !text.is_empty() {
            text.push('\n');
        }
        if value.num > 0 {
            let units = unsafe { std::slice::from_raw_parts(value.data.cast::<u32>(), value.num as usize) };
            text.extend(units.iter().take_while(|&&c| c != 0).filter_map(|&c| char::from_u32(c)));
        }
        line = (line + 1) % capacity;
    }
    let partial = unsafe { read_string(a, control, "Text")? };
    if !partial.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&partial);
    }
    Ok(text)
}

unsafe fn layout_rich_page(a: CoreAccess<'_>, page: *mut UObject, class: &str) -> RuntimeResult<()> {
    unsafe {
        // These retail pages create their title as a local label at y=40.
        // The shared frame owns that title now; the other labels remain content.
        for (child, _) in children(a, page) {
            if is(a, child, "UWindow.UWindowLabelControl") && f32_of(a, child, "WinTop") == 40. {
                boolean(a, child, "bWindowVisible", false)?;
            }
        }
        let arrays: &[(&str, f32, f32, f32, f32)] = match class {
            "FEQuidPage" => &[
                ("matchLabel", 0., 0., 184., 24.),
                ("myCrests", 4., 26., 32., 32.),
                ("opponentCrests", 42., 26., 32., 32.),
                ("startGameButtons", 84., 28., 100., 30.),
                ("myScores", 4., 60., 32., 20.),
                ("opponentScores", 42., 60., 32., 20.),
                ("myPoints", 84., 64., 100., 20.),
            ],
            "FEDuelPage" => &[("rankingButtons", 0., 0., 388., 24.), ("lockedButtons", 0., 0., 388., 24.)],
            "FEChallengesPage" => {
                &[("NameButtons", 0., 0., 264., 34.), ("ScoreButtons", 280., 0., 108., 34.)]
            }
            _ => return Ok(()),
        };
        for &(name, dx, dy, width, height) in arrays {
            let (data, count) = object_array(a, page, name)?;
            for row in 0..count {
                let control =
                    data.add(row * size_of::<*mut UObject>()).cast::<*mut UObject>().read_unaligned();
                if !live(a, control) {
                    continue;
                }
                let (x, y) = if class == "FEQuidPage" {
                    (224. + (row % 2) as f32 * 204., 112. + (row / 2) as f32 * 96.)
                } else {
                    (224., 112. + row as f32 * if class == "FEDuelPage" { 28. } else { 56. })
                };
                place(a, control, Rect::new(x + dx, y + dy, width, height))?;
            }
        }
        if class == "FEChallengesPage" {
            let none = object(a, page, "NoneWonLabel")?;
            if live(a, none) {
                place(a, none, Rect::new(224., 112., 388., 36.))?;
            }
        }
    }
    Ok(())
}

unsafe fn layout_keys(
    a: CoreAccess<'_>,
    page: *mut UObject,
    names: (&str, &str),
    rect: Rect,
    label_width: f32,
) -> RuntimeResult<()> {
    let (labels, count) = unsafe { object_array(a, page, names.0)? };
    let (buttons, button_count) = unsafe { object_array(a, page, names.1)? };
    if count != button_count {
        return Err(RuntimeError::new("Menu key-label and button arrays differ"));
    }
    let mut y = rect.y;
    for i in 0..count {
        let button =
            unsafe { buttons.add(i * size_of::<*mut UObject>()).cast::<*mut UObject>().read_unaligned() };
        if !live(a, button) {
            continue;
        }
        let label =
            unsafe { labels.add(i * size_of::<*mut UObject>()).cast::<*mut UObject>().read_unaligned() };
        if !live(a, label) {
            return Err(RuntimeError::new("Menu key button has no live label"));
        }
        unsafe {
            place(a, label, Rect::new(rect.x, y, label_width, rect.h))?;
            place(a, button, Rect::new(rect.x + label_width, y, rect.w - label_width, rect.h))?;
        }
        y += 26.;
    }
    Ok(())
}

/// Run after all Created observers: the input extension adds controls of its own.
unsafe fn prepare_layout(a: CoreAccess<'_>, page: *mut UObject, class: &str) -> RuntimeResult<()> {
    match class {
        "FEFolioPage" => return unsafe { folio::layout(a, page) },
        "FEMapPage" => {
            unsafe {
                map::layout(a, page)?;
                place(a, object(a, page, "StatusBarTextWindow")?, Rect::new(224., 420., 388., 48.))?;
            }
            return Ok(());
        }
        "FEQuidPage" | "FEDuelPage" | "FEChallengesPage" | "FEHousepointsPage" => {
            return unsafe { layout_rich_page(a, page, class) };
        }
        _ => {}
    }
    if !matches!(class, "FEInputPage" | "FECreditsPage") {
        return Ok(());
    }
    if PREPARED_LAYOUTS.with(|pages| {
        let mut pages = pages.borrow_mut();
        pages.retain(|p| p.live(a));
        pages.iter().any(|p| p.p == page)
    }) {
        return Ok(());
    }
    unsafe {
        if class == "FEInputPage" {
            for name in [
                "MiscLabel",
                "InGame_Label",
                "InQuidditch_Label",
                "InWizardDuel_Label",
                "MouseHiLabel",
                "MouseLoLabel",
            ] {
                let control = object(a, page, name)?;
                if live(a, control) {
                    boolean(a, control, "bWindowVisible", false)?;
                }
            }
            place(a, object(a, page, "MouseSensitivityLabel")?, Rect::new(28., 112., 152., 24.))?;
            place(a, object(a, page, "SensitivitySlider")?, Rect::new(180., 112., 148., 24.))?;
            let (number, smoothing) = crate::stock_input_menu::layout_controls(a, page)
                .ok_or_else(|| RuntimeError::new("Key bindings extension controls are unavailable"))?;
            place(a, number, Rect::new(28., 138., 300., 24.))?;
            prop(a, number, "EditBoxWidth", "Core.FloatProperty", 4)?.cast::<f32>().write_unaligned(148.);
            for (row, control) in
                [object(a, page, "MouseInvertCheck")?, smoothing, object(a, page, "InvertBroomCheck")?]
                    .into_iter()
                    .enumerate()
            {
                if live(a, control) {
                    place(a, control, Rect::new(28., 164. + row as f32 * 26., 300., 24.))?;
                }
            }
            // Gameplay owns these settings; keep the controls alive for their stock handlers.
            for name in ["AutoCenterCamCheck", "AutoJumpCheck", "AutoDrinkPotionCheck"] {
                let control = object(a, page, name)?;
                if live(a, control) {
                    boolean(a, control, "bWindowVisible", false)?;
                }
            }
            layout_keys(
                a,
                page,
                ("InGame_KeyNames", "InGame_KeyButtons"),
                Rect::new(348., 112., 264., 24.),
                100.,
            )?;
            layout_keys(
                a,
                page,
                ("InQuidditch_KeyNames", "InQuidditch_KeyButtons"),
                Rect::new(28., 320., 300., 24.),
                136.,
            )?;
            layout_keys(
                a,
                page,
                ("InWizardDuel_KeyNames", "InWizardDuel_KeyButtons"),
                Rect::new(28., 346., 300., 24.),
                136.,
            )?;
        } else {
            place(a, object(a, page, "CreditsTextWindow")?, Rect::new(224., 112., 388., 280.))?;
            let mut back = object(a, page, "BackPageButton")?;
            if !live(a, back) {
                let button = find_class(a, "UWindow.UWindowButton")?
                    .ok_or_else(|| RuntimeError::new("Credits Back button class is unavailable"))?;
                back = create_control(
                    a,
                    page,
                    button,
                    crate::ui_theme::NAV_X,
                    crate::ui_theme::BACK_Y,
                    crate::ui_theme::NAV_W,
                    crate::ui_theme::NAV_H,
                )?;
                prop(a, page, "BackPageButton", "Core.ObjectProperty", size_of::<*mut UObject>())?
                    .cast::<*mut UObject>()
                    .write_unaligned(back);
                boolean(a, back, "bWindowVisible", true)?;
                boolean(a, back, "bAcceptsFocus", true)?;
                invoke(a, back, "SetText", &[("NewText", V::S("Back"))], &[], std::ptr::null_mut())?;
            }
        }
    }
    PREPARED_LAYOUTS.with(|pages| pages.borrow_mut().push(unsafe { Weak::new(page) }));
    Ok(())
}

unsafe fn layout_modal(a: CoreAccess<'_>, page: *mut UObject) -> RuntimeResult<()> {
    unsafe {
        place(a, page, Rect::new(140., 153., 360., 174.))?;
        let message = object(a, page, "message")?;
        place(a, message, Rect::new(16., 12., 328., 72.))?;
        prop(a, message, "TextColor", "Core.StructProperty", 4)?.cast::<[u8; 4]>().write_unaligned([
            crate::ui_theme::TEXT.0,
            crate::ui_theme::TEXT.1,
            crate::ui_theme::TEXT.2,
            255,
        ]);
        prop(a, message, "Font", "Core.IntProperty", 4)?.cast::<i32>().write_unaligned(1);
        let first = object(a, page, "button1")?;
        let second = object(a, page, "button2")?;
        if live(a, first) {
            place(a, first, Rect::new(16., 92., 328., 30.))?;
        }
        if live(a, second) {
            place(a, second, Rect::new(16., if live(a, first) { 128. } else { 92. }, 328., 30.))?;
        }
    }
    Ok(())
}

fn page_heading(a: CoreAccess<'_>, page: *mut UObject) -> &'static str {
    crate::retail_frontend::heading(a, page).unwrap_or_else(|| match class_name_of(a, page).as_str() {
        "FEInGamePage" => {
            if crate::retail_frontend::pause_options_open(a, page) {
                "Options"
            } else {
                "Paused"
            }
        }
        "FEInputPage" => "Key bindings",
        "FEOptionsPage" => "Options",
        "FEFolioPage" => "Wizard cards",
        "FEHousepointsPage" => "House points",
        "FEQuidPage" => "Quidditch",
        "FEDuelPage" => "Wizard duelling",
        "FEChallengesPage" => "Challenges",
        "FEMapPage" => "Map",
        "FECreditsPage" => "Credits",
        _ => "",
    })
}

/// The page's known controls, in paint order.
unsafe fn snapshot(a: CoreAccess<'_>, page: *mut UObject) -> RuntimeResult<Vec<Entry>> {
    let class = class_name_of(a, page);
    unsafe { prepare_layout(a, page, &class)? };
    let pause = class == "FEInGamePage";
    let options = pause && crate::retail_frontend::pause_options_open(a, page);
    let back = unsafe { object_of(a, page, "BackPageButton") };
    let counters = PAUSE_COUNTERS.map(|(field, text)| {
        (if pause { unsafe { object_of(a, page, field) } } else { std::ptr::null_mut() }, text)
    });
    let actions = PAUSE_ACTIONS.map(|(field, text)| {
        (if pause { unsafe { object_of(a, page, field) } } else { std::ptr::null_mut() }, text)
    });
    let mut out = Vec::new();
    if class == "FEMapPage" {
        unsafe {
            map::append(a, page, &mut out)?;
        }
    }
    for (child, _) in unsafe { children(a, page) } {
        let visible = unsafe { bool_of(a, child, "bWindowVisible") };
        let counter = counters.iter().position(|(control, _)| *control == child);
        if !visible && counter.is_none() {
            continue;
        }
        if class == "FEMainPage" && child == back {
            continue;
        }
        let mut rect = unsafe {
            Rect::new(
                f32_of(a, child, "WinLeft"),
                f32_of(a, child, "WinTop"),
                f32_of(a, child, "WinWidth"),
                f32_of(a, child, "WinHeight"),
            )
        };
        if let Some(row) = counter {
            let text = counters[row].1.to_owned();
            rect = Rect::new(
                crate::ui_theme::CONTENT_X,
                112. + row as f32 * 40.,
                crate::ui_theme::CONTENT_W,
                34.,
            );
            // Retail's Secrets helper centers at WinLeft+50, WinTop+58.
            // This read-only control does not supply the toolkit's hit geometry.
            let native_rect = if row == 5 { Rect::new(510., 271., 102., 34.) } else { rect };
            unsafe { place(a, child, native_rect)? };
            out.push(Entry {
                index: unsafe { (*child).index },
                rect,
                disabled: false,
                item: Item::Summary { text, clickable: row == 1 && visible },
            });
            continue;
        }
        let custom_caption = if class == "FEFolioPage" {
            unsafe { folio::flat_caption(a, page, child) }
        } else if class == "FEMapPage" {
            unsafe { map::flat_caption(a, page, child) }
        } else if class == "FEQuidPage" {
            let (buttons, count) = unsafe { object_array(a, page, "startGameButtons")? };
            (0..count).find(|&i| unsafe { buttons.add(i * size_of::<*mut UObject>()).cast::<*mut UObject>().read_unaligned() } == child)
                .map(|i| format!("Play match {}", i + 1))
        } else {
            None
        };
        let flat = custom_caption.is_some()
            || child == back
            || matches!(
                class.as_str(),
                "FEMainPage"
                    | "FEInGamePage"
                    | "FEOptionsPage"
                    | "FEInputPage"
                    | "FECreditsPage"
                    | "FEDuelPage"
                    | "FEChallengesPage"
                    | "HPMessageBox"
            );
        let item = if unsafe { is(a, child, "UWindow.UWindowWrappedTextArea") } {
            Some(Item::Wrapped {
                text: unsafe { wrapped_text(a, child)? },
                font: 1,
                color: crate::ui_theme::TEXT,
            })
        } else {
            unsafe { read_item(a, child, rect.w, rect.h, flat) }
        };
        let Some(mut item) = item else { continue };
        if let (Some(caption), Item::FlatButton { text }) = (custom_caption, &mut item) {
            *text = caption;
        }
        if let Item::FlatButton { text } = &mut item {
            if pause
                && !options
                && let Some(row) = actions.iter().position(|(control, _)| *control == child)
            {
                *text = actions[row].1.to_owned();
                rect = Rect::new(
                    crate::ui_theme::NAV_X,
                    112. + row as f32 * 36.,
                    crate::ui_theme::NAV_W,
                    crate::ui_theme::NAV_H,
                );
            } else if child == back || text == "Back" {
                *text = "Back".to_owned();
                rect = Rect::new(
                    crate::ui_theme::NAV_X,
                    crate::ui_theme::BACK_Y,
                    crate::ui_theme::NAV_W,
                    crate::ui_theme::NAV_H,
                );
            } else if text.is_empty() {
                *text = unsafe { string_of(a, child, "ToolTipString") };
            }
            unsafe { place(a, child, rect)? };
        }
        match &mut item {
            Item::Label { color, .. }
            | Item::Check { color, .. }
            | Item::Slider { color, .. }
            | Item::Wrapped { color, .. } => *color = crate::ui_theme::TEXT,
            Item::Combo { color, edit_color, .. } => {
                *color = crate::ui_theme::TEXT;
                *edit_color = crate::ui_theme::TEXT;
            }
            _ => {}
        }
        if matches!(class.as_str(), "FEQuidPage" | "FEDuelPage" | "FEChallengesPage" | "HPMessageBox")
            && let Item::Label { font, at, .. } = &mut item
        {
            *font = 1;
            *at = (0., 0.);
        }
        if class == "FEMapPage"
            && let Item::Button { art, .. } = &mut item
        {
            for state in [&mut art.up, &mut art.over, &mut art.down, &mut art.disabled].into_iter().flatten()
            {
                state.fit = Fit::Stretch;
                state.size = Some((rect.w, rect.h));
                state.offset.0 *= 388. / 640.;
                state.offset.1 *= 388. / 640.;
            }
        }
        if class == "FEQuidPage"
            && let Item::Button { art, .. } = &mut item
        {
            for state in [&mut art.up, &mut art.over, &mut art.down, &mut art.disabled].into_iter().flatten()
            {
                state.fit = Fit::Stretch;
                state.size = Some((rect.w, rect.h));
            }
        }
        if class == "FEInputPage" {
            match &mut item {
                Item::Label { font, at, .. }
                | Item::Slider { font, at, .. }
                | Item::Combo { font, at, .. } => {
                    *font = 1;
                    *at = (0., 0.);
                }
                Item::Check { font, .. } => *font = 1,
                _ => {}
            }
        }
        let disabled = unsafe { bool_of(a, child, "bDisabled") };
        out.push(Entry { index: unsafe { (*child).index }, rect, disabled, item });
    }
    if class == "FEFolioPage" {
        unsafe {
            folio::append(a, page, &mut out)?;
        }
    }
    Ok(out)
}

// ---- the view -------------------------------------------------------------------------------

fn view(
    entries: &[Entry],
    heading: &str,
    modal: bool,
    queue: &Rc<RefCell<Vec<Action>>>,
    metrics: &HostMetrics,
) -> hp2_ui::Node {
    let mut root = if modal {
        col().width(Size::Px(360.)).height(Size::Px(174.)).background(crate::ui_theme::PANEL).child(
            col().at(0., 0.).width(Size::Px(360.)).height(Size::Px(2.)).background(crate::ui_theme::ACCENT),
        )
    } else {
        crate::ui_theme::frame(heading)
    };
    for e in entries {
        let r = e.rect;
        let key = format!("{heading}:c{}", e.index);
        let index = e.index;
        let push = |action: Action| {
            let queue = queue.clone();
            move || queue.borrow_mut().push(action_clone(&action))
        };
        let node = match &e.item {
            Item::Artwork { texture, fit, blend } => image(texture.clone(), *fit)
                .blend(*blend)
                .at(r.x, r.y)
                .width(Size::Px(r.w))
                .height(Size::Px(r.h)),
            Item::Wrapped { text, font, color } => {
                let font = Font::Slot(*font);
                let mut group = col().at(r.x, r.y).width(Size::Px(r.w)).height(Size::Px(r.h));
                let line_height = metrics.text_size("Mg", font).1.max(1.);
                for (line, text) in wrap_lines(text, r.w, font, metrics).into_iter().enumerate() {
                    if (line + 1) as f32 * line_height > r.h {
                        break;
                    }
                    group = group.child(
                        label(&text)
                            .font(font)
                            .color(*color)
                            .at(0., line as f32 * line_height)
                            .width(Size::Px(r.w))
                            .height(Size::Px(line_height)),
                    );
                }
                group
            }
            Item::FlatButton { text } => button(text)
                .font(if heading == "Key bindings" && text != "Back" { Font::Slot(0) } else { Font::Bold })
                .color(crate::ui_theme::TEXT)
                .text_align(TextAlign::Left)
                .padding(Edges { left: 12., ..Edges::default() })
                .on_click(push(Action::Click(index)))
                .at(r.x, r.y)
                .width(Size::Px(r.w))
                .height(Size::Px(r.h)),
            Item::Summary { text, clickable } => {
                if *clickable {
                    button(text)
                        .font(Font::Bold)
                        .color(crate::ui_theme::TEXT)
                        .text_align(TextAlign::Left)
                        .padding(Edges { left: 12., ..Edges::default() })
                        .on_click(push(Action::Click(index)))
                        .at(r.x, r.y)
                        .width(Size::Px(r.w))
                        .height(Size::Px(r.h))
                } else {
                    col()
                        .at(r.x, r.y)
                        .width(Size::Px(r.w))
                        .height(Size::Px(r.h))
                        .background(crate::ui_theme::PANEL)
                        .child(
                            label(text)
                                .font(Font::Bold)
                                .color(crate::ui_theme::TEXT)
                                .at(12., 0.)
                                .width(Size::Px(r.w - 24.))
                                .height(Size::Px(r.h)),
                        )
                }
            }
            Item::Label { text, font, color, at } => {
                let node = label(text).font(Font::Slot(*font)).color(*color).at(r.x + at.0, r.y + at.1);
                if heading == "Key bindings" { node.height(Size::Px(r.h)) } else { node }
            }
            Item::Check { text, font, color, checked } => {
                let q = queue.clone();
                let bindings = heading == "Key bindings";
                if bindings {
                    root = root.child(
                        label(text).font(Font::Slot(*font)).color(*color).at(r.x, r.y).height(Size::Px(r.h)),
                    );
                }
                checkbox(if bindings { "" } else { text }, *checked, move |on| {
                    q.borrow_mut().push(Action::Toggle(index, on))
                })
                .font(Font::Slot(*font))
                .color(*color)
                .at(if bindings { r.x + r.w - 148. } else { r.x }, r.y)
                .width(Size::Px(if bindings { 148. } else { r.w }))
                .height(Size::Px(r.h.max(18.)))
            }
            Item::Slider { min, max, step, value, caption, font, color, at } => {
                let q = queue.clone();
                let x0 = r.x + r.w - 148.;
                let mut group = col().at(0., 0.);
                if !caption.is_empty() {
                    group = group.child(
                        label(caption).font(Font::Slot(*font)).color(*color).at(r.x + at.0, r.y + at.1),
                    );
                }
                root = root.child(group);
                slider(*min, *max, step.max(0.), *value, move |v| {
                    q.borrow_mut().push(Action::Slide(index, v))
                })
                .at(x0, r.y)
                .width(Size::Px(148.))
                .height(Size::Px(24.))
            }
            Item::Combo { caption, font, color, at, value, items, edit_w, editable, edit_color } => {
                let box_x = r.x + r.w - edit_w;
                if !caption.is_empty() {
                    let node =
                        label(caption).font(Font::Slot(*font)).color(*color).at(r.x + at.0, r.y + at.1);
                    root =
                        root.child(if heading == "Key bindings" { node.height(Size::Px(r.h)) } else { node });
                }
                if *editable {
                    let q = queue.clone();
                    let current: f32 = value.trim().parse().unwrap_or(0.);
                    number_input(
                        current,
                        f32::MIN,
                        f32::MAX,
                        value.split_once('.').map_or(0, |(_, f)| f.len()).max(1),
                        move |v| q.borrow_mut().push(Action::Edit(index, trim_number(v))),
                    )
                    .font(Font::Slot(*font))
                    .color(*edit_color)
                    .at(box_x, r.y)
                    .width(Size::Px(*edit_w))
                    .height(Size::Px(24.))
                } else {
                    let q = queue.clone();
                    let mut shown = items.clone();
                    let selected = shown.iter().position(|i| i == value).unwrap_or_else(|| {
                        shown.push(value.clone());
                        shown.len() - 1
                    });
                    let count = items.len();
                    select(&shown, selected, move |i| {
                        if i < count {
                            q.borrow_mut().push(Action::Pick(index, i));
                        }
                    })
                    .font(Font::Slot(*font))
                    .color(*edit_color)
                    .at(box_x, r.y)
                    .width(Size::Px(*edit_w))
                    .height(Size::Px(24.))
                }
            }
            Item::Button { art, font, color } => image_button((**art).clone())
                .font(Font::Slot(*font))
                .color(*color)
                .on_click(push(Action::Click(index)))
                .at(r.x, r.y)
                .width(Size::Px(r.w))
                .height(Size::Px(r.h)),
        };
        root = root.child(node.key(&key).disabled(e.disabled));
    }
    root
}

fn wrap_lines(text: &str, width: f32, font: Font, metrics: &HostMetrics) -> Vec<String> {
    let mut lines = Vec::new();
    let space = metrics.text_size(" ", font).0;
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut used = 0.;
        for word in paragraph.split_whitespace() {
            let word_width = metrics.text_size(word, font).0;
            if !line.is_empty() && used + space + word_width > width {
                lines.push(std::mem::take(&mut line));
                used = 0.;
            }
            if word_width > width {
                for ch in word.chars() {
                    let glyph = ch.to_string();
                    let glyph_width = metrics.text_size(&glyph, font).0;
                    if !line.is_empty() && used + glyph_width > width {
                        lines.push(std::mem::take(&mut line));
                        used = 0.;
                    }
                    line.push(ch);
                    used += glyph_width;
                }
            } else {
                if !line.is_empty() {
                    line.push(' ');
                    used += space;
                }
                line.push_str(word);
                used += word_width;
            }
        }
        lines.push(line);
    }
    lines
}

fn action_clone(action: &Action) -> Action {
    match action {
        Action::Click(i) => Action::Click(*i),
        Action::Toggle(i, on) => Action::Toggle(*i, *on),
        Action::Slide(i, v) => Action::Slide(*i, *v),
        Action::Pick(i, n) => Action::Pick(*i, *n),
        Action::Edit(i, t) => Action::Edit(*i, t.clone()),
    }
}

fn trim_number(value: f32) -> String {
    let text = format!("{value:.2}");
    let trimmed = text.trim_end_matches('0');
    if trimmed.ends_with('.') { format!("{trimmed}0") } else { trimmed.to_owned() }
}

// ---- hooks --------------------------------------------------------------------------------------

fn is_mirrored(a: CoreAccess<'_>, receiver: *mut UObject) -> bool {
    !receiver.is_null() && live(a, receiver) && PAGES.contains(&class_name_of(a, receiver).as_str())
}

unsafe fn param(
    a: CoreAccess<'_>,
    f: *mut UFunction,
    params: *const u8,
    size: usize,
    name: &str,
    kind: &str,
    width: usize,
) -> Option<*const u8> {
    let expected = usize::from(unsafe { (*f).parms_size });
    if params.is_null() || size < expected {
        return None;
    }
    let offset = unsafe { field(a, f.cast(), name, kind, width, expected, true) }.ok()?;
    Some(unsafe { params.add(offset) })
}

unsafe fn create(page: *mut UObject, modal: bool) -> Mirror {
    let store = Store::new();
    let entries = store.signal(Vec::<Entry>::new());
    let heading = store.signal("");
    let queue = Rc::new(RefCell::new(Vec::new()));
    let metrics = HostMetrics::default();
    let (view_entries, view_heading, view_queue) = (entries.clone(), heading.clone(), queue.clone());
    let view_metrics = metrics.clone();
    let mut ui = Ui::new(
        store,
        move || view(&view_entries.get(), view_heading.get(), modal, &view_queue, &view_metrics),
        metrics.clone(),
    )
    .with_skin(crate::ui_theme::skin())
    .with_stylesheet(crate::ui_theme::stylesheet());
    ui.resize(if modal { 360. } else { 640. }, if modal { 174. } else { 480. });
    Mirror { page: unsafe { Weak::new(page) }, ui, entries, heading, metrics, queue }
}

unsafe fn paint_callback(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<()> {
    if std::env::var_os("HP2_UI_DEBUG").is_some() && !receiver.is_null() {
        thread_local! { static SEEN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) }; }
        let class = class_name_of(a, receiver);
        let kids: Vec<String> = unsafe { children(a, receiver) }.into_iter().map(|(_, c)| c).collect();
        let line = format!("HP2_UI_PAINT {class} {} children={kids:?}", name_of(a, function.cast()));
        if SEEN.with(|s| {
            let mut s = s.borrow_mut();
            let new = !s.contains(&line);
            if new {
                s.push(line.clone());
            }
            new
        }) && let Ok(category) = a.intern_str("Log", FindName::Add)
        {
            let _ = a.emit_log(category, &line.chars().map(u32::from).collect::<Vec<_>>());
        }
    }
    if !is_mirrored(a, receiver) || name_of(a, function.cast()) != "Paint" {
        return Ok(());
    }
    let result = (|| -> RuntimeResult<()> {
        // `Paint(Canvas C, ...)` or `Paint(Canvas canvas, ...)` depending on the page.
        let canvas = unsafe {
            param(a, function, params, size, "C", "Core.ObjectProperty", size_of::<*mut c_void>()).or_else(
                || {
                    param(
                        a,
                        function,
                        params,
                        size,
                        "Canvas",
                        "Core.ObjectProperty",
                        size_of::<*mut c_void>(),
                    )
                },
            )
        };
        let Some(canvas) = canvas.map(|p| unsafe { p.cast::<*mut UObject>().read_unaligned() }) else {
            return Ok(());
        };
        let surface = unsafe { Surface::new(a, receiver, canvas, TEXTURES.with(Rc::clone))? };
        let snapshot = unsafe { snapshot(a, receiver)? };
        if std::env::var_os("HP2_UI_DEBUG").is_some()
            && !MIRRORS
                .with(|mirrors| mirrors.borrow().iter().any(|m| m.page.p == receiver && m.page.live(a)))
        {
            for (child, class) in unsafe { children(a, receiver) } {
                let line = unsafe {
                    format!(
                        "HP2_UI_CHILD {} {class} vis={} rect=({},{},{},{}) text={:?} textxy=({},{}) align={} font={} up={} over={} down={} dis={} stretched={} region={} img=({},{}) bdisabled={}",
                        class_name_of(a, receiver),
                        bool_of(a, child, "bWindowVisible"),
                        f32_of(a, child, "WinLeft"),
                        f32_of(a, child, "WinTop"),
                        f32_of(a, child, "WinWidth"),
                        f32_of(a, child, "WinHeight"),
                        string_of(a, child, "Text"),
                        f32_of(a, child, "TextX"),
                        f32_of(a, child, "TextY"),
                        u8_of(a, child, "Align"),
                        i32_of(a, child, "Font"),
                        !object_of(a, child, "UpTexture").is_null(),
                        !object_of(a, child, "OverTexture").is_null(),
                        !object_of(a, child, "DownTexture").is_null(),
                        !object_of(a, child, "DisabledTexture").is_null(),
                        bool_of(a, child, "bStretched"),
                        bool_of(a, child, "bUseRegion"),
                        f32_of(a, child, "ImageX"),
                        f32_of(a, child, "ImageY"),
                        bool_of(a, child, "bDisabled")
                    )
                };
                if let Ok(category) = a.intern_str("Log", FindName::Add) {
                    let _ = a.emit_log(category, &line.chars().map(u32::from).collect::<Vec<_>>());
                }
            }
        }
        let heading = page_heading(a, receiver);
        let metrics = MIRRORS.with(|mirrors| {
            let mut mirrors = mirrors.borrow_mut();
            mirrors.retain(|m| m.page.live(a));
            let index = mirrors.iter().position(|m| m.page.p == receiver).unwrap_or_else(|| {
                mirrors.push(unsafe { create(receiver, class_name_of(a, receiver) == "HPMessageBox") });
                mirrors.len() - 1
            });
            let m = &mut mirrors[index];
            if m.heading.get() != heading {
                m.heading.set(heading);
            }
            m.metrics.clone()
        });
        // Script-backed measurements and drawing may synchronously deliver UI
        // events. Keep only owned requests/commands and the shared metrics handle
        // across them, never an exclusive view-registry borrow.
        for entry in &snapshot {
            if let Item::Wrapped { text, font, .. } = &entry.item {
                let font = Font::Slot(*font);
                for token in [" ", "Mg"].into_iter().chain(text.split_whitespace()) {
                    if !metrics.knows(token, font) {
                        metrics.learn(token, font, unsafe { surface.text_size(a, token, font)? });
                    }
                    if metrics.text_size(token, font).0 > entry.rect.w {
                        for glyph in token.chars().map(|c| c.to_string()) {
                            if !metrics.knows(&glyph, font) {
                                metrics.learn(&glyph, font, unsafe { surface.text_size(a, &glyph, font)? });
                            }
                        }
                    }
                }
            }
        }
        let requests = MIRRORS.with(|mirrors| {
            let mut mirrors = mirrors.borrow_mut();
            let m = mirrors.iter_mut().find(|m| m.page.p == receiver && m.page.live(a))?;
            if m.queue.borrow().is_empty() {
                m.entries.set(snapshot);
            }
            m.ui.update();
            Some(m.ui.text_requests())
        });
        let Some(requests) = requests else { return Ok(()) };
        let mut learned = false;
        for (text, font) in requests {
            if !metrics.knows(&text, font) {
                let measured = unsafe { surface.text_size(a, &text, font)? };
                metrics.learn(&text, font, measured);
                learned = true;
            }
        }
        let commands = MIRRORS.with(|mirrors| {
            let mut mirrors = mirrors.borrow_mut();
            let m = mirrors.iter_mut().find(|m| m.page.p == receiver && m.page.live(a))?;
            if learned {
                m.ui.relayout();
            }
            Some(m.ui.draw())
        });
        let Some(commands) = commands else { return Ok(()) };
        unsafe { surface.render(a, &commands, &metrics) }
    })();
    if let Err(error) = &result {
        warn(a, error);
    }
    Ok(())
}

fn with_mirror(a: CoreAccess<'_>, receiver: *mut UObject, change: impl FnOnce(&mut Mirror)) {
    MIRRORS.with(|mirrors| {
        if let Ok(mut mirrors) = mirrors.try_borrow_mut()
            && let Some(m) = mirrors.iter_mut().find(|m| m.page.p == receiver && m.page.live(a))
        {
            change(m);
        }
    });
}

/// Console input precedes the stock book/focus routing, which need not call Page.KeyDown.
/// Native capture and page-level Escape remain with the book; releases keep their input cleanup.
pub(crate) unsafe fn key_event(
    a: CoreAccess<'_>,
    console: *mut UObject,
    code: i32,
    action: i32,
) -> RuntimeResult<bool> {
    let Some(key) = crate::ui_host::key_from_code(code) else { return Ok(false) };
    if !enabled() || action != crate::input::IST_PRESS || !live(a, console) {
        return Ok(false);
    }
    let book_field = unsafe {
        a.find_field(
            (*console).class.cast(),
            a.intern_str("menuBook", FindName::Find)?,
            a.native_class("Core.ObjectProperty")?,
        )
    };
    if book_field.is_null() {
        return Ok(false);
    }
    let book = unsafe { object(a, console, "menuBook")? };
    if !live(a, book)
        || !unsafe { read_boolean(a, console, "bUWindowActive")? }
        || !unsafe { read_boolean(a, book, "bIsOpen")? }
    {
        return Ok(false);
    }
    let root = unsafe { object(a, book, "Root")? };
    if !live(a, root) {
        return Ok(false);
    }
    // Mirrored input precedes WindowEvent, whose non-paint admission normally
    // runs WaitModal. A closed box can remain allocated: testing only its pointer
    // leaves FEBook.KeyEvent blocked and sends Escape to CloseActiveWindow.
    let wait = unsafe { crate::ui_console_views::resolved(a, root, "WaitModal")? };
    let canonical = unsafe { crate::ui_console_views::declared(a, "UWindow.UWindowWindow.WaitModal")? };
    if canonical.is_null() || wait != canonical {
        return Ok(false);
    }
    unsafe {
        crate::ui_console_views::parameter(a, wait, "ReturnValue", "Core.BoolProperty", 4)?;
    }
    let mut waiting = 0_u32;
    unsafe {
        crate::ui_vm::invoke_resolved(a, root, wait, &[], &[], (&mut waiting as *mut u32).cast())?;
    }
    let modal = unsafe { object(a, root, "ModalWindow")? };
    let page = if waiting != 0 { modal } else { unsafe { object(a, book, "curPage")? } };
    if !live(a, page) || !unsafe { read_boolean(a, page, "bWindowVisible")? } {
        return Ok(false);
    }
    if crate::ui_pages::key_event(a, page, code) {
        return Ok(true);
    }
    if !is_mirrored(a, page) {
        return Ok(false);
    }
    if class_name_of(a, page) == "FEInputPage" && unsafe { read_boolean(a, page, "bPolling")? } {
        return Ok(false);
    }
    let mut handled = false;
    with_mirror(a, page, |m| {
        if key == Key::Escape && !m.ui.is_popup_open() && !m.ui.is_editing() {
            return;
        }
        if !matches!(code, 236 | 237) || m.ui.is_popup_open() {
            m.ui.key(key);
        }
        handled = true;
    });
    Ok(handled)
}

unsafe fn input_callback(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<()> {
    if !is_mirrored(a, receiver) {
        return Ok(());
    }
    let name = name_of(a, function.cast());
    if class_name_of(a, receiver) == "HPMessageBox" && name.eq_ignore_ascii_case("Setup") {
        return unsafe { layout_modal(a, receiver) };
    }
    let name_id = a.intern_str(&name, FindName::Find)?;
    if unsafe { a.find_object_function_by_name(receiver, name_id, false)? } != function {
        return Ok(());
    }
    let float = |n: &str| {
        unsafe { param(a, function, params, size, n, "Core.FloatProperty", 4) }
            .map(|p| unsafe { p.cast::<f32>().read_unaligned() })
    };
    let int = |n: &str| {
        unsafe { param(a, function, params, size, n, "Core.IntProperty", 4) }
            .map(|p| unsafe { p.cast::<i32>().read_unaligned() })
    };
    match (name.as_str(), float("X"), float("Y")) {
        ("MouseMove", Some(x), Some(y)) => with_mirror(a, receiver, |m| m.ui.pointer_move(x, y)),
        ("LMouseDown", Some(x), Some(y)) => {
            with_mirror(a, receiver, |m| m.ui.pointer_down(x, y, PointerButton::Left))
        }
        ("LMouseUp", Some(x), Some(y)) => {
            with_mirror(a, receiver, |m| m.ui.pointer_up(x, y, PointerButton::Left))
        }
        ("MouseLeave", _, _) => with_mirror(a, receiver, |m| m.ui.pointer_move(-1000., -1000.)),
        ("KeyType", _, _) => with_mirror(a, receiver, |m| {
            if m.ui.is_editing()
                && let Some(ch) = int("Key").and_then(|k| u32::try_from(k).ok()).and_then(char::from_u32)
            {
                m.ui.text(&ch.to_string());
            }
        }),
        _ => {}
    }
    Ok(())
}

unsafe fn class_function(a: CoreAccess<'_>, class: *mut UClass, name: &str) -> RuntimeResult<*mut UFunction> {
    Ok(unsafe {
        a.find_field(class.cast(), a.intern_str(name, FindName::Find)?, a.native_class("Core.Function")?)
    }
    .cast::<UFunction>())
}

/// Observe the mirrored pages' painting for one draw.
pub(crate) unsafe fn install_paint(a: CoreAccess<'_>) -> RuntimeResult<Option<impl Drop + '_>> {
    if !enabled() {
        return Ok(None);
    }
    let mut functions = Vec::new();
    for page in PAGES {
        if let Some(class) = unsafe { find_class(a, &format!("HGame.{page}"))? } {
            let paint = unsafe { class_function(a, class, "Paint")? };
            if !paint.is_null() && !functions.contains(&paint) {
                functions.push(paint);
            }
        }
    }
    if functions.is_empty() {
        return Ok(None);
    }
    Ok(Some(unsafe { a.install_script_observer("ui-mirror-paint", &functions, paint_callback)? }))
}

pub(crate) struct InputSelection {
    epoch: u64,
    functions: Vec<*mut UFunction>,
}

pub(crate) struct ControlSelection {
    epoch: u64,
    classes: Vec<*mut UClass>,
    functions: Vec<*mut UFunction>,
}

unsafe fn input_selection(a: CoreAccess<'_>) -> RuntimeResult<Rc<InputSelection>> {
    let state = a.owner_context::<crate::core_owner::EngineState>();
    let epoch = a.reflection_epoch();
    if let Some(cached) = state.and_then(|state| state.mirror_input_selection.borrow().clone())
        && cached.epoch == epoch
    {
        return Ok(cached);
    }
    let mut functions = Vec::new();
    for page in PAGES {
        let Some(class) = (unsafe { find_class(a, &format!("HGame.{page}"))? }) else { continue };
        for name in ["MouseMove", "LMouseDown", "LMouseUp", "MouseLeave", "KeyType", "Setup"] {
            let f = unsafe { class_function(a, class, name)? };
            if !f.is_null() && !functions.contains(&f) {
                functions.push(f);
            }
        }
    }
    let selection = Rc::new(InputSelection { epoch, functions });
    if a.reflection_epoch() == epoch
        && let Some(state) = state
    {
        *state.mirror_input_selection.borrow_mut() = Some(selection.clone());
    }
    Ok(selection)
}

/// Observe pointer and key input for one tick.
pub(crate) unsafe fn install_input(a: CoreAccess<'_>) -> RuntimeResult<Option<impl Drop + '_>> {
    if !enabled() {
        return Ok(None);
    }
    let selection = unsafe { input_selection(a)? };
    if selection.functions.is_empty() {
        return Ok(None);
    }
    Ok(Some(unsafe { a.install_script_observer("ui-mirror-input", &selection.functions, input_callback)? }))
}

unsafe fn perform(a: CoreAccess<'_>, action: Action) -> RuntimeResult<()> {
    PERFORMING.with(|p| p.set(true));
    let _done = Performing;
    const DE_CHANGE: u8 = 1;
    let target = |index: i32| -> RuntimeResult<*mut UObject> {
        let o = a.object_at(index).cast::<UObject>();
        if o.is_null() { Err(RuntimeError::new("Mirrored control is gone")) } else { Ok(o) }
    };
    let none = std::ptr::null_mut();
    unsafe {
        match action {
            Action::Click(i) => {
                let control = target(i)?;
                let page = object(a, control, "ParentWindow")?;
                let back_book = if live(a, page)
                    && class_name_of(a, page) == "FECreditsPage"
                    && object(a, page, "BackPageButton")? == control
                {
                    Some(object(a, page, "book")?)
                } else {
                    None
                };
                invoke(a, control, "Click", &[("X", V::F(0.)), ("Y", V::F(0.))], &[], none)?;
                // Credits has no stock Back notification handler. Preserve the
                // button's Click side effects, then use the book's own Back policy.
                if let Some(book) = back_book
                    && object(a, book, "curPage")? == page
                {
                    invoke(a, book, "DoEscapeFromPage", &[], &[], none)?;
                }
            }
            Action::Toggle(i, on) => {
                let o = target(i)?;
                boolean(a, o, "bChecked", on)?;
                invoke(a, o, "Notify", &[("E", V::U8(DE_CHANGE))], &[], none)?;
            }
            Action::Slide(i, v) => {
                invoke(a, target(i)?, "SetValue", &[("NewValue", V::F(v))], &[], none)?;
            }
            Action::Pick(i, n) => {
                invoke(
                    a,
                    target(i)?,
                    "SetSelectedIndex",
                    &[("Index", V::I(i32::try_from(n).unwrap_or(0)))],
                    &[],
                    none,
                )?;
            }
            Action::Edit(i, text) => {
                invoke(a, target(i)?, "SetValue", &[("NewValue", V::S(&text))], &[], none)?;
            }
        }
    }
    Ok(())
}

/// Replays queued actions on the stock controls; call once per engine tick.
pub(crate) unsafe fn tick(a: CoreAccess<'_>) -> RuntimeResult<()> {
    let work: Vec<Action> = MIRRORS.with(|mirrors| {
        let Ok(mut mirrors) = mirrors.try_borrow_mut() else { return Vec::new() };
        mirrors.retain(|m| m.page.live(a));
        mirrors.iter().flat_map(|m| std::mem::take(&mut *m.queue.borrow_mut())).collect()
    });
    for action in work {
        if let Err(error) = unsafe { perform(a, action) } {
            warn(a, &error);
        }
    }
    Ok(())
}

// ---- swallowing the stock controls' own painting and pointer handling ---------------------------

/// Stock control classes whose painting and pointer input the mirror takes over, with their
/// sub-windows (a combo's edit box and button).
const CONTROL_CLASSES: &[&str] = &[
    "UWindow.UWindowLabelControl",
    "UWindow.UWindowCheckbox",
    "HGame.HPMenuOptionCheckBox",
    "UWindow.UWindowHSliderControl",
    "HGame.HPMenuOptionHSlider",
    "UWindow.UWindowComboControl",
    "HGame.HPMenuOptionCombo",
    "UWindow.UWindowEditBox",
    "HGame.HPMenuOptionEditBox",
    "UWindow.UWindowWrappedTextArea",
    "UWindow.UWindowComboButton",
    "HGame.HPMenuOptionComboButton",
    "UWindow.UWindowButton",
    // This subclass paints its look-and-feel before calling UWindowButton.Paint.
    "UWindow.UWindowSmallButton",
    "HGame.HPMenuRaisedButton",
];
/// `MouseEnter`/`MouseLeave` are not taken over: the stock controls keep their own tooltips and
/// hover sounds, which follow the real pointer exactly as before.
const POINTER_FUNCTIONS: &[&str] =
    &["MouseMove", "LMouseDown", "LMouseUp", "Click", "DoubleClick", "RMouseDown", "RMouseUp"];

/// The mirrored page that contains `window`, and `window`'s offset inside that page.
unsafe fn owning_page(a: CoreAccess<'_>, window: *mut UObject) -> Option<(*mut UObject, f32, f32)> {
    let (mut x, mut y) = (0., 0.);
    let mut current = window;
    for _ in 0..16 {
        let parent = unsafe { object_of(a, current, "ParentWindow") };
        if parent.is_null() {
            return None;
        }
        unsafe {
            x += f32_of(a, current, "WinLeft");
            y += f32_of(a, current, "WinTop");
        }
        let class = unsafe { (*parent).class.cast::<UClass>() };
        if PAGE_CLASSES.with(|c| c.borrow().contains(&class)) {
            return Some((parent, x, y));
        }
        current = parent;
    }
    None
}

unsafe fn control_callback(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<hp2_core::ScriptPreCallDecision> {
    use hp2_core::ScriptPreCallDecision::{Consume, Continue};
    if receiver.is_null() || PERFORMING.with(std::cell::Cell::get) {
        return Ok(Continue);
    }
    if unsafe { language::before(a, receiver, function, params, size)? } {
        return Ok(Consume);
    }
    let name = name_of(a, function.cast());
    if name == "ScaleAndDraw" && class_name_of(a, receiver) == "HPMessageBox" {
        return Ok(Consume);
    }
    let receiver_class = class_name_of(a, receiver);
    // Retail baseFEPage.AfterPaint draws CurrRollover directly on the canvas,
    // after the mirrored controls. Keep its hover/sound state, but not its art.
    if name == "AfterPaint" && (is_mirrored(a, receiver) || receiver_class == "FESoundVideoPage") {
        return Ok(Consume);
    }
    if (receiver_class == "FEFolioPage" && folio::replaces(&name))
        || (receiver_class == "FEMapPage" && map::replaces(&name))
    {
        return Ok(Consume);
    }
    if name == "DrawStretchedTexture"
        && !crate::ui_host::paints_page(receiver)
        && matches!(class_name_of(a, receiver).as_str(), "FEBook" | "FEInGamePage")
    {
        return Ok(Consume);
    }
    let Some((page, dx, dy)) = (unsafe { owning_page(a, receiver) }) else { return Ok(Continue) };
    if name == "Paint" {
        return Ok(Consume);
    }
    let float = |n: &str| {
        unsafe { param(a, function, params, size, n, "Core.FloatProperty", 4) }
            .map(|p| unsafe { p.cast::<f32>().read_unaligned() })
    };
    match (name.as_str(), float("X"), float("Y")) {
        ("MouseMove", Some(x), Some(y)) => with_mirror(a, page, |m| m.ui.pointer_move(x + dx, y + dy)),
        ("LMouseDown", Some(x), Some(y)) => {
            with_mirror(a, page, |m| m.ui.pointer_down(x + dx, y + dy, PointerButton::Left))
        }
        ("LMouseUp", Some(x), Some(y)) => {
            with_mirror(a, page, |m| m.ui.pointer_up(x + dx, y + dy, PointerButton::Left))
        }
        _ => {}
    }
    Ok(Consume)
}

unsafe fn control_functions(a: CoreAccess<'_>, names: &[&str]) -> RuntimeResult<Vec<*mut UFunction>> {
    let mut functions = Vec::new();
    for class in CONTROL_CLASSES {
        let Some(class) = (unsafe { find_class(a, class)? }) else { continue };
        for name in names {
            let f = unsafe { class_function(a, class, name)? };
            if !f.is_null() && unsafe { (*f).return_value_offset } == u16::MAX && !functions.contains(&f) {
                functions.push(f);
            }
        }
    }
    Ok(functions)
}

unsafe fn refresh_page_classes(a: CoreAccess<'_>) -> RuntimeResult<()> {
    let mut classes = Vec::new();
    for page in PAGES {
        if let Some(class) = unsafe { find_class(a, &format!("HGame.{page}"))? } {
            classes.push(class);
        }
    }
    PAGE_CLASSES.with(|c| *c.borrow_mut() = classes);
    Ok(())
}

/// Swallow the mirrored controls' own painting for one draw.
pub(crate) unsafe fn install_control_paint(a: CoreAccess<'_>) -> RuntimeResult<Option<impl Drop + '_>> {
    if !enabled() {
        return Ok(None);
    }
    unsafe { refresh_page_classes(a)? };
    let mut functions = unsafe { control_functions(a, &["Paint"])? };
    unsafe {
        language::extend_functions(a, &mut functions)?;
    }
    if let Some(class) = unsafe { find_class(a, "HGame.HPMessageBox")? } {
        let background = unsafe { class_function(a, class, "ScaleAndDraw")? };
        if !background.is_null() && !functions.contains(&background) {
            functions.push(background);
        }
    }
    for page in ["HGame.FEBook", "HGame.FEInGamePage"] {
        if let Some(class) = unsafe { find_class(a, page)? } {
            let decoration = unsafe { class_function(a, class, "DrawStretchedTexture")? };
            if !decoration.is_null() && !functions.contains(&decoration) {
                functions.push(decoration);
            }
        }
    }
    for (page, names) in [
        ("HGame.baseFEPage", &["AfterPaint"][..]),
        ("HGame.FEMapPage", &["DrawBackground"][..]),
        (
            "HGame.FEFolioPage",
            &["BeforePaint", "PaintLargeCard", "PaintWizardText", "PaintCardStatData", "HiliteSelectedCard"]
                [..],
        ),
    ] {
        if let Some(class) = unsafe { find_class(a, page)? } {
            for name in names {
                let visual = unsafe { class_function(a, class, name)? };
                if !visual.is_null() && !functions.contains(&visual) {
                    functions.push(visual);
                }
            }
        }
    }
    if functions.is_empty() {
        return Ok(None);
    }
    Ok(Some(unsafe {
        a.install_script_pre_observer("ui-mirror-control-paint", &functions, control_callback)?
    }))
}

unsafe fn control_selection(a: CoreAccess<'_>) -> RuntimeResult<Rc<ControlSelection>> {
    let state = a.owner_context::<crate::core_owner::EngineState>();
    let epoch = a.reflection_epoch();
    if let Some(cached) = state.and_then(|state| state.mirror_control_selection.borrow().clone())
        && cached.epoch == epoch
    {
        PAGE_CLASSES.with(|classes| classes.borrow_mut().clone_from(&cached.classes));
        return Ok(cached);
    }
    unsafe { refresh_page_classes(a)? };
    let classes = PAGE_CLASSES.with(|classes| classes.borrow().clone());
    let functions = unsafe { control_functions(a, POINTER_FUNCTIONS)? };
    let selection = Rc::new(ControlSelection { epoch, classes, functions });
    if a.reflection_epoch() == epoch
        && let Some(state) = state
    {
        *state.mirror_control_selection.borrow_mut() = Some(selection.clone());
    }
    Ok(selection)
}

/// Swallow the mirrored controls' own pointer handling for one tick and route it to the page's UI.
pub(crate) unsafe fn install_control_input(a: CoreAccess<'_>) -> RuntimeResult<Option<impl Drop + '_>> {
    if !enabled() {
        return Ok(None);
    }
    let selection = unsafe { control_selection(a)? };
    if selection.functions.is_empty() {
        return Ok(None);
    }
    Ok(Some(unsafe {
        a.install_script_pre_observer("ui-mirror-control-input", &selection.functions, control_callback)?
    }))
}

pub(crate) fn dismiss_popup(a: CoreAccess<'_>, page: *mut UObject) -> bool {
    let mut dismissed = false;
    with_mirror(a, page, |m| {
        if m.ui.is_popup_open() {
            m.ui.key(Key::Escape);
            dismissed = true;
        }
    });
    dismissed
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "compiled-script-catalog")]
    #[test]
    #[ignore = "requires retail data and HP2_ARTIFACT_DIR"]
    fn retail_control_input_routes_coordinates_and_releases_stock_handler() {
        use hp2_core::core_access::{CoreOptions, CoreProcessMode};
        use std::{
            fs,
            path::{Path, PathBuf},
            ptr,
        };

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

        assert!(std::env::var_os("HP2_STOCK_MENUS").is_none());
        let source = PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").unwrap());
        let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").unwrap())
            .join(format!("mirror-control-input-{}", std::process::id()));
        assert!(!root.exists());
        copy_tree(&source.join("System"), &root.join("System"));
        for dir in ["Maps", "Textures", "Sounds", "Music"] {
            let path = source.join(dir);
            if path.is_dir() {
                crate::fixture_assets::stage(fs::canonicalize(path).unwrap(), root.join(dir)).unwrap();
            }
        }
        let owner = crate::EngineOwner::new(CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: root.join("System/Default.ini"),
            user_ini: root.join("System/DefUser.ini"),
            command_line: vec![],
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
            let before_input = input_selection(a).unwrap();
            let before_controls = control_selection(a).unwrap();
            for package in ["Engine.u", "HGame.u"] {
                a.load_package(&root.join("System").join(package), 1).unwrap();
            }
            let after_input = input_selection(a).unwrap();
            let after_controls = control_selection(a).unwrap();
            assert_ne!(
                before_input.epoch, after_input.epoch,
                "package loading must invalidate page selections"
            );
            assert_ne!(
                before_controls.epoch, after_controls.epoch,
                "package loading must invalidate control selections"
            );
            assert!(
                Rc::ptr_eq(&after_input, &input_selection(a).unwrap()),
                "stable metadata should reuse page selection"
            );
            assert!(
                Rc::ptr_eq(&after_controls, &control_selection(a).unwrap()),
                "stable metadata should reuse control selection"
            );
            let make = |name: &str| {
                let path: Vec<u32> = name.chars().map(u32::from).chain([0]).collect();
                let class = a
                    .static_load_class(a.native_class("Core.Object").unwrap(), ptr::null_mut(), &path, 2)
                    .unwrap();
                assert!(!class.is_null(), "missing retail class {name}");
                a.construct_object(class, a.transient_package(), 0, 0, ptr::null_mut()).unwrap()
            };
            let page = make("HGame.FEOptionsPage");
            let control = make("UWindow.UWindowCheckbox");
            let root_window = make("UWindow.UWindowRootWindow");
            let other = make("UWindow.UWindowCheckbox");
            let small = make("UWindow.UWindowSmallButton");
            let set_object = |o, name, value| {
                prop(a, o, name, "Core.ObjectProperty", size_of::<*mut UObject>())
                    .unwrap()
                    .cast::<*mut UObject>()
                    .write_unaligned(value);
            };
            set_object(control, "ParentWindow", page);
            set_object(control, "Root", root_window);
            set_object(page, "ParentWindow", root_window);
            set_object(page, "Root", root_window);
            set_object(root_window, "Root", root_window);
            set_object(other, "ParentWindow", root_window);
            set_object(other, "Root", root_window);
            set_object(small, "ParentWindow", page);
            set_object(small, "Root", root_window);
            refresh_page_classes(a).unwrap();
            let base = find_class(a, "HGame.baseFEPage").unwrap().expect("retail base page");
            let rollover_paint = class_function(a, base, "AfterPaint").unwrap();
            assert!(!rollover_paint.is_null(), "retail rollover paint must exist");
            assert!(matches!(
                control_callback(a, page, rollover_paint, ptr::null(), 0).unwrap(),
                hp2_core::ScriptPreCallDecision::Consume
            ));
            let stock_page = make("HGame.baseFEPage");
            assert!(
                matches!(
                    control_callback(a, stock_page, rollover_paint, ptr::null(), 0).unwrap(),
                    hp2_core::ScriptPreCallDecision::Continue
                ),
                "unmirrored pages retain the stock rollover"
            );
            let small_paint = class_function(a, (*small).class.cast(), "Paint").unwrap();
            assert!(
                control_functions(a, &["Paint"]).unwrap().contains(&small_paint),
                "the subclass Paint must be hooked before it draws its look-and-feel"
            );
            assert!(matches!(
                control_callback(a, small, small_paint, ptr::null(), 0).unwrap(),
                hp2_core::ScriptPreCallDecision::Consume
            ));
            set_object(small, "ParentWindow", root_window);
            assert!(
                matches!(
                    control_callback(a, small, small_paint, ptr::null(), 0).unwrap(),
                    hp2_core::ScriptPreCallDecision::Continue
                ),
                "small buttons outside mirrored pages retain stock painting"
            );
            boolean(a, other, "bAlwaysBehind", true).unwrap();
            boolean(a, other, "bMouseDown", false).unwrap();
            boolean(a, control, "bAlwaysBehind", true).unwrap();
            boolean(a, control, "bDisabled", false).unwrap();
            boolean(a, page, "bAlwaysBehind", true).unwrap();
            for (name, value) in [("WinLeft", 100.), ("WinTop", 60.), ("WinWidth", 100.), ("WinHeight", 30.)]
            {
                prop(a, control, name, "Core.FloatProperty", 4).unwrap().cast::<f32>().write_unaligned(value);
            }
            boolean(a, control, "bChecked", false).unwrap();
            boolean(a, control, "bMouseDown", false).unwrap();
            let mut mirror = create(page, false);
            let item = read_item(a, control, 100., 30., false).unwrap();
            mirror.entries.set(vec![Entry {
                index: (*control).index,
                rect: Rect::new(100., 60., 100., 30.),
                disabled: false,
                item,
            }]);
            mirror.ui.update();
            MIRRORS.with(|mirrors| mirrors.borrow_mut().push(mirror));
            let guard = install_control_input(a).unwrap().expect("retail control input hook");
            let send = |name: &str, x, y| {
                invoke(a, control, name, &[("Y", V::F(y)), ("X", V::F(x))], &[], ptr::null_mut()).unwrap();
            };
            invoke(a, other, "LMouseDown", &[("X", V::F(75.)), ("Y", V::F(7.))], &[], ptr::null_mut())
                .unwrap();
            assert!(
                read_boolean(a, other, "bMouseDown").unwrap(),
                "a control outside the mirrored page must keep stock input"
            );
            // Outside the hit rectangle must not queue a toggle.
            send("LMouseDown", 130., 7.);
            send("LMouseUp", 130., 7.);
            assert!(!read_boolean(a, control, "bChecked").unwrap());
            MIRRORS.with(|mirrors| assert!(mirrors.borrow()[0].queue.borrow().is_empty()));
            // The asymmetric local coordinates require both parameter order and parent offset.
            send("LMouseDown", 75., 7.);
            assert!(!read_boolean(a, control, "bMouseDown").unwrap(), "stock down must be consumed");
            send("LMouseUp", 75., 7.);
            MIRRORS.with(|mirrors| {
                let mirrors = mirrors.borrow();
                let queue = mirrors[0].queue.borrow();
                assert!(
                    matches!(queue.as_slice(), [Action::Toggle(index, true)] if *index == (*control).index)
                );
            });
            tick(a).unwrap();
            assert!(read_boolean(a, control, "bChecked").unwrap());
            drop(guard);
            invoke(a, control, "LMouseDown", &[("X", V::F(75.)), ("Y", V::F(7.))], &[], ptr::null_mut())
                .unwrap();
            assert!(
                read_boolean(a, control, "bMouseDown").unwrap(),
                "stock handler must run after hook release"
            );
            MIRRORS.with(|mirrors| mirrors.borrow_mut().clear());
            PAGE_CLASSES.with(|classes| classes.borrow_mut().clear());
        }
        owner.shutdown().unwrap();
    }

    #[test]
    fn wrapped_messages_keep_long_unicode_words_and_explicit_lines() {
        let metrics = HostMetrics::default();
        let font = Font::Slot(1);
        for word in ["Load", "failed", "猫犬鳥abcd", " "] {
            metrics.learn(word, font, (word.chars().count() as f32 * 8., 12.));
            for glyph in word.chars().map(|ch| ch.to_string()) {
                metrics.learn(&glyph, font, (8., 12.));
            }
        }
        assert_eq!(
            wrap_lines("Load failed\n猫犬鳥abcd", 32., font, &metrics),
            ["Load", "fail", "ed", "猫犬鳥a", "bcd"]
        );
    }
}

#[cfg(all(test, feature = "compiled-script-catalog"))]
mod paint_reentry_witness {
    use super::*;
    use hp2_core::{
        ScriptScopePhase,
        core_access::{CoreOptions, CoreProcessMode},
    };
    use std::{cell::Cell, fs, path::Path, ptr};

    #[derive(Clone, Copy)]
    struct Witness {
        page: *mut UObject,
        control: *mut UObject,
        text_size: *mut UFunction,
        notify: *mut UFunction,
        text_entries: usize,
        notifications: usize,
    }

    thread_local! {
        static WITNESS: Cell<Option<Witness>> = const { Cell::new(None) };
    }

    unsafe fn scope(
        a: CoreAccess<'_>,
        receiver: *mut UObject,
        function: *mut UFunction,
        _: *const u8,
        _: usize,
        phase: ScriptScopePhase,
    ) -> RuntimeResult<()> {
        if phase != ScriptScopePhase::Enter {
            return Ok(());
        }
        let Some(mut witness) = WITNESS.with(Cell::get) else {
            return Ok(());
        };
        if receiver == witness.control && function == witness.notify {
            witness.notifications += 1;
            WITNESS.with(|slot| slot.set(Some(witness)));
        } else if receiver == witness.page && function == witness.text_size && witness.text_entries == 0 {
            witness.text_entries += 1;
            WITNESS.with(|slot| slot.set(Some(witness)));
            // Deliver real control events at the interpreted helper boundary.
            unsafe {
                invoke(
                    a,
                    witness.control,
                    "LMouseDown",
                    &[("X", V::F(75.)), ("Y", V::F(7.))],
                    &[],
                    ptr::null_mut(),
                )?;
                invoke(
                    a,
                    witness.control,
                    "LMouseUp",
                    &[("X", V::F(75.)), ("Y", V::F(7.))],
                    &[],
                    ptr::null_mut(),
                )?;
            }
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

    #[test]
    #[ignore = "requires retail data and HP2_ARTIFACT_DIR"]
    fn retail_control_click_during_mirrored_text_size_is_delivered_once() {
        assert!(std::env::var_os("HP2_STOCK_MENUS").is_none());
        let source = std::path::PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").unwrap());
        let root = std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").unwrap())
            .join(format!("mirror-paint-reentry-{}", std::process::id()));
        assert!(!root.exists());
        copy_tree(&source.join("System"), &root.join("System"));
        for dir in ["Maps", "Textures", "Sounds", "Music"] {
            let path = source.join(dir);
            if path.is_dir() {
                crate::fixture_assets::stage(fs::canonicalize(path).unwrap(), root.join(dir)).unwrap();
            }
        }
        let owner = crate::EngineOwner::new(CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: root.join("System/Default.ini"),
            user_ini: root.join("System/DefUser.ini"),
            command_line: vec![],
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
        // SAFETY: the fixture objects and loaded function records remain live until all guards drop.
        unsafe {
            for package in ["Engine.u", "HGame.u"] {
                a.load_package(&root.join("System").join(package), 1).unwrap();
            }
            let make = |name: &str| {
                let path: Vec<u32> = name.chars().map(u32::from).chain([0]).collect();
                let class = a
                    .static_load_class(a.native_class("Core.Object").unwrap(), ptr::null_mut(), &path, 2)
                    .unwrap();
                assert!(!class.is_null(), "missing retail class {name}");
                a.construct_object(class, a.transient_package(), 0, 0, ptr::null_mut()).unwrap()
            };
            let page = make("HGame.FEOptionsPage");
            let control = make("UWindow.UWindowCheckbox");
            let root_window = make("UWindow.UWindowRootWindow");
            let canvas = a
                .construct_object(
                    a.native_class("Engine.Canvas").unwrap(),
                    a.transient_package(),
                    0,
                    0,
                    ptr::null_mut(),
                )
                .unwrap();
            let white = a
                .static_load_object(
                    a.native_class("Engine.Texture").unwrap(),
                    ptr::null_mut(),
                    hp2_core::lit!("UWindow.WhiteTexture"),
                    0,
                )
                .unwrap();
            assert!(!white.is_null(), "retail white texture must be loaded");
            let set_object = |o, name, value| {
                prop(a, o, name, "Core.ObjectProperty", size_of::<*mut UObject>())
                    .unwrap()
                    .cast::<*mut UObject>()
                    .write_unaligned(value);
            };
            set_object(page, "Root", root_window);
            set_object(page, "ParentWindow", root_window);
            set_object(page, "FirstChildWindow", control);
            set_object(root_window, "Root", root_window);
            set_object(control, "Root", root_window);
            set_object(control, "ParentWindow", page);
            for object in [page, control] {
                boolean(a, object, "bAlwaysBehind", true).unwrap();
                boolean(a, object, "bWindowVisible", true).unwrap();
            }
            boolean(a, control, "bDisabled", false).unwrap();
            boolean(a, control, "bChecked", false).unwrap();
            boolean(a, control, "bMouseDown", false).unwrap();
            for (object, name, value) in [
                (page, "WinWidth", 640.),
                (page, "WinHeight", 480.),
                (control, "WinLeft", 100.),
                (control, "WinTop", 60.),
                (control, "WinWidth", 100.),
                (control, "WinHeight", 30.),
            ] {
                prop(a, object, name, "Core.FloatProperty", 4).unwrap().cast::<f32>().write_unaligned(value);
            }
            let text_size = class_function(a, (*page).class.cast(), "TextSize").unwrap();
            let notify = class_function(a, (*control).class.cast(), "Notify").unwrap();
            assert!(!text_size.is_null() && !notify.is_null());
            WITNESS.with(|slot| {
                slot.set(Some(Witness {
                    page,
                    control,
                    text_size,
                    notify,
                    text_entries: 0,
                    notifications: 0,
                }))
            });
            let _scope = a
                .install_script_scope_observer("mirror-paint-reentry-witness", &[text_size, notify], scope)
                .unwrap();
            let _input = install_control_input(a).unwrap().expect("retail control input hook");
            let _paint = install_paint(a).unwrap().expect("retail page paint hook");

            // Establish that this real control and geometry perform one ordinary action.
            let mut mirror = create(page, false);
            mirror.entries.set(vec![Entry {
                index: (*control).index,
                rect: Rect::new(100., 60., 100., 30.),
                disabled: false,
                item: read_item(a, control, 100., 30., false).unwrap(),
            }]);
            mirror.ui.update();
            MIRRORS.with(|mirrors| mirrors.borrow_mut().push(mirror));
            for name in ["LMouseDown", "LMouseUp"] {
                invoke(a, control, name, &[("X", V::F(75.)), ("Y", V::F(7.))], &[], ptr::null_mut()).unwrap();
            }
            tick(a).unwrap();
            assert!(read_boolean(a, control, "bChecked").unwrap(), "ordinary click must toggle the checkbox");
            assert_eq!(WITNESS.with(Cell::get).unwrap().notifications, 1, "ordinary click must notify once");

            MIRRORS.with(|mirrors| mirrors.borrow_mut().clear());
            boolean(a, control, "bChecked", false).unwrap();
            WITNESS.with(|slot| {
                let mut witness = slot.get().unwrap();
                witness.notifications = 0;
                slot.set(Some(witness));
            });
            invoke(
                a,
                page,
                "Paint",
                &[("Canvas", V::Obj(canvas)), ("X", V::F(0.)), ("Y", V::F(0.))],
                &[],
                ptr::null_mut(),
            )
            .unwrap();
            assert_eq!(
                WITNESS.with(Cell::get).unwrap().text_entries,
                1,
                "paint must reach the real TextSize script body"
            );
            tick(a).unwrap();
            assert!(
                read_boolean(a, control, "bChecked").unwrap(),
                "click delivered during paint must toggle the checkbox"
            );
            assert_eq!(
                WITNESS.with(Cell::get).unwrap().notifications,
                1,
                "nested click must notify exactly once"
            );
            WITNESS.with(|slot| slot.set(None));
            MIRRORS.with(|mirrors| mirrors.borrow_mut().clear());
            PAGE_CLASSES.with(|classes| classes.borrow_mut().clear());
        }
        owner.shutdown().unwrap();
    }
}
