//! Retail front end on the existing FEBook and UWindow controls.
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    ptr,
};

use hp2_abi::engine::generated::{FSceneNode, TArrayRaw, UCanvas, UClass, UFunction, UObject};
use hp2_core::{
    ScriptPreCallDecision,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    name_owner::FindName,
};

use crate::{
    retail_frontend_actions,
    stock_graphics_menu::{Weak, boolean, children, create_control, field, live, object, prop, read_boolean},
    ui_host::{class_name_of, find_class, name_of},
    ui_pages::{SettingsSection, select_settings_section},
    ui_vm::{V, invoke, invoke_resolved},
};

const COUNT: usize = 8;
const LEFT: f32 = crate::ui_theme::NAV_X;
const TOP: f32 = crate::ui_theme::NAV_Y;
const WIDTH: f32 = crate::ui_theme::NAV_W;
const HEIGHT: f32 = crate::ui_theme::NAV_H;
const ART: [&[u32]; 8] = [
    hp2_core::lit!("HGame.Icons.FEBack1Texture1"),
    hp2_core::lit!("HGame.Icons.FEBack1Texture2"),
    hp2_core::lit!("HGame.Icons.FEBack1Texture3"),
    hp2_core::lit!("HGame.Icons.FEBack1Texture4"),
    hp2_core::lit!("HGame.Icons.FEBack1Texture5"),
    hp2_core::lit!("HGame.Icons.FEBack1Texture6"),
    hp2_core::lit!("MenuArt.cosLogo1"),
    hp2_core::lit!("MenuArt.cosLogo2"),
];
const STEP: f32 = crate::ui_theme::NAV_STEP;

#[derive(Clone, Copy)]
enum Screen {
    Main,
    Options,
    New,
    Load,
    Confirm(u8),
    Quit,
    Loading,
}
#[derive(Clone, Copy)]
enum Start {
    New(u8),
    Load(u8),
    Legacy,
}
#[derive(Clone, Copy)]
struct Page {
    page: Weak,
    buttons: [Weak; COUNT],
    screen: Screen,
    activated: bool,
}
#[derive(Clone)]
struct PausePage {
    page: Weak,
    entry: Weak,
    input: Weak,
    buttons: [Weak; 6],
    saved: Vec<(Weak, bool, bool)>,
    open: bool,
}
#[derive(Clone, Copy)]
struct BindingReturn {
    book: Weak,
    settings: Weak,
    input: Weak,
    playing: bool,
}
thread_local! {
    static PAGES: RefCell<Vec<Page>> = const { RefCell::new(Vec::new()) };
    static PAUSE_PAGES: RefCell<Vec<PausePage>> = const { RefCell::new(Vec::new()) };
    static BINDING_RETURN: Cell<Option<BindingReturn>> = const { Cell::new(None) };
    static TEXTURES: RefCell<[Option<Weak>; ART.len()]> = const { RefCell::new([None; ART.len()]) };
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static CONSOLE_PAINT: Cell<Option<(*mut UObject, *mut UObject)>> = const { Cell::new(None) };
}

pub(crate) fn active() -> bool {
    ACTIVE.with(Cell::get)
}

struct ConsolePainting(Option<(*mut UObject, *mut UObject)>);
impl Drop for ConsolePainting {
    fn drop(&mut self) {
        CONSOLE_PAINT.with(|context| context.set(self.0));
    }
}

/// Restores the outer console context on synchronous reentry and script errors.
pub(crate) fn drawing_console(console: *mut UObject, canvas: *mut UObject) -> impl Drop {
    ConsolePainting(CONSOLE_PAINT.with(|context| context.replace(Some((console, canvas)))))
}

struct Guard<T>(T);
impl<T> Drop for Guard<T> {
    fn drop(&mut self) {
        ACTIVE.with(|active| active.set(false));
    }
}

unsafe fn class_function(a: CoreAccess<'_>, class: *mut UClass, name: &str) -> RuntimeResult<*mut UFunction> {
    let f = unsafe {
        a.find_field(class.cast(), a.intern_str(name, FindName::Find)?, a.native_class("Core.Function")?)
    }
    .cast::<UFunction>();
    if f.is_null() { Err(RuntimeError::new(&format!("Retail frontend missing {name}"))) } else { Ok(f) }
}

/// Suppress the stock title page's quit dialog for one Escape press only.
/// FEBook still owns the return-valued dispatch and one-level Escape navigation.
///
/// # Safety
/// Core, console and its registered frontend page must outlive the returned guard.
pub(crate) unsafe fn install_escape_input(
    a: CoreAccess<'_>,
    console: *mut UObject,
    key: i32,
    action: i32,
) -> RuntimeResult<Option<impl Drop + '_>> {
    if key != 27 || action != crate::input::IST_PRESS {
        return Ok(None);
    }
    let main = PAGES.with(|pages| -> RuntimeResult<Option<Weak>> {
        for p in pages.borrow().iter().filter(|p| p.activated && p.page.live(a)) {
            let root = unsafe { object(a, p.page.p, "Root")? };
            if live(a, root) && unsafe { object(a, root, "Console")? } == console {
                return Ok(Some(p.page));
            }
        }
        Ok(None)
    })?;
    let Some(main) = main else {
        return Ok(None);
    };
    let book = unsafe { object(a, main.p, "book")? };
    if !live(a, book)
        || unsafe { object(a, book, "curPage")? } != main.p
        || unsafe { read_boolean(a, book, "bGamePlaying")? }
    {
        return Ok(None);
    }
    let base =
        unsafe { a.find_object_by_name(a.native_class("Core.Class")?, hp2_core::lit!("HGame.baseFEPage"))? }
            .ok_or_else(|| RuntimeError::new("Retail frontend base page class missing"))?
            .cast::<UClass>();
    let from = unsafe { class_function(a, (*main.p).class.cast(), "KeyEvent")? };
    let to = unsafe { class_function(a, base, "KeyEvent")? };
    if unsafe {
        (*from).parms_size != (*to).parms_size || (*from).return_value_offset != (*to).return_value_offset
    } {
        return Err(RuntimeError::new("Retail frontend Escape frame mismatch"));
    }
    // The redirected function allocates its own locals; only the caller's
    // parameter/return frame must match, not the stock quit dialog's local slot.
    for (name, kind, width) in [
        ("Key", "Core.ByteProperty", 1),
        ("Action", "Core.ByteProperty", 1),
        ("Delta", "Core.FloatProperty", 4),
        ("ReturnValue", "Core.BoolProperty", 4),
    ] {
        let limit = usize::from(unsafe { (*from).parms_size });
        if unsafe {
            field(a, from.cast(), name, kind, width, limit, true)?
                != field(a, to.cast(), name, kind, width, limit, true)?
        } {
            return Err(RuntimeError::new("Retail frontend Escape parameter mismatch"));
        }
    }
    Ok(Some(unsafe { a.install_script_redirect(main.p, from, to)? }))
}

unsafe fn param(
    a: CoreAccess<'_>,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
    name: &str,
    kind: &str,
    width: usize,
) -> RuntimeResult<*const u8> {
    let expected = usize::from(unsafe { (*function).parms_size });
    if params.is_null() || size < expected {
        return Err(RuntimeError::new("Retail frontend invalid parameters"));
    }
    let offset = unsafe { field(a, function.cast(), name, kind, width, expected, true)? };
    Ok(unsafe { params.add(offset) })
}

fn page(a: CoreAccess<'_>, receiver: *mut UObject) -> Option<Page> {
    PAGES.with(|pages| {
        let mut pages = pages.borrow_mut();
        pages.retain(|p| p.page.live(a) && p.buttons.iter().all(|b| b.live(a)));
        pages.iter().find(|p| p.page.p == receiver).copied()
    })
}

fn pause_page(a: CoreAccess<'_>, receiver: *mut UObject) -> Option<PausePage> {
    PAUSE_PAGES.with(|pages| {
        let mut pages = pages.borrow_mut();
        pages.retain(|p| {
            p.page.live(a) && p.entry.live(a) && p.input.live(a) && p.buttons.iter().all(|b| b.live(a))
        });
        pages.iter().find(|p| p.page.p == receiver).cloned()
    })
}

pub(crate) fn heading(a: CoreAccess<'_>, receiver: *mut UObject) -> Option<&'static str> {
    let p = page(a, receiver).filter(|p| p.activated)?;
    Some(match p.screen {
        Screen::Main => "Main Menu",
        Screen::Options => "Options",
        Screen::New => "New Game",
        Screen::Load => "Load Game",
        Screen::Confirm(_) => "Replace Game",
        Screen::Quit => "Quit",
        Screen::Loading => "Loading",
    })
}

pub(crate) fn pause_options_open(a: CoreAccess<'_>, receiver: *mut UObject) -> bool {
    PAUSE_PAGES.with(|pages| pages.borrow().iter().any(|p| p.page.p == receiver && p.page.live(a) && p.open))
}

/// Only the pause summary moves; gameplay counts keep their item-specific anchors.
pub(crate) unsafe fn pause_count_anchor(
    a: CoreAccess<'_>,
    canvas: *mut UObject,
    x: i32,
    y: i32,
    scale: f32,
    size: (f32, f32),
) -> RuntimeResult<Option<(f32, f32)>> {
    use crate::ui_theme::{CONTENT_W, CONTENT_X, NAV_H, NAV_STEP, NAV_Y};
    if stock_menus() || x != (CONTENT_X * scale) as i32 {
        return Ok(None);
    }
    let Some(row) = (0..5).find(|&row| y == ((NAV_Y + row as f32 * NAV_STEP) * scale) as i32) else {
        return Ok(None);
    };
    let Some((console, painting_canvas)) = CONSOLE_PAINT.with(Cell::get) else {
        return Ok(None);
    };
    if canvas != painting_canvas {
        return Ok(None);
    }
    PAUSE_PAGES.with(|pages| {
        for p in pages.borrow().iter().filter(|p| p.page.live(a)) {
            let root = unsafe { object(a, p.page.p, "Root")? };
            if !live(a, root) || unsafe { object(a, root, "Console")? } != console {
                continue;
            }
            let book = unsafe { object(a, p.page.p, "book")? };
            if !live(a, book)
                || unsafe { object(a, book, "curPage")? } != p.page.p
                || !unsafe { read_boolean(a, console, "bUWindowActive")? }
            {
                return Ok(None);
            }
            return Ok(Some((
                (CONTENT_X + CONTENT_W - 52.) * scale - size.0 / 2.,
                (NAV_Y + row as f32 * NAV_STEP + NAV_H / 2.) * scale - size.1 / 2.,
            )));
        }
        Ok(None)
    })
}

fn stock_menus() -> bool {
    std::env::var_os("HP2_STOCK_MENUS").as_deref() == Some(std::ffi::OsStr::new("1"))
}

fn binding_return(a: CoreAccess<'_>, book: *mut UObject) -> Option<BindingReturn> {
    BINDING_RETURN.with(|slot| {
        let saved = slot.get()?;
        if !saved.book.live(a) || !saved.settings.live(a) || !saved.input.live(a) {
            slot.set(None);
            return None;
        }
        (saved.book.p == book).then_some(saved)
    })
}

/// Open the stock keybinding page from the modern Input section.
///
/// # Safety
/// `page` must be a live Sound/Video page owned by the current book.
pub(crate) unsafe fn open_input_bindings(a: CoreAccess<'_>, page: *mut UObject) -> RuntimeResult<()> {
    if !live(a, page) {
        return Err(RuntimeError::new("Retail Input settings page is gone"));
    }
    let book = unsafe { object(a, page, "book")? };
    if !live(a, book) || unsafe { object(a, book, "curPage")? } != page {
        return Err(RuntimeError::new("Retail Input settings book is unavailable"));
    }
    let input = unsafe { object(a, book, "InputPage")? };
    if !live(a, input) {
        return Err(RuntimeError::new("Retail keybindings page is unavailable"));
    }
    let saved = BindingReturn {
        book: unsafe { Weak::new(book) },
        settings: unsafe { Weak::new(page) },
        input: unsafe { Weak::new(input) },
        playing: unsafe { read_boolean(a, book, "bGamePlaying")? },
    };
    BINDING_RETURN.with(|slot| slot.set(Some(saved)));
    if let Err(error) =
        unsafe { invoke(a, book, "ChangePageNamed", &[("Name", V::S("INPUT"))], &[], ptr::null_mut()) }
    {
        BINDING_RETURN.with(|slot| slot.set(None));
        return Err(error);
    }
    Ok(())
}

/// Shows or hides a control the way stock UWindow does. Stock tick, paint and hit
/// testing see linked children, not `bWindowVisible`; a linked control flagged hidden
/// stays clickable, and the click's `ShowChildWindow` relinks the last child to itself.
unsafe fn set_shown(a: CoreAccess<'_>, window: *mut UObject, shown: bool) -> RuntimeResult<()> {
    if unsafe { read_boolean(a, window, "bWindowVisible")? } == shown {
        return Ok(());
    }
    let parent = unsafe { object(a, window, "ParentWindow")? };
    if !live(a, parent) {
        return Err(RuntimeError::new("Retail frontend control has no parent window"));
    }
    let name = if shown { "ShowChildWindow" } else { "HideChildWindow" };
    unsafe {
        invoke(a, parent, name, &[("Child", V::Obj(window))], &[], ptr::null_mut())?;
    }
    Ok(())
}

unsafe fn create_pause(a: CoreAccess<'_>, receiver: *mut UObject) -> RuntimeResult<()> {
    let entry = unsafe { object(a, receiver, "SoundVideoButton")? };
    let input = unsafe { object(a, receiver, "InputButton")? };
    if !live(a, entry) || !live(a, input) {
        return Err(RuntimeError::new("Retail pause options controls unavailable"));
    }
    let page = unsafe { Weak::new(receiver) };
    let mut buttons = [page; 6];
    for (i, (stored, label)) in
        buttons.iter_mut().zip(["Display", "Graphics", "Audio", "Gameplay", "Input", "Back"]).enumerate()
    {
        let y = if i == 5 { crate::ui_theme::BACK_Y } else { TOP + STEP * i as f32 };
        let button = unsafe {
            create_control(a, receiver, a.native_class("UWindow.UWindowButton")?, LEFT, y, WIDTH, HEIGHT)?
        };
        unsafe {
            set_shown(a, button, false)?;
            boolean(a, button, "bAcceptsFocus", false)?;
            invoke(a, button, "SetFont", &[("NewFont", V::I(4))], &[], ptr::null_mut())?;
            invoke(a, button, "SetText", &[("NewText", V::S(label))], &[], ptr::null_mut())?;
            prop(a, button, "TextColor", "Core.StructProperty", 4)?
                .cast::<[u8; 4]>()
                .write_unaligned([255, 245, 210, 255]);
            prop(a, button, "OverColor", "Core.StructProperty", 4)?
                .cast::<[u8; 4]>()
                .write_unaligned([255, 205, 96, 255]);
            boolean(a, button, "bColorOver", true)?;
            prop(a, button, "Align", "Core.ByteProperty", 1)?.write_unaligned(2);
            *stored = Weak::new(button);
        }
    }
    unsafe {
        invoke(a, entry, "SetText", &[("NewText", V::S("Options"))], &[], ptr::null_mut())?;
        invoke(a, entry, "SetFont", &[("NewFont", V::I(4))], &[], ptr::null_mut())?;
        prop(a, entry, "TextColor", "Core.StructProperty", 4)?
            .cast::<[u8; 4]>()
            .write_unaligned([255, 245, 210, 255]);
        prop(a, entry, "Align", "Core.ByteProperty", 1)?.write_unaligned(2);
        let slot =
            prop(a, entry, "ToolTipString", "Core.StrProperty", size_of::<TArrayRaw>())?.cast::<TArrayRaw>();
        let mut text = slot.read_unaligned();
        let result = a.write_vm_fstring_result(
            &mut text,
            &"Options".chars().map(|c| c as hp2_core::ansi::Tchar).collect::<Vec<_>>(),
        );
        slot.write_unaligned(text);
        result?;
        set_shown(a, input, false)?;
        boolean(a, input, "bAcceptsFocus", false)?;
    }
    let p = PausePage {
        page,
        entry: unsafe { Weak::new(entry) },
        input: unsafe { Weak::new(input) },
        buttons,
        saved: Vec::new(),
        open: false,
    };
    PAUSE_PAGES.with(|pages| {
        let mut pages = pages.borrow_mut();
        pages.retain(|old| old.page.live(a) && old.page.p != receiver);
        pages.push(p);
    });
    Ok(())
}

unsafe fn pause_options(a: CoreAccess<'_>, p: PausePage, open: bool) -> RuntimeResult<()> {
    unsafe { set_pause_options(a, p, open, stock_menus()) }
}

/// With `stock`, stock UWindow input reaches the page, so its own controls leave the
/// window list while Options is open (see `set_shown`). Otherwise the stock handlers are
/// swallowed and the mirrored view still lists the hidden pause counters.
unsafe fn set_pause_options(a: CoreAccess<'_>, p: PausePage, open: bool, stock: bool) -> RuntimeResult<()> {
    if p.open == open {
        return Ok(());
    }
    let saved = if open {
        let mut saved = Vec::new();
        for (child, _) in unsafe { children(a, p.page.p) } {
            if p.buttons.iter().any(|button| button.p == child) {
                continue;
            }
            saved.push((
                unsafe { Weak::new(child) },
                unsafe { read_boolean(a, child, "bWindowVisible")? },
                unsafe { read_boolean(a, child, "bAcceptsFocus")? },
            ));
        }
        saved
    } else {
        p.saved.clone()
    };
    for (child, visible, focus) in &saved {
        if child.live(a) {
            unsafe {
                if stock && *visible {
                    set_shown(a, child.p, !open)?;
                } else {
                    boolean(a, child.p, "bWindowVisible", !open && *visible)?;
                }
                boolean(a, child.p, "bAcceptsFocus", !open && *focus)?;
            }
        }
    }
    for button in p.buttons {
        if !button.live(a) {
            return Err(RuntimeError::new("Retail pause options button is gone"));
        }
        unsafe {
            set_shown(a, button.p, open)?;
            boolean(a, button.p, "bAcceptsFocus", open)?;
        }
    }
    PAUSE_PAGES.with(|pages| {
        if let Some(page) = pages.borrow_mut().iter_mut().find(|page| page.page.p == p.page.p) {
            page.open = open;
            page.saved = if open { saved } else { Vec::new() };
        }
    });
    if std::env::var_os("HP2_UI_DEBUG").is_some() {
        let book = unsafe { object(a, p.page.p, "book")? };
        if !live(a, book) {
            return Err(RuntimeError::new("Retail pause book unavailable"));
        }
        let playing = unsafe { read_boolean(a, book, "bGamePlaying")? };
        let screen = if open { "Options labels=Display|Graphics|Audio|Gameplay|Input|Back" } else { "Pause" };
        let line = format!("HP2_RETAIL_PAUSE screen={screen} playing={playing}");
        a.emit_log(a.intern_str("Log", FindName::Add)?, &line.chars().map(u32::from).collect::<Vec<_>>())?;
    }
    Ok(())
}

unsafe fn backdrop_texture(a: CoreAccess<'_>, index: usize) -> RuntimeResult<*mut UObject> {
    if let Some(texture) = TEXTURES.with(|textures| textures.borrow()[index]).filter(|t| t.live(a)) {
        return Ok(texture.p);
    }
    let texture =
        unsafe { a.static_load_object(a.native_class("Engine.Texture")?, ptr::null_mut(), ART[index], 0)? };
    if !live(a, texture) {
        return Err(RuntimeError::new("Retail frontend artwork is unavailable"));
    }
    let weak = unsafe { Weak::new(texture) };
    TEXTURES.with(|textures| textures.borrow_mut()[index] = Some(weak));
    Ok(texture)
}

fn activate(a: CoreAccess<'_>, receiver: *mut UObject) -> bool {
    PAGES.with(|pages| {
        let mut pages = pages.borrow_mut();
        if let Some(p) = pages
            .iter_mut()
            .find(|p| p.page.p == receiver && p.page.live(a) && p.buttons.iter().all(|b| b.live(a)))
        {
            p.activated = true;
            true
        } else {
            false
        }
    })
}

fn set_screen(a: CoreAccess<'_>, receiver: *mut UObject, screen: Screen) -> RuntimeResult<Page> {
    PAGES.with(|pages| {
        let mut pages = pages.borrow_mut();
        let p = pages
            .iter_mut()
            .find(|p| p.page.p == receiver && p.page.live(a) && p.buttons.iter().all(|b| b.live(a)))
            .ok_or_else(|| RuntimeError::new("Retail frontend page is gone"))?;
        p.screen = screen;
        Ok(*p)
    })
}

unsafe fn configure(a: CoreAccess<'_>, p: Page) -> RuntimeResult<()> {
    let occupied = match p.screen {
        Screen::New | Screen::Load => Some(retail_frontend_actions::occupied_slots(a)?),
        _ => None,
    };
    let mut captions: [Option<String>; COUNT] = std::array::from_fn(|_| None);
    match p.screen {
        Screen::Main => {
            for (i, s) in ["New Game", "Load Game", "Options", "Credits", "Quit"].into_iter().enumerate() {
                captions[i] = Some(s.into());
            }
        }
        Screen::Options => {
            for (i, s) in
                ["Display", "Graphics", "Audio", "Gameplay", "Input", "Back"].into_iter().enumerate()
            {
                captions[i] = Some(s.into());
            }
        }
        Screen::New | Screen::Load => {
            let slots = occupied.ok_or_else(|| RuntimeError::new("Retail frontend slot state missing"))?;
            for i in 0..6 {
                captions[i] = Some(format!("Slot {}  -  {}", i + 1, if slots[i] { "Used" } else { "Empty" }));
            }
            if matches!(p.screen, Screen::Load) {
                if retail_frontend_actions::has_legacy_save(a)? {
                    captions[6] = Some("Existing saved game".into());
                }
                captions[7] = Some("Back".into());
            } else {
                captions[6] = Some("Back".into());
            }
        }
        Screen::Confirm(_) => {
            for (i, s) in
                ["Replace this saved game?", "Yes, replace game", "No, go back"].into_iter().enumerate()
            {
                captions[i] = Some(s.into());
            }
        }
        Screen::Quit => {
            for (i, s) in ["Quit the game?", "Yes, quit", "No, go back"].into_iter().enumerate() {
                captions[i] = Some(s.into());
            }
        }
        Screen::Loading => captions[0] = Some("Loading game...".into()),
    }
    // Hide every control first so the shown ones relink in index order.
    for button in &p.buttons {
        if !p.page.live(a) || !button.live(a) {
            return Err(RuntimeError::new("Retail frontend control is gone"));
        }
        unsafe {
            set_shown(a, button.p, false)?;
        }
    }
    for (i, button) in p.buttons.iter().enumerate() {
        let label = captions[i].as_deref();
        let (x, y, w) = match p.screen {
            Screen::New | Screen::Load if i < 6 || matches!(p.screen, Screen::Load) && i == 6 => {
                (crate::ui_theme::CONTENT_X, TOP + STEP * i as f32, crate::ui_theme::CONTENT_W)
            }
            Screen::New | Screen::Load => (LEFT, crate::ui_theme::BACK_Y, WIDTH),
            Screen::Confirm(_) | Screen::Quit if i == 0 => {
                (crate::ui_theme::CONTENT_X, TOP, crate::ui_theme::CONTENT_W)
            }
            Screen::Confirm(_) | Screen::Quit => (LEFT, TOP + STEP * (i - 1) as f32, WIDTH),
            Screen::Options if i == 5 => (LEFT, crate::ui_theme::BACK_Y, WIDTH),
            Screen::Loading => (crate::ui_theme::CONTENT_X, TOP, crate::ui_theme::CONTENT_W),
            _ => (LEFT, TOP + STEP * i as f32, WIDTH),
        };
        unsafe {
            for (name, value) in [("WinLeft", x), ("WinTop", y), ("WinWidth", w), ("WinHeight", HEIGHT)] {
                prop(a, button.p, name, "Core.FloatProperty", 4)?.cast::<f32>().write_unaligned(value);
            }
            set_shown(a, button.p, label.is_some())?;
            let disabled = matches!(p.screen, Screen::Loading)
                || matches!(p.screen, Screen::Confirm(_) | Screen::Quit) && i == 0
                || matches!(p.screen, Screen::Load) && i < 6 && !occupied.unwrap_or([false; 6])[i];
            boolean(a, button.p, "bAcceptsFocus", label.is_some() && !disabled)?;
            boolean(a, button.p, "bDisabled", disabled)?;
            if let Some(label) = label {
                invoke(a, button.p, "SetText", &[("NewText", V::S(label))], &[], ptr::null_mut())?;
            }
        }
    }
    if std::env::var_os("HP2_UI_DEBUG").is_some()
        && matches!(p.screen, Screen::Main | Screen::Options | Screen::New | Screen::Load | Screen::Quit)
    {
        let screen = match p.screen {
            Screen::Main => "Main",
            Screen::Options => "Options",
            Screen::New => "New",
            Screen::Load => "Load",
            Screen::Quit => "Quit",
            _ => unreachable!(),
        };
        let labels = captions.iter().flatten().map(String::as_str).collect::<Vec<_>>().join("|");
        let line = format!("HP2_RETAIL_HUB screen={screen} labels={labels}");
        a.emit_log(a.intern_str("Log", FindName::Add)?, &line.chars().map(u32::from).collect::<Vec<_>>())?;
    }
    Ok(())
}

unsafe fn create(a: CoreAccess<'_>, receiver: *mut UObject) -> RuntimeResult<()> {
    let base = unsafe { find_class(a, "HGame.baseFEPage")? }
        .ok_or_else(|| RuntimeError::new("Retail frontend base page unavailable"))?;
    let created = unsafe { class_function(a, base, "Created")? };
    let button_class = a.native_class("UWindow.UWindowButton")?;
    unsafe {
        invoke_resolved(a, receiver, created, &[], &[], ptr::null_mut())?;
    }
    let page = unsafe { Weak::new(receiver) };
    let mut buttons = [page; COUNT];
    for (i, stored) in buttons.iter_mut().enumerate() {
        let button =
            unsafe { create_control(a, receiver, button_class, LEFT, TOP + STEP * i as f32, WIDTH, HEIGHT)? };
        unsafe {
            set_shown(a, button, false)?;
            boolean(a, button, "bAcceptsFocus", false)?;
            invoke(a, button, "SetFont", &[("NewFont", V::I(4))], &[], ptr::null_mut())?;
            prop(a, button, "TextColor", "Core.StructProperty", 4)?
                .cast::<[u8; 4]>()
                .write_unaligned([255, 245, 210, 255]);
            prop(a, button, "OverColor", "Core.StructProperty", 4)?
                .cast::<[u8; 4]>()
                .write_unaligned([255, 205, 96, 255]);
            boolean(a, button, "bColorOver", true)?;
            prop(a, button, "Align", "Core.ByteProperty", 1)?.write_unaligned(2);
            *stored = Weak::new(button);
        }
    }
    let p = Page { page, buttons, screen: Screen::Main, activated: false };
    PAGES.with(|pages| {
        let mut pages = pages.borrow_mut();
        pages.retain(|old| old.page.live(a) && old.page.p != receiver);
        pages.push(p);
    });
    unsafe { configure(a, p) }
}

unsafe fn book(a: CoreAccess<'_>, p: Page) -> RuntimeResult<*mut UObject> {
    if !p.page.live(a) {
        return Err(RuntimeError::new("Retail frontend page is gone"));
    }
    let book = unsafe { object(a, p.page.p, "book")? };
    if !live(a, book) {
        return Err(RuntimeError::new("Retail frontend book unavailable"));
    }
    Ok(book)
}

unsafe fn console(a: CoreAccess<'_>, p: Page) -> RuntimeResult<*mut UObject> {
    let root = unsafe { object(a, p.page.p, "Root")? };
    if !live(a, root) {
        return Err(RuntimeError::new("Retail frontend root unavailable"));
    }
    let console = unsafe { object(a, root, "Console")? };
    if !live(a, console) {
        return Err(RuntimeError::new("Retail frontend console unavailable"));
    }
    Ok(console)
}

unsafe fn navigate(a: CoreAccess<'_>, p: Page, destination: &str) -> RuntimeResult<()> {
    let book = unsafe { book(a, p)? };
    unsafe {
        invoke(a, book, "ChangePageNamed", &[("Name", V::S(destination))], &[], ptr::null_mut())?;
    }
    Ok(())
}

unsafe fn start(a: CoreAccess<'_>, p: Page, action: Start) -> RuntimeResult<()> {
    let result = (|| -> RuntimeResult<()> {
        let console = unsafe { console(a, p)? };
        unsafe {
            match action {
                Start::New(slot) => retail_frontend_actions::new_game(a, console, slot),
                Start::Load(slot) => retail_frontend_actions::load_game(a, console, slot),
                Start::Legacy => retail_frontend_actions::load_legacy(a, console),
            }
        }
    })();
    if let Err(error) = result {
        if !p.page.live(a) {
            return Err(error);
        }
        let context = match action {
            Start::New(slot) => format!("start slot {}", slot + 1),
            Start::Load(slot) => format!("load slot {}", slot + 1),
            Start::Legacy => "load existing saved game".into(),
        };
        let message = format!("Could not {context}: {error}");
        let mut dialog: *mut UObject = ptr::null_mut();
        unsafe {
            invoke(
                a,
                p.page.p,
                "doHPMessageBox",
                &[("msg", V::S(&message)), ("textButton1", V::S("Back"))],
                &[],
                (&raw mut dialog).cast(),
            )?;
        }
        if !live(a, dialog) {
            return Err(RuntimeError::new("Retail frontend could not display the game error"));
        }
        return Ok(());
    }
    unsafe { configure(a, set_screen(a, p.page.p, Screen::Loading)?) }
}

unsafe fn choose(a: CoreAccess<'_>, p: Page, index: usize) -> RuntimeResult<()> {
    let next = match p.screen {
        Screen::Main => match index {
            0 => Some(Screen::New),
            1 => Some(Screen::Load),
            2 => Some(Screen::Options),
            3 => {
                unsafe {
                    navigate(a, p, "CREDITSPAGE")?;
                }
                None
            }
            4 => Some(Screen::Quit),
            _ => None,
        },
        Screen::Options => match index {
            0..=4 => {
                let section = match index {
                    0 => SettingsSection::Display,
                    1 => SettingsSection::Graphics,
                    2 => SettingsSection::Audio,
                    3 => SettingsSection::Gameplay,
                    _ => SettingsSection::Input,
                };
                select_settings_section(section);
                unsafe {
                    navigate(a, p, "SOUNDVIDEO")?;
                }
                None
            }
            5 => Some(Screen::Main),
            _ => None,
        },
        Screen::New if index < 6 => {
            if retail_frontend_actions::occupied_slots(a)?[index] {
                Some(Screen::Confirm(index as u8))
            } else {
                unsafe {
                    start(a, p, Start::New(index as u8))?;
                }
                None
            }
        }
        Screen::Load if index < 6 => {
            if retail_frontend_actions::occupied_slots(a)?[index] {
                unsafe {
                    start(a, p, Start::Load(index as u8))?;
                }
            }
            None
        }
        Screen::Load if index == 6 => {
            if retail_frontend_actions::has_legacy_save(a)? {
                unsafe {
                    start(a, p, Start::Legacy)?;
                }
            }
            None
        }
        Screen::New if index == 6 => Some(Screen::Main),
        Screen::Load if index == 7 => Some(Screen::Main),
        Screen::Confirm(slot) if index == 1 => {
            unsafe {
                start(a, p, Start::New(slot))?;
            }
            None
        }
        Screen::Confirm(_) if index == 2 => Some(Screen::New),
        Screen::Quit if index == 1 => {
            let root = unsafe { object(a, p.page.p, "Root")? };
            if !live(a, root) {
                return Err(RuntimeError::new("Retail frontend root unavailable"));
            }
            unsafe {
                invoke(a, root, "DoQuitGame", &[], &[], ptr::null_mut())?;
            }
            None
        }
        Screen::Quit if index == 2 => Some(Screen::Main),
        _ => None,
    };
    if let Some(screen) = next {
        unsafe {
            configure(a, set_screen(a, p.page.p, screen)?)?;
        }
    }
    Ok(())
}

unsafe fn before(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    use ScriptPreCallDecision::{Consume, Continue};
    if !live(a, receiver) {
        return Ok(Continue);
    }
    let class = class_name_of(a, receiver);
    let name = name_of(a, function.cast());
    if !stock_menus() && class == "FEBook" && name == "ScaleAndDraw" {
        return Ok(Consume);
    }
    if class == "FEMainPage" {
        match name.as_str() {
            "Created" => {
                unsafe {
                    create(a, receiver)?;
                }
                return Ok(Consume);
            }
            "BeforePaint" => return Ok(Consume),
            "Notify" => {
                let Some(p) = page(a, receiver) else {
                    return Err(RuntimeError::new("Retail frontend page not initialized"));
                };
                let event = unsafe { *param(a, function, params, size, "E", "Core.ByteProperty", 1)? };
                let sender = unsafe {
                    param(a, function, params, size, "C", "Core.ObjectProperty", size_of::<*mut c_void>())?
                        .cast::<*mut UObject>()
                        .read_unaligned()
                };
                if event == 2
                    && let Some(index) = p.buttons.iter().position(|b| b.p == sender && b.live(a))
                {
                    unsafe {
                        choose(a, p, index)?;
                    }
                }
                return Ok(Consume);
            }
            _ => {}
        }
    }
    if class == "FEInGamePage"
        && name == "Notify"
        && let Some(p) = pause_page(a, receiver)
    {
        let book = unsafe { object(a, receiver, "book")? };
        if live(a, book) && unsafe { read_boolean(a, book, "bGamePlaying")? } {
            let event = unsafe { *param(a, function, params, size, "E", "Core.ByteProperty", 1)? };
            let sender = unsafe {
                param(a, function, params, size, "C", "Core.ObjectProperty", size_of::<*mut c_void>())?
                    .cast::<*mut UObject>()
                    .read_unaligned()
            };
            if event == 2 && !p.open && sender == p.entry.p {
                unsafe {
                    pause_options(a, p, true)?;
                }
                return Ok(Consume);
            }
            if p.open {
                if event == 2
                    && let Some(index) = p.buttons.iter().position(|b| b.p == sender && b.live(a))
                {
                    if index == 5 {
                        unsafe {
                            pause_options(a, p, false)?;
                        }
                    } else {
                        select_settings_section(match index {
                            0 => SettingsSection::Display,
                            1 => SettingsSection::Graphics,
                            2 => SettingsSection::Audio,
                            3 => SettingsSection::Gameplay,
                            _ => SettingsSection::Input,
                        });
                        unsafe {
                            invoke(
                                a,
                                book,
                                "ChangePageNamed",
                                &[("Name", V::S("SOUNDVIDEO"))],
                                &[],
                                ptr::null_mut(),
                            )?;
                        }
                        if std::env::var_os("HP2_UI_DEBUG").is_some() {
                            let current = unsafe { object(a, book, "curPage")? };
                            if !live(a, current) {
                                return Err(RuntimeError::new("Retail pause destination unavailable"));
                            }
                            let line = format!(
                                "HP2_RETAIL_PAUSE destination={} playing={}",
                                class_name_of(a, current),
                                unsafe { read_boolean(a, book, "bGamePlaying")? }
                            );
                            a.emit_log(
                                a.intern_str("Log", FindName::Add)?,
                                &line.chars().map(u32::from).collect::<Vec<_>>(),
                            )?;
                        }
                    }
                }
                return Ok(Consume);
            }
        }
    }
    if class == "FEBook" && name == "ChangePage" {
        if let Some(saved) = binding_return(a, receiver) {
            let current = unsafe { object(a, receiver, "curPage")? };
            if current == saved.input.p {
                let destination = unsafe {
                    param(a, function, params, size, "Page", "Core.ObjectProperty", size_of::<*mut c_void>())?
                        .cast::<*mut UObject>()
                        .read_unaligned()
                };
                let main = unsafe { object(a, receiver, "MainPage")? };
                let in_game = unsafe { object(a, receiver, "InGamePage")? };
                let playing = unsafe { read_boolean(a, receiver, "bGamePlaying")? };
                BINDING_RETURN.with(|slot| slot.set(None));
                if playing == saved.playing
                    && (destination == saved.settings.p || destination == main || destination == in_game)
                {
                    select_settings_section(SettingsSection::Input);
                    if destination != saved.settings.p {
                        unsafe {
                            invoke(
                                a,
                                receiver,
                                "ChangePage",
                                &[("Page", V::Obj(saved.settings.p))],
                                &[],
                                ptr::null_mut(),
                            )?;
                        }
                        return Ok(Consume);
                    }
                }
            }
        }
        let main = unsafe { object(a, receiver, "MainPage")? };
        if live(a, main)
            && page(a, main).is_some_and(|p| p.activated)
            && !unsafe { read_boolean(a, receiver, "bGamePlaying")? }
        {
            let destination = unsafe {
                param(a, function, params, size, "Page", "Core.ObjectProperty", size_of::<*mut c_void>())?
                    .cast::<*mut UObject>()
                    .read_unaligned()
            };
            let in_game = unsafe { object(a, receiver, "InGamePage")? };
            // The staging world is not a running game. Stock subpage returns
            // must lead to the title menu, never the in-game pause screen.
            if live(a, in_game) && destination == in_game {
                unsafe {
                    invoke(a, receiver, "ChangePage", &[("Page", V::Obj(main))], &[], ptr::null_mut())?;
                }
                return Ok(Consume);
            }
        }
    }
    if class == "FEBook" && name == "DoEscapeFromPage" {
        let current = unsafe { object(a, receiver, "curPage")? };
        if !stock_menus()
            && (crate::ui_pages::dismiss_popup(a, current) || crate::ui_mirror::dismiss_popup(a, current))
        {
            return Ok(Consume);
        }
        let main = unsafe { object(a, receiver, "MainPage")? };
        if live(a, main)
            && current == main
            && !unsafe { read_boolean(a, receiver, "bGamePlaying")? }
            && let Some(p) = page(a, main).filter(|p| p.activated)
        {
            let previous = match p.screen {
                Screen::Options | Screen::New | Screen::Load | Screen::Quit => Some(Screen::Main),
                Screen::Confirm(_) => Some(Screen::New),
                Screen::Main | Screen::Loading => None,
            };
            if let Some(screen) = previous {
                unsafe {
                    configure(a, set_screen(a, main, screen)?)?;
                }
            }
        }
    }
    if class == "FEBook" && name == "CloseBook" {
        let current = unsafe { object(a, receiver, "curPage")? };
        if let Some(saved) = binding_return(a, receiver)
            && current == saved.input.p
            && unsafe { read_boolean(a, receiver, "bGamePlaying")? } == saved.playing
        {
            BINDING_RETURN.with(|slot| slot.set(None));
            select_settings_section(SettingsSection::Input);
            unsafe {
                invoke(
                    a,
                    receiver,
                    "ChangePage",
                    &[("Page", V::Obj(saved.settings.p))],
                    &[],
                    ptr::null_mut(),
                )?;
            }
            return Ok(Consume);
        }
        let main = unsafe { object(a, receiver, "MainPage")? };
        let in_game = unsafe { object(a, receiver, "InGamePage")? };
        if live(a, in_game)
            && unsafe { read_boolean(a, receiver, "bGamePlaying")? }
            && let Some(p) = pause_page(a, in_game).filter(|p| p.open)
        {
            if current == in_game {
                unsafe {
                    pause_options(a, p, false)?;
                }
                return Ok(Consume);
            }
            let sound = unsafe { object(a, receiver, "SoundVideoPage")? };
            let input = unsafe { object(a, receiver, "InputPage")? };
            if current == sound || current == input {
                unsafe {
                    invoke(a, receiver, "ChangePage", &[("Page", V::Obj(in_game))], &[], ptr::null_mut())?;
                }
                return Ok(Consume);
            }
        }
        if live(a, current)
            && live(a, main)
            && page(a, main).is_some_and(|p| p.activated)
            && !unsafe { read_boolean(a, receiver, "bGamePlaying")? }
        {
            if current != main {
                unsafe {
                    invoke(a, receiver, "ChangePage", &[("Page", V::Obj(main))], &[], ptr::null_mut())?;
                    invoke(a, main, "ShowWindow", &[], &[], ptr::null_mut())?;
                }
            }
            return Ok(Consume);
        }
    }
    Ok(Continue)
}

unsafe fn after(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<()> {
    if !live(a, receiver) {
        return Ok(());
    }
    let class = class_name_of(a, receiver);
    let name = name_of(a, function.cast());
    if class == "FEInGamePage" && name == "Created" {
        unsafe {
            create_pause(a, receiver)?;
        }
    }
    if class == "FEBook" && name == "ChangePage" {
        let current = unsafe { object(a, receiver, "curPage")? };
        let main = unsafe { object(a, receiver, "MainPage")? };
        if std::env::var_os("HP2_UI_DEBUG").is_some() && live(a, main) && live(a, current) {
            let line = unsafe {
                format!(
                    "HP2_RETAIL_PAGE selected={} main_visible={} playing={}",
                    class_name_of(a, current),
                    read_boolean(a, main, "bWindowVisible")?,
                    read_boolean(a, receiver, "bGamePlaying")?
                )
            };
            a.emit_log(
                a.intern_str("Log", FindName::Add)?,
                &line.chars().map(u32::from).collect::<Vec<_>>(),
            )?;
        }
        if live(a, main) && current == main && activate(a, main) {
            unsafe {
                invoke(a, main, "ShowWindow", &[], &[], ptr::null_mut())?;
            }
        }
    } else if class == "FEBook" && name == "CloseBook" && std::env::var_os("HP2_UI_DEBUG").is_some() {
        let line = format!("HP2_RETAIL_BOOK closed playing={}", unsafe {
            read_boolean(a, receiver, "bGamePlaying")?
        });
        a.emit_log(a.intern_str("Log", FindName::Add)?, &line.chars().map(u32::from).collect::<Vec<_>>())?;
    } else if class == "FEBook" && name == "Paint" {
        let current = unsafe { object(a, receiver, "curPage")? };
        let main = unsafe { object(a, receiver, "MainPage")? };
        if !live(a, current)
            || (stock_menus()
                && (!live(a, main)
                    || !page(a, main).is_some_and(|p| p.activated)
                    || unsafe { read_boolean(a, receiver, "bGamePlaying")? }))
        {
            return Ok(());
        }
        // Cover the complete viewport on every title subpage, including those whose
        // stock background only covers the centred 4:3 book region.
        let canvas = unsafe {
            param(a, function, params, size, "Canvas", "Core.ObjectProperty", size_of::<*mut c_void>())?
                .cast::<*mut UObject>()
                .read_unaligned()
        };
        if !live(a, canvas) {
            return Err(RuntimeError::new("Retail frontend canvas unavailable"));
        }
        let width =
            unsafe { prop(a, receiver, "WinWidth", "Core.FloatProperty", 4)?.cast::<f32>().read_unaligned() };
        let height = unsafe {
            prop(a, receiver, "WinHeight", "Core.FloatProperty", 4)?.cast::<f32>().read_unaligned()
        };
        let color = unsafe { prop(a, canvas, "DrawColor", "Core.StructProperty", 4)?.cast::<[u8; 4]>() };
        let style = unsafe { prop(a, canvas, "Style", "Core.ByteProperty", 1)? };
        let old_color = unsafe { color.read_unaligned() };
        let old_style = unsafe { style.read_unaligned() };
        // The console centres its 4:3 input region, not the title backdrop.
        // Use full-frame Canvas coordinates so widescreen gutters never expose the world.
        let c = canvas.cast::<UCanvas>();
        let frame = unsafe { (*c).frame.cast::<FSceneNode>() };
        if frame.is_null() {
            return Err(RuntimeError::new("Retail frontend frame unavailable"));
        }
        let saved = unsafe {
            ((*c).org_x, (*c).org_y, (*c).clip_x, (*c).clip_y, (*c).cur_x, (*c).cur_y, (*c).cur_yl)
        };
        unsafe {
            color.write_unaligned([255, 255, 255, 255]);
            style.write_unaligned(1);
        }
        let result = (|| -> RuntimeResult<()> {
            let (w, h) = unsafe { ((*frame).fx, (*frame).fy) };
            unsafe {
                (*c).org_x = 0.;
                (*c).org_y = 0.;
                (*c).clip_x = w;
                (*c).clip_y = h;
            }
            let backdrop = (|| -> RuntimeResult<()> {
                for i in 0..6 {
                    let tex = unsafe { backdrop_texture(a, i)? };
                    let col = i % 3;
                    let row = i / 3;
                    let tw = [256., 256., 128.][col];
                    let th = [256., 224.][row];
                    unsafe {
                        (*c).cur_x = [0., 256., 512.][col] * w / 640.;
                        (*c).cur_y = [0., 256.][row] * h / 480.;
                        // Edge tiles are padded to powers of two; do not sample the green padding.
                        crate::canvas_owner::native_draw_tile(
                            a,
                            c,
                            tex.cast(),
                            tw * w / 640.,
                            th * h / 480.,
                            0.,
                            0.,
                            tw,
                            th,
                        )?;
                    }
                }
                Ok(())
            })();
            unsafe {
                ((*c).org_x, (*c).org_y, (*c).clip_x, (*c).clip_y, (*c).cur_x, (*c).cur_y, (*c).cur_yl) =
                    saved;
            }
            backdrop?;
            if current == main {
                for (index, x) in [(6, 220.), (7, 320.)] {
                    let logo = unsafe { backdrop_texture(a, index)? };
                    // The toolkit draws modern title art; stock decoration calls are
                    // intentionally swallowed by the mirror's script hooks.
                    if stock_menus() {
                        unsafe {
                            style.write_unaligned(2);
                            invoke(
                                a,
                                receiver,
                                "DrawStretchedTexture",
                                &[
                                    ("C", V::Obj(canvas)),
                                    ("X", V::F(x * width / 640.)),
                                    ("Y", V::F(8. * height / 480.)),
                                    ("W", V::F(100. * width / 640.)),
                                    ("H", V::F(100. * height / 480.)),
                                    ("Tex", V::Obj(logo)),
                                ],
                                &[],
                                ptr::null_mut(),
                            )?;
                        }
                    }
                }
            }
            Ok(())
        })();
        unsafe {
            color.write_unaligned(old_color);
            style.write_unaligned(old_style);
        }
        result?;
    }
    Ok(())
}

/// Install before the mirrored page paint observer; the guard must outlive menu calls.
///
/// # Safety
/// Core and its loaded script metadata must outlive the returned guard.
pub(crate) unsafe fn install(a: CoreAccess<'_>) -> RuntimeResult<Option<impl Drop + '_>> {
    let Some(main) = (unsafe { find_class(a, "HGame.FEMainPage")? }) else { return Ok(None) };
    let Some(book) = (unsafe { find_class(a, "HGame.FEBook")? }) else { return Ok(None) };
    let Some(in_game) = (unsafe { find_class(a, "HGame.FEInGamePage")? }) else { return Ok(None) };
    let pre = [
        unsafe { class_function(a, main, "Created")? },
        unsafe { class_function(a, main, "BeforePaint")? },
        unsafe { class_function(a, main, "Notify")? },
        unsafe { class_function(a, in_game, "Notify")? },
        unsafe { class_function(a, book, "ScaleAndDraw")? },
        unsafe { class_function(a, book, "CloseBook")? },
        unsafe { class_function(a, book, "ChangePage")? },
        unsafe { class_function(a, book, "DoEscapeFromPage")? },
    ];
    let post = [
        unsafe { class_function(a, in_game, "Created")? },
        unsafe { class_function(a, book, "Paint")? },
        unsafe { class_function(a, book, "ChangePage")? },
        unsafe { class_function(a, book, "CloseBook")? },
    ];
    let before = unsafe { a.install_script_pre_observer("retail-frontend", &pre, before)? };
    let after = unsafe { a.install_script_observer("retail-frontend-paint", &post, after)? };
    ACTIVE.with(|active| active.set(true));
    Ok(Some(Guard((before, after))))
}

#[cfg(all(test, feature = "compiled-script-catalog"))]
mod tests {
    use super::*;

    /// A page under a root window, as stock `CreateWindow` leaves it.
    unsafe fn rooted_page(a: CoreAccess<'_>, class: &str) -> *mut UObject {
        let make = |class| crate::render_owner::render_test_support::construct(a, class);
        let page = make(class);
        let root = make("UWindow.UWindowRootWindow");
        let set_object = |receiver, name, value| unsafe {
            prop(a, receiver, name, "Core.ObjectProperty", size_of::<*mut UObject>())
                .unwrap()
                .cast::<*mut UObject>()
                .write_unaligned(value);
        };
        set_object(root, "Root", root);
        set_object(page, "Root", root);
        set_object(page, "ParentWindow", root);
        page
    }

    /// Stock-linked controls, created through the page's own `CreateControl`.
    unsafe fn linked_buttons<const N: usize>(a: CoreAccess<'_>, page: *mut UObject) -> [*mut UObject; N] {
        let class = a.native_class("UWindow.UWindowButton").unwrap();
        std::array::from_fn(|i| unsafe {
            create_control(a, page, class, 10., 10. + 30. * i as f32, 40., 20.).unwrap()
        })
    }

    /// Stock DoTick, PaintClients and FindWindowUnder walk the child list and never
    /// read `bWindowVisible`, so a control is shown exactly when it is linked.
    unsafe fn assert_shown_iff_linked(
        a: CoreAccess<'_>,
        page: *mut UObject,
        windows: &[*mut UObject],
        context: &str,
    ) {
        let list: Vec<_> = unsafe { children(a, page) }.into_iter().map(|(child, _)| child).collect();
        assert!(list.len() < 256, "{context}: sibling list must terminate");
        for &window in windows {
            assert_eq!(
                list.contains(&window),
                unsafe { read_boolean(a, window, "bWindowVisible").unwrap() },
                "{context}: a hidden control stays linked (or a shown one is unlinked)"
            );
        }
    }

    /// What a stock click does to the clicked control (`ActivateWindow` relinks it).
    unsafe fn activate_linked(
        a: CoreAccess<'_>,
        page: *mut UObject,
        windows: &[*mut UObject],
        context: &str,
    ) {
        let linked: Vec<_> = unsafe { children(a, page) }
            .into_iter()
            .map(|(child, _)| child)
            .filter(|child| windows.contains(child))
            .collect();
        for window in linked {
            unsafe {
                invoke(a, window, "BringToFront", &[], &[], ptr::null_mut()).unwrap();
            }
            assert_ne!(
                unsafe { object(a, window, "NextSiblingWindow").unwrap() },
                window,
                "{context}: activating a linked control must not close the sibling list on itself"
            );
            unsafe { assert_shown_iff_linked(a, page, windows, context) };
        }
    }

    #[test]
    #[ignore = "requires retail HP2_CORE_DATA_ROOT and isolated HP2_ARTIFACT_DIR"]
    fn pause_controls_hide_by_leaving_the_window_list() {
        let owner = crate::render_owner::render_test_support::owner("frontend-pause-membership");
        let a = owner.access();
        let root = std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").unwrap())
            .join(format!("render-frontend-pause-membership-{}", std::process::id()));
        unsafe {
            a.load_package(&root.join("System/HGame.u"), 1).unwrap();
            for stock in [false, true] {
                let page = rooted_page(a, "HGame.FEInGamePage");
                let [entry, input] = linked_buttons::<2>(a, page);
                let book = crate::render_owner::render_test_support::construct(a, "HGame.FEBook");
                for (name, value) in [("SoundVideoButton", entry), ("InputButton", input), ("book", book)] {
                    prop(a, page, name, "Core.ObjectProperty", size_of::<*mut UObject>())
                        .unwrap()
                        .cast::<*mut UObject>()
                        .write_unaligned(value);
                }
                create_pause(a, page).unwrap();
                let p = pause_page(a, page).expect("pause page registered");
                let buttons = p.buttons.map(|button| button.p);
                let mut owned = buttons.to_vec();
                owned.push(input);
                let all = [&owned[..], &[entry]].concat();
                assert_shown_iff_linked(a, page, &owned, "created");
                // The s11 hang: a click on the flag-hidden but still linked, last-created Back.
                activate_linked(a, page, &all, "created");
                set_pause_options(a, p, true, stock).unwrap();
                assert_shown_iff_linked(a, page, &buttons, "options open");
                let linked: Vec<_> = children(a, page).into_iter().map(|(child, _)| child).collect();
                let order: Vec<_> = buttons
                    .iter()
                    .map(|button| linked.iter().position(|child| child == button).unwrap())
                    .collect();
                assert!(order.is_sorted(), "options buttons keep their index order");
                if stock {
                    // Stock input reaches every linked control, including the page's own.
                    assert_shown_iff_linked(a, page, &all, "stock options open");
                    activate_linked(a, page, &all, "stock options open");
                } else {
                    // The mirrored view lists the page's own controls hidden but linked.
                    assert!(linked.contains(&entry) && !read_boolean(a, entry, "bWindowVisible").unwrap());
                    activate_linked(a, page, &buttons, "options open");
                }
                let p = pause_page(a, page).unwrap();
                set_pause_options(a, p, false, stock).unwrap();
                assert_shown_iff_linked(a, page, &all, "options closed");
                assert!(
                    read_boolean(a, entry, "bWindowVisible").unwrap(),
                    "closing Options restores the page's own controls"
                );
                activate_linked(a, page, &all, "options closed");
                PAUSE_PAGES.with(|pages| pages.borrow_mut().clear());
            }
        }
        owner.shutdown().unwrap();
    }

    #[test]
    #[ignore = "requires retail HP2_CORE_DATA_ROOT and isolated HP2_ARTIFACT_DIR"]
    fn frontend_screens_hide_by_leaving_the_window_list() {
        let owner = crate::render_owner::render_test_support::owner("frontend-screen-membership");
        let a = owner.access();
        let root = std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").unwrap())
            .join(format!("render-frontend-screen-membership-{}", std::process::id()));
        unsafe {
            a.load_package(&root.join("System/HGame.u"), 1).unwrap();
            let main = rooted_page(a, "HGame.FEMainPage");
            let buttons = linked_buttons::<COUNT>(a, main);
            // Every control starts linked and shown, as `CreateControl` leaves it.
            PAGES.with(|pages| {
                pages.borrow_mut().push(Page {
                    page: Weak::new(main),
                    buttons: buttons.map(|button| Weak::new(button)),
                    screen: Screen::Main,
                    activated: true,
                })
            });
            for (screen, shown, context) in [
                (Screen::Main, 5, "main"),
                (Screen::Options, 6, "options"),
                (Screen::Quit, 3, "quit"),
                (Screen::Main, 5, "main again"),
            ] {
                configure(a, set_screen(a, main, screen).unwrap()).unwrap();
                assert_shown_iff_linked(a, main, &buttons, context);
                let linked: Vec<_> = children(a, main).into_iter().map(|(child, _)| child).collect();
                let order: Vec<_> = buttons
                    .iter()
                    .filter_map(|button| linked.iter().position(|child| child == button))
                    .collect();
                assert_eq!(order.len(), shown, "{context}: labelled buttons are shown");
                assert!(order.is_sorted(), "{context}: shown buttons keep their index order");
                activate_linked(a, main, &buttons, context);
            }
            PAGES.with(|pages| pages.borrow_mut().clear());
        }
        owner.shutdown().unwrap();
    }

    #[test]
    #[ignore = "requires retail HP2_CORE_DATA_ROOT and isolated HP2_ARTIFACT_DIR"]
    fn pause_notify_uses_marshaled_sender_and_event() {
        let owner = crate::render_owner::render_test_support::owner("frontend-pause-notify");
        let a = owner.access();
        let root = std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").unwrap())
            .join(format!("render-frontend-pause-notify-{}", std::process::id()));
        unsafe {
            a.load_package(&root.join("System/HGame.u"), 1).unwrap();
            let make = |class| crate::render_owner::render_test_support::construct(a, class);
            let page = rooted_page(a, "HGame.FEInGamePage");
            let book = make("HGame.FEBook");
            let buttons = linked_buttons::<6>(a, page);
            prop(a, page, "book", "Core.ObjectProperty", size_of::<*mut UObject>())
                .unwrap()
                .cast::<*mut UObject>()
                .write_unaligned(book);
            boolean(a, book, "bGamePlaying", true).unwrap();
            for button in buttons {
                boolean(a, button, "bAcceptsFocus", true).unwrap();
            }
            PAUSE_PAGES.with(|pages| {
                pages.borrow_mut().push(PausePage {
                    page: Weak::new(page),
                    entry: Weak::new(buttons[0]),
                    input: Weak::new(buttons[1]),
                    buttons: buttons.map(|button| Weak::new(button)),
                    saved: Vec::new(),
                    open: true,
                })
            });
            let guard = install(a).unwrap().expect("frontend hook installed");
            let notify = |sender, event| {
                invoke(a, page, "Notify", &[("C", V::Obj(sender)), ("E", V::U8(event))], &[], ptr::null_mut())
            };
            let function = class_function(a, (*page).class.cast(), "Notify").unwrap();
            let source = function.cast::<UObject>();
            assert!(!(*source)._linker.is_null(), "genuine frozen Notify source");
            struct RestoreRow(*mut UObject, i32);
            impl Drop for RestoreRow {
                fn drop(&mut self) {
                    // SAFETY: this fixture retains the canonical function until
                    // after the guard restores its sole corrupted identity field.
                    unsafe {
                        (*self.0)._linker_index = self.1;
                    }
                }
            }
            let restore = RestoreRow(source, (*source)._linker_index);
            (*source)._linker_index = restore.1.checked_add(1).unwrap();
            let rejected = notify(buttons[5], 2);
            drop(restore);
            let error = rejected.expect_err("source rejection must precede the real consuming UI hook");
            assert!(error.to_string().contains("Frozen export linker identity mismatch"), "{error}");
            assert!(pause_options_open(a, page), "rejected Back cannot close options");
            for button in buttons {
                assert!(
                    read_boolean(a, button, "bWindowVisible").unwrap(),
                    "rejected Back cannot hide controls"
                );
                assert!(
                    read_boolean(a, button, "bAcceptsFocus").unwrap(),
                    "rejected Back cannot change focus"
                );
            }
            notify(buttons[5], 1).unwrap();
            assert!(pause_options_open(a, page), "non-click must leave options open");
            notify(buttons[3], 0).unwrap();
            assert!(pause_options_open(a, page), "other events must leave options open");
            notify(book, 2).unwrap();
            assert!(pause_options_open(a, page), "clicking another sender must leave options open");
            notify(buttons[5], 2).unwrap();
            assert!(!pause_options_open(a, page), "clicking Back must close options");
            for button in buttons {
                assert!(!read_boolean(a, button, "bWindowVisible").unwrap());
                assert!(!read_boolean(a, button, "bAcceptsFocus").unwrap());
            }
            drop(guard);
            PAUSE_PAGES.with(|pages| pages.borrow_mut().clear());
        }
        owner.shutdown().unwrap();
    }

    #[test]
    #[ignore = "requires retail HP2_CORE_DATA_ROOT and isolated HP2_ARTIFACT_DIR"]
    fn notify_error_releases_pre_observer_for_next_event() {
        let owner = crate::render_owner::render_test_support::owner("frontend-notify-error");
        let a = owner.access();
        let root = std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").unwrap())
            .join(format!("render-frontend-notify-error-{}", std::process::id()));
        unsafe {
            a.load_package(&root.join("System/HGame.u"), 1).unwrap();
            let make = |class| crate::render_owner::render_test_support::construct(a, class);
            let main = make("HGame.FEMainPage");
            let page = rooted_page(a, "HGame.FEInGamePage");
            let book = make("HGame.FEBook");
            let buttons = linked_buttons::<6>(a, page);
            prop(a, page, "book", "Core.ObjectProperty", size_of::<*mut UObject>())
                .unwrap()
                .cast::<*mut UObject>()
                .write_unaligned(book);
            boolean(a, book, "bGamePlaying", true).unwrap();
            for button in buttons {
                boolean(a, button, "bAcceptsFocus", true).unwrap();
            }
            PAUSE_PAGES.with(|pages| {
                pages.borrow_mut().push(PausePage {
                    page: Weak::new(page),
                    entry: Weak::new(buttons[0]),
                    input: Weak::new(buttons[1]),
                    buttons: buttons.map(|button| Weak::new(button)),
                    saved: Vec::new(),
                    open: true,
                })
            });
            let guard = install(a).unwrap().expect("frontend hook installed");
            let error = invoke(
                a,
                main,
                "Notify",
                &[("C", V::Obj(buttons[5])), ("E", V::U8(2))],
                &[],
                ptr::null_mut(),
            )
            .expect_err("uninitialized main page must reject Notify");
            assert!(error.to_string().contains("Retail frontend page not initialized"));
            invoke(a, page, "Notify", &[("C", V::Obj(buttons[5])), ("E", V::U8(2))], &[], ptr::null_mut())
                .unwrap();
            assert!(!pause_options_open(a, page), "next event must reach the production pre-observer");
            assert!(!read_boolean(a, buttons[5], "bWindowVisible").unwrap());
            drop(guard);
            PAUSE_PAGES.with(|pages| pages.borrow_mut().clear());
        }
        owner.shutdown().unwrap();
    }

    thread_local! {
        static CHANGE_PAGE_POSTS: RefCell<Vec<(*mut UObject, bool)>> = const { RefCell::new(Vec::new()) };
    }

    unsafe fn record_change_page(
        a: CoreAccess<'_>,
        book: *mut UObject,
        function: *mut UFunction,
        params: *const u8,
        size: usize,
    ) -> RuntimeResult<()> {
        let destination = unsafe {
            param(a, function, params, size, "Page", "Core.ObjectProperty", size_of::<*mut UObject>())?
                .cast::<*mut UObject>()
                .read_unaligned()
        };
        let visible = unsafe { read_boolean(a, destination, "bWindowVisible")? };
        assert_eq!(unsafe { object(a, book, "curPage")? }, destination);
        CHANGE_PAGE_POSTS.with(|posts| posts.borrow_mut().push((destination, visible)));
        Ok(())
    }

    #[test]
    #[ignore = "requires retail HP2_CORE_DATA_ROOT and isolated HP2_ARTIFACT_DIR"]
    fn change_page_redirect_reenters_before_successful_post_observer() {
        let owner = crate::render_owner::render_test_support::owner("frontend-change-page-reentry");
        let a = owner.access();
        let root = std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").unwrap())
            .join(format!("render-frontend-change-page-reentry-{}", std::process::id()));
        unsafe {
            a.load_package(&root.join("System/HGame.u"), 1).unwrap();
            let make = |class| crate::render_owner::render_test_support::construct(a, class);
            let book = make("HGame.FEBook");
            let main = make("HGame.FEMainPage");
            let in_game = make("HGame.FEInGamePage");
            let status = make("UWindow.UWindowWrappedTextArea");
            let buttons = std::array::from_fn::<_, COUNT, _>(|_| make("UWindow.UWindowButton"));
            let set_object = |receiver, name, value| {
                prop(a, receiver, name, "Core.ObjectProperty", size_of::<*mut UObject>())
                    .unwrap()
                    .cast::<*mut UObject>()
                    .write_unaligned(value);
            };
            set_object(book, "MainPage", main);
            set_object(book, "InGamePage", in_game);
            set_object(book, "curPage", main);
            set_object(book, "StatusBarTextWindow", status);
            set_object(main, "ParentWindow", book);
            boolean(a, book, "bGamePlaying", false).unwrap();
            boolean(a, main, "bWindowVisible", false).unwrap();
            boolean(a, main, "bAcceptsHotKeys", false).unwrap();
            PAGES.with(|pages| {
                pages.borrow_mut().push(Page {
                    page: Weak::new(main),
                    buttons: buttons.map(|button| Weak::new(button)),
                    screen: Screen::Main,
                    activated: true,
                })
            });
            CHANGE_PAGE_POSTS.with(|posts| posts.borrow_mut().clear());
            let guard = install(a).unwrap().expect("frontend hook installed");
            let function = class_function(a, (*book).class.cast(), "ChangePage").unwrap();
            let observer = a
                .install_script_observer("frontend-reentry-witness", &[function], record_change_page)
                .unwrap();
            invoke(a, book, "ChangePage", &[("Page", V::Obj(in_game))], &[], ptr::null_mut()).unwrap();
            assert_eq!(object(a, book, "curPage").unwrap(), main);
            assert!(
                read_boolean(a, main, "bWindowVisible").unwrap(),
                "frontend post-hook shows the main page"
            );
            CHANGE_PAGE_POSTS.with(|posts| {
                assert_eq!(
                    &*posts.borrow(),
                    &[(main, true)],
                    "only the nested successful call reaches the later post-observer"
                )
            });
            drop(observer);
            drop(guard);
            PAGES.with(|pages| pages.borrow_mut().clear());
            CHANGE_PAGE_POSTS.with(|posts| posts.borrow_mut().clear());
        }
        owner.shutdown().unwrap();
    }
}
