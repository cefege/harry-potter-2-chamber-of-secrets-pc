//! Settings views over the live stock Sound/Video controls and settings owners.
//! Stock controls remain alive for their Notify handlers; this module owns presentation and input.
use std::{cell::RefCell, collections::HashMap, ffi::c_void, rc::Rc};

use hp2_abi::engine::generated::{UFunction, UObject};
use hp2_core::{
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    name_owner::FindName,
};
use hp2_ui::{
    Font, Key, PointerButton, Signal, Size, Store, Ui, button, checkbox, col, label, row, select, slider,
};

use crate::{
    stock_graphics_menu::{Weak, boolean, field, live, object, prop, read_boolean, set_text, text},
    ui_host::{HostMetrics, Surface, class_name_of, find_class, name_of, read_string},
    ui_theme,
    ui_vm::{V, invoke},
};

const PAGE_CLASS: &str = "FESoundVideoPage";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SettingsSection {
    #[default]
    Display,
    Graphics,
    Audio,
    Gameplay,
    Input,
}

impl SettingsSection {
    fn caption(self) -> &'static str {
        match self {
            Self::Display => "Display",
            Self::Graphics => "Graphics",
            Self::Audio => "Audio",
            Self::Gameplay => "Gameplay",
            Self::Input => "Input",
        }
    }
}

/// Selects the next settings page, including any already-mounted page.
pub(crate) fn select_settings_section(section: SettingsSection) {
    SECTION.with(|current| current.set(section));
    SECTION_LOG.with(|pending| pending.borrow_mut().push(section));
    PAGES.with(|pages| {
        if let Ok(mut pages) = pages.try_borrow_mut() {
            for page in pages.iter_mut() {
                page.data.queue.borrow_mut().clear();
                page.data.more.set(false);
                page.data.section.set(section);
                page.ui.key(Key::Escape);
                page.ui.update();
            }
        }
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ctl {
    Music,
    Sound,
    Brightness,
    ObjectDetail,
    Scale,
    Resolution,
    Textures,
    Display,
    ShowFps,
    Gameplay(usize),
    Advanced(usize),
    Quality(usize),
}

enum Command {
    Slider(Ctl, f32),
    PickIndex(Ctl, usize),
    PickText(Ctl, String),
    Check(Ctl, bool),
    /// Quality feature `index` (`render_device_owner::QUALITY_KEYS`) on or off.
    Quality(usize, bool),
    /// "More options" entry `index` set to a value (0/1 for toggles, choice index, or a number).
    Extra(usize, f32),
    OpenBindings,
    Back,
}

/// How a "More options" entry is edited.
pub(crate) enum ExtraKind {
    Toggle,
    Range { min: f32, max: f32, step: f32, unit: &'static str },
    Choice(Vec<String>),
}

/// A setting on the "More options" panel. `get` reads the saved value; `set` saves and applies it.
pub(crate) struct ExtraOption {
    pub caption: &'static str,
    pub kind: ExtraKind,
    pub get: fn(CoreAccess<'_>) -> f32,
    pub set: unsafe fn(CoreAccess<'_>, f32) -> RuntimeResult<()>,
}

/// Index of the main Display checkbox in the shared extra-setting backend list.
const CINEMATIC_BARS_EXTRA: usize = 14;
const GAMEPAD_INVERT_Y_EXTRA: usize = 15;
const BLOOM_STRENGTH_EXTRA: usize = 16;

const GAMEPLAY_CONTROLS: [(&str, &str); 3] = [
    ("AutoCenterCamCheck", "Auto-center camera"),
    ("AutoJumpCheck", "Auto-jump"),
    ("AutoDrinkPotionCheck", "Auto-drink potion"),
];

/// Additional settings and their existing configuration owners.
fn extra_options() -> Vec<ExtraOption> {
    use crate::{
        audio_owner as audio, display_options as display, input_options as input, ui_accessibility as access,
    };
    vec![
        ExtraOption {
            caption: "Draw Distance",
            kind: ExtraKind::Choice(["Original", "2x", "4x"].into_iter().map(str::to_owned).collect()),
            get: |a| f32::from(crate::render_device_owner::draw_distance(a)),
            set: |a, v| crate::render_device_owner::set_draw_distance(a, v as u8),
        },
        ExtraOption {
            caption: "Voice volume",
            kind: ExtraKind::Range { min: 0., max: 100., step: 1., unit: "" },
            get: |a| (audio::voice_volume(a) / 2.55).round(),
            set: |a, v| audio::set_voice_volume(a, v * 2.55),
        },
        ExtraOption {
            caption: "Sound in background",
            kind: ExtraKind::Toggle,
            get: |a| f32::from(u8::from(audio::play_in_background(a))),
            set: |a, v| audio::set_play_in_background(a, v >= 0.5),
        },
        ExtraOption {
            caption: "Mouse left/right",
            kind: ExtraKind::Range { min: 10., max: 300., step: 5., unit: "%" },
            get: |a| (input::mouse_sensitivity_x(a) * 100.).round(),
            set: |a, v| input::set_mouse_sensitivity_x(a, v / 100.),
        },
        ExtraOption {
            caption: "Mouse up/down",
            kind: ExtraKind::Range { min: 10., max: 300., step: 5., unit: "%" },
            get: |a| (input::mouse_sensitivity_y(a) * 100.).round(),
            set: |a, v| input::set_mouse_sensitivity_y(a, v / 100.),
        },
        ExtraOption {
            caption: "Raw mouse",
            kind: ExtraKind::Toggle,
            get: |a| f32::from(u8::from(input::raw_mouse(a))),
            set: |a, v| input::set_raw_mouse(a, v >= 0.5),
        },
        ExtraOption {
            caption: "Gamepad",
            kind: ExtraKind::Toggle,
            get: |a| f32::from(u8::from(input::use_game_controller(a))),
            set: |a, v| input::set_use_game_controller(a, v >= 0.5),
        },
        ExtraOption {
            caption: "Gamepad look",
            kind: ExtraKind::Range { min: 10., max: 300., step: 5., unit: "%" },
            get: |a| (input::gamepad_look_sensitivity(a) * 100.).round(),
            set: |a, v| input::set_gamepad_look_sensitivity(a, v / 100.),
        },
        ExtraOption {
            caption: "HUD size",
            kind: ExtraKind::Range {
                min: display::HUD_SCALE_MIN_PERCENT,
                max: display::HUD_SCALE_MAX_PERCENT,
                step: 5.,
                unit: "%",
            },
            get: display::hud_scale_percent,
            set: |a, v| display::set_hud_scale_percent(a, v),
        },
        ExtraOption {
            caption: "Fullscreen style",
            kind: ExtraKind::Choice(
                display::FullscreenMode::ALL.iter().map(|m| m.caption().to_owned()).collect(),
            ),
            get: |a| display::fullscreen_mode(a).index() as f32,
            // Spaces changes apply at the next start (the returned flag); the choice is saved either way.
            set: |a, v| {
                display::set_fullscreen_mode(a, display::FullscreenMode::from_index(v as usize)).map(|_| ())
            },
        },
        ExtraOption {
            caption: "Monitor",
            kind: ExtraKind::Choice(
                (1..=display::display_count().max(1)).map(|n| format!("Display {n}")).collect(),
            ),
            get: |a| display::display_index(a) as f32,
            set: |a, v| display::set_display_index(a, v as i32),
        },
        ExtraOption {
            caption: "Subtitle size",
            kind: ExtraKind::Range { min: 100., max: 200., step: 10., unit: "%" },
            get: access::subtitle_scale,
            set: |a, v| access::set_subtitle_scale(a, v),
        },
        ExtraOption {
            caption: "Always subtitles",
            kind: ExtraKind::Toggle,
            get: |a| f32::from(u8::from(access::always_subtitles(a))),
            set: |a, v| access::set_always_subtitles(a, v >= 0.5),
        },
        ExtraOption {
            caption: "Colour-blind HUD",
            kind: ExtraKind::Toggle,
            get: |a| f32::from(u8::from(access::color_blind_hud(a))),
            set: |a, v| access::set_color_blind_hud(a, v >= 0.5),
        },
        ExtraOption {
            caption: "Cinematic black bars",
            kind: ExtraKind::Toggle,
            get: |a| f32::from(u8::from(display::cinematic_black_bars(a))),
            set: |a, v| display::set_cinematic_black_bars(a, v >= 0.5),
        },
        ExtraOption {
            caption: "Invert gamepad Y",
            kind: ExtraKind::Toggle,
            get: |a| f32::from(u8::from(input::gamepad_invert_y(a))),
            set: |a, v| input::set_gamepad_invert_y(a, v >= 0.5),
        },
        ExtraOption {
            caption: "Bloom strength",
            kind: ExtraKind::Range { min: 0., max: 100., step: 5., unit: "%" },
            get: |a| f32::from(crate::render_device_owner::bloom_strength(a)),
            set: |a, v| unsafe { crate::render_device_owner::set_bloom_strength(a, v as u8) },
        },
    ]
}

struct AdvancedRow {
    caption: &'static str,
    options: Vec<String>,
    current: Signal<String>,
}

/// The view's state: signals mirrored from the stock controls plus the pending commands.
struct Data {
    music: Signal<f32>,
    sound: Signal<f32>,
    brightness: Signal<f32>,
    object_detail: Signal<f32>,
    scale: Signal<f32>,
    has_scale: Signal<bool>,
    has_display: Signal<bool>,
    has_fps: Signal<bool>,
    resolution: Signal<String>,
    resolution_options: Signal<Vec<String>>,
    textures: Signal<String>,
    texture_options: Signal<Vec<String>>,
    display: Signal<String>,
    display_options: Vec<String>,
    show_fps: Signal<bool>,
    gameplay: [Signal<bool>; 3],
    gameplay_available: [Signal<bool>; 3],
    quality: [Signal<bool>; crate::render_device_owner::QUALITY_COUNT],
    advanced: Vec<AdvancedRow>,
    section: Signal<SettingsSection>,
    more: Signal<bool>,
    extras: Vec<(ExtraOption, Signal<f32>)>,
    queue: Rc<RefCell<Vec<Command>>>,
}

impl Data {
    fn new(store: &Store) -> Rc<Self> {
        let advanced = crate::stock_graphics_menu::advanced_rows()
            .into_iter()
            .map(|(caption, options)| AdvancedRow {
                caption,
                options: options.into_iter().map(str::to_owned).collect(),
                current: store.signal(String::new()),
            })
            .collect();
        Rc::new(Self {
            music: store.signal(0.),
            sound: store.signal(0.),
            brightness: store.signal(0.),
            object_detail: store.signal(0.),
            scale: store.signal(0.),
            has_scale: store.signal(false),
            has_display: store.signal(false),
            has_fps: store.signal(false),
            resolution: store.signal(String::new()),
            resolution_options: store.signal(Vec::new()),
            textures: store.signal(String::new()),
            texture_options: store.signal(Vec::new()),
            display: store.signal(String::new()),
            display_options: display_choices(),
            show_fps: store.signal(false),
            gameplay: std::array::from_fn(|_| store.signal(false)),
            gameplay_available: std::array::from_fn(|_| store.signal(false)),
            quality: std::array::from_fn(|_| store.signal(false)),
            advanced,
            section: store.signal(SECTION.with(|section| section.get())),
            more: store.signal(false),
            extras: extra_options().into_iter().map(|o| (o, store.signal(0.))).collect(),
            queue: Rc::new(RefCell::new(Vec::new())),
        })
    }
}

// Optional extensions exist only in builds with their features.
#[cfg(feature = "native-window")]
fn display_choices() -> Vec<String> {
    crate::stock_display_control::choice_labels().into_iter().map(str::to_owned).collect()
}
#[cfg(not(feature = "native-window"))]
fn display_choices() -> Vec<String> {
    Vec::new()
}
#[cfg(feature = "native-window")]
fn display_combo(page: *mut UObject) -> Option<*mut UObject> {
    crate::stock_display_control::combo_of(page)
}
#[cfg(not(feature = "native-window"))]
fn display_combo(_: *mut UObject) -> Option<*mut UObject> {
    None
}
#[cfg(feature = "renderer-wgpu")]
fn scale_slider(page: *mut UObject) -> Option<*mut UObject> {
    crate::stock_render_scale_control::slider_of(page)
}
#[cfg(not(feature = "renderer-wgpu"))]
fn scale_slider(_: *mut UObject) -> Option<*mut UObject> {
    None
}

// ---- the view ----------------------------------------------------------------------------

const CAPTION_W: f32 = 240.;
/// Captions for `render_device_owner::QUALITY_KEYS`, in that order.
const QUALITY_CAPTIONS: [&str; crate::render_device_owner::QUALITY_COUNT] = [
    "Mipmaps",
    "Alpha-to-coverage",
    "Smooth lightmaps",
    "Bloom",
    "Ambient occlusion",
    "Color grading",
    "Sharpen",
    "FXAA",
    "High-detail models",
    "HDR",
    "Distance fog",
];
const CONTROL_W: f32 = 148.;
const ROW_H: f32 = 30.;

fn key_of(ctl: Ctl) -> String {
    format!("{ctl:?}")
}

fn slider_node(d: &Rc<Data>, ctl: Ctl, min: f32, max: f32, signal: &Signal<f32>) -> hp2_ui::Node {
    let (queue, signal_for_change) = (d.queue.clone(), signal.clone());
    slider(min, max, 1., signal.get(), move |v| {
        signal_for_change.set(v);
        queue.borrow_mut().push(Command::Slider(ctl, v));
    })
    .key(&key_of(ctl))
}

fn select_node(
    d: &Rc<Data>,
    ctl: Ctl,
    current: &Signal<String>,
    options: &[String],
    by_index: bool,
) -> hp2_ui::Node {
    let now = current.get();
    let mut shown: Vec<String> = options.to_vec();
    // A value the stock page reports that is not one of the choices (for example "Custom") is shown, not hidden.
    let selected = shown.iter().position(|o| *o == now).unwrap_or_else(|| {
        shown.push(now.clone());
        shown.len() - 1
    });
    let (queue, signal, choices) = (d.queue.clone(), current.clone(), options.to_vec());
    select(&shown, selected, move |i| {
        let Some(choice) = choices.get(i) else { return };
        signal.set(choice.clone());
        queue.borrow_mut().push(if by_index {
            Command::PickIndex(ctl, i)
        } else {
            Command::PickText(ctl, choice.clone())
        });
    })
    .key(&key_of(ctl))
    .color(ui_theme::TEXT)
    .font(Font::Bold)
    .width(Size::Px(CONTROL_W))
}

/// Every settings row shares the same caption and control columns.
fn setting_row(caption: &str, control: hp2_ui::Node) -> hp2_ui::Node {
    row()
        .width(Size::Px(ui_theme::CONTENT_W))
        .height(Size::Px(ROW_H))
        .child(label(caption).class("caption").width(Size::Px(CAPTION_W)).height(Size::Px(24.)))
        .child(control.width(Size::Px(CONTROL_W)).height(Size::Px(24.)))
}

fn panel_switch(d: &Rc<Data>) -> hp2_ui::Node {
    let (more, queue) = (d.more.clone(), d.queue.clone());
    let caption = if more.get() { "General" } else { "Advanced" };
    button(caption).key("PanelSwitch").class("caption").on_click(move || {
        queue.borrow_mut().clear();
        more.set(!more.get());
    })
}

fn extra_row(d: &Rc<Data>, i: usize) -> hp2_ui::Node {
    let (option, value) = &d.extras[i];
    let (queue, signal) = (d.queue.clone(), value.clone());
    let node = match &option.kind {
        ExtraKind::Toggle => checkbox("", value.get() >= 0.5, move |on| {
            let v = if on { 1. } else { 0. };
            signal.set(v);
            queue.borrow_mut().push(Command::Extra(i, v));
        }),
        ExtraKind::Choice(options) => {
            let selected = (value.get().max(0.) as usize).min(options.len().saturating_sub(1));
            select(options, selected, move |choice| {
                signal.set(choice as f32);
                queue.borrow_mut().push(Command::Extra(i, choice as f32));
            })
            .color(ui_theme::TEXT)
            .font(Font::Bold)
        }
        ExtraKind::Range { min, max, step, .. } => slider(*min, *max, *step, value.get(), move |v| {
            signal.set(v);
            queue.borrow_mut().push(Command::Extra(i, v));
        }),
    };
    let caption = match &option.kind {
        ExtraKind::Range { unit, .. } => format!("{} {}{unit}", option.caption, value.get().round() as i32),
        _ => option.caption.to_owned(),
    };
    setting_row(&caption, node.key(&format!("Extra{i}")))
}

fn view(d: &Rc<Data>) -> hp2_ui::Node {
    let section = d.section.get();
    let mut frame = ui_theme::frame(section.caption());
    for (index, target) in [
        SettingsSection::Display,
        SettingsSection::Graphics,
        SettingsSection::Audio,
        SettingsSection::Gameplay,
        SettingsSection::Input,
    ]
    .into_iter()
    .enumerate()
    {
        let (selected, more, queue) = (d.section.clone(), d.more.clone(), d.queue.clone());
        let nav = ui_theme::navigation(target.caption())
            .key(&format!("Section{target:?}"))
            .color(if target == section { ui_theme::ACCENT } else { ui_theme::TEXT })
            .on_click(move || {
                queue.borrow_mut().clear();
                more.set(false);
                selected.set(target);
                SECTION.with(|current| current.set(target));
                SECTION_LOG.with(|pending| pending.borrow_mut().push(target));
            });
        frame = frame.child(nav.at(ui_theme::NAV_X, ui_theme::NAV_Y + index as f32 * ui_theme::NAV_STEP));
    }
    let queue = d.queue.clone();
    frame = frame.child(
        ui_theme::navigation("Back")
            .key("Back")
            .on_click(move || queue.borrow_mut().push(Command::Back))
            .at(ui_theme::NAV_X, ui_theme::BACK_Y),
    );
    if matches!(section, SettingsSection::Display | SettingsSection::Graphics) {
        frame = frame.child(panel_switch(d).at(500., 62.).width(Size::Px(112.)).height(Size::Px(30.)));
    }
    let content = match section {
        SettingsSection::Display => display_view(d),
        SettingsSection::Graphics => graphics_view(d),
        SettingsSection::Audio => audio_view(d),
        SettingsSection::Gameplay => gameplay_view(d),
        SettingsSection::Input => input_view(d),
    };
    frame.child(content.at(ui_theme::CONTENT_X, ui_theme::NAV_Y).width(Size::Px(ui_theme::CONTENT_W)))
}

fn input_view(d: &Rc<Data>) -> hp2_ui::Node {
    let queue = d.queue.clone();
    let bindings = button("Key bindings")
        .key("KeyBindings")
        .class("caption")
        .width(Size::Px(ui_theme::CONTENT_W))
        .height(Size::Px(ROW_H))
        .on_click(move || queue.borrow_mut().push(Command::OpenBindings));
    col()
        .children((3..=7).map(|i| extra_row(d, i)))
        .child(extra_row(d, GAMEPAD_INVERT_Y_EXTRA))
        .child(bindings)
}

fn display_view(d: &Rc<Data>) -> hp2_ui::Node {
    let mut rows = Vec::new();
    if !d.more.get() {
        rows.push(setting_row(
            "Resolution",
            select_node(d, Ctl::Resolution, &d.resolution, &d.resolution_options.get(), true),
        ));
        if d.has_display.get() {
            rows.push(setting_row(
                "Window mode",
                select_node(d, Ctl::Display, &d.display, &d.display_options, false),
            ));
        }
        rows.push(setting_row("Brightness", slider_node(d, Ctl::Brightness, 2., 10., &d.brightness)));
        if d.has_scale.get() {
            rows.push(setting_row(
                &format!("Render scale: {}%", scale_percent(d.scale.get())),
                slider_node(d, Ctl::Scale, 0., 15., &d.scale),
            ));
        }
        let (queue, signal) = (d.queue.clone(), d.extras[CINEMATIC_BARS_EXTRA].1.clone());
        rows.push(setting_row(
            "Cinematic black bars",
            checkbox("", signal.get() >= 0.5, move |on| {
                let value = if on { 1. } else { 0. };
                signal.set(value);
                queue.borrow_mut().push(Command::Extra(CINEMATIC_BARS_EXTRA, value));
            })
            .key("CinematicBlackBars"),
        ));
    }
    for (i, r) in d.advanced.iter().enumerate().filter(|(_, r)| {
        if d.more.get() {
            matches!(r.caption, "Vertical FOV" | "Flashes")
        } else {
            matches!(r.caption, "Frame limit" | "UI scale")
                || (r.caption == "VSync" && cfg!(feature = "renderer-wgpu"))
        }
    }) {
        let control = if matches!(r.caption, "Vertical FOV" | "Flashes") {
            let (queue, signal) = (d.queue.clone(), r.current.clone());
            checkbox("", signal.get() == "On", move |on| {
                let value = if on { "On" } else { "Off" }.to_owned();
                signal.set(value.clone());
                queue.borrow_mut().push(Command::PickText(Ctl::Advanced(i), value));
            })
            .key(&key_of(Ctl::Advanced(i)))
        } else {
            select_node(d, Ctl::Advanced(i), &r.current, &r.options, false)
        };
        rows.push(setting_row(r.caption, control));
    }
    if d.more.get() {
        rows.extend((8..CINEMATIC_BARS_EXTRA).map(|i| extra_row(d, i)));
    } else if d.has_fps.get() {
        let (queue, signal) = (d.queue.clone(), d.show_fps.clone());
        rows.push(setting_row(
            "Show FPS",
            checkbox("", signal.get(), move |on| {
                signal.set(on);
                queue.borrow_mut().push(Command::Check(Ctl::ShowFps, on));
            })
            .key(&key_of(Ctl::ShowFps)),
        ));
    }
    col().children(rows)
}

fn gameplay_view(d: &Rc<Data>) -> hp2_ui::Node {
    let mut rows = Vec::new();
    for (i, (_, caption)) in GAMEPLAY_CONTROLS.iter().enumerate() {
        if !d.gameplay_available[i].get() {
            rows.push(setting_row(caption, label("Unavailable")));
            continue;
        }
        let (queue, signal) = (d.queue.clone(), d.gameplay[i].clone());
        let control = checkbox("", signal.get(), move |on| {
            signal.set(on);
            queue.borrow_mut().push(Command::Check(Ctl::Gameplay(i), on));
        })
        .key(&key_of(Ctl::Gameplay(i)));
        rows.push(setting_row(caption, control));
    }
    col().children(rows)
}

fn audio_view(d: &Rc<Data>) -> hp2_ui::Node {
    col()
        .child(setting_row(
            &format!("Music volume {}", d.music.get() as i32),
            slider_node(d, Ctl::Music, 0., 100., &d.music),
        ))
        .child(setting_row(
            &format!("Sound volume {}", d.sound.get() as i32),
            slider_node(d, Ctl::Sound, 0., 100., &d.sound),
        ))
        .child(extra_row(d, 1))
        .child(extra_row(d, 2))
}

fn graphics_view(d: &Rc<Data>) -> hp2_ui::Node {
    let mut rows = Vec::new();
    if !d.more.get() {
        rows.push(setting_row(
            "Textures",
            select_node(d, Ctl::Textures, &d.textures, &d.texture_options.get(), true),
        ));
        rows.push(setting_row("Object detail", slider_node(d, Ctl::ObjectDetail, 0., 4., &d.object_detail)));
        for (i, r) in d.advanced.iter().enumerate().filter(|(_, r)| {
            cfg!(feature = "renderer-wgpu") && matches!(r.caption, "Anti-alias" | "Anisotropy")
        }) {
            rows.push(setting_row(
                r.caption,
                select_node(d, Ctl::Advanced(i), &r.current, &r.options, false),
            ));
        }
    }
    for (i, caption) in QUALITY_CAPTIONS.iter().enumerate().filter(|(i, _)| (*i >= 3) == d.more.get()) {
        let (queue, signal) = (d.queue.clone(), d.quality[i].clone());
        let control = checkbox("", signal.get(), move |on| {
            signal.set(on);
            queue.borrow_mut().push(Command::Quality(i, on));
        })
        .key(&key_of(Ctl::Quality(i)));
        rows.push(setting_row(caption, control));
        if i == 3 {
            rows.push(extra_row(d, BLOOM_STRENGTH_EXTRA));
        }
    }
    if d.more.get() {
        rows.push(extra_row(d, 0));
    }
    col().children(rows)
}

/// The stock 12-step render-scale slider as a percent.
fn scale_percent(step: f32) -> i32 {
    const SCALES: [i32; 16] = [50, 55, 60, 65, 67, 70, 75, 80, 85, 90, 95, 100, 125, 150, 175, 200];
    SCALES.get(step.round().max(0.) as usize).copied().unwrap_or(100)
}

// ---- page state -------------------------------------------------------------------------------

struct PageUi {
    page: Weak,
    ui: Ui,
    data: Rc<Data>,
    metrics: HostMetrics,
    hidden: bool,
}

thread_local! {
    static SECTION: std::cell::Cell<SettingsSection> = const { std::cell::Cell::new(SettingsSection::Display) };
    static SECTION_LOG: RefCell<Vec<SettingsSection>> = const { RefCell::new(Vec::new()) };
    static PAGES: RefCell<Vec<PageUi>> = const { RefCell::new(Vec::new()) };
    static TEXTURES: Rc<RefCell<HashMap<String, (*mut UObject, i32)>>> = Rc::new(RefCell::new(HashMap::new()));
}

fn warn(a: CoreAccess<'_>, error: &impl std::fmt::Display) {
    if let Ok(category) = a.intern_str("Warning", FindName::Add) {
        let _ =
            a.emit_log(category, &format!("Rust menu: {error}").chars().map(u32::from).collect::<Vec<_>>());
    }
}

fn is_page(a: CoreAccess<'_>, receiver: *mut UObject) -> bool {
    !receiver.is_null() && live(a, receiver) && class_name_of(a, receiver) == PAGE_CLASS
}

/// The stock controls the view mirrors and drives.
struct Handles {
    music: *mut UObject,
    sound: *mut UObject,
    brightness: *mut UObject,
    object_detail: *mut UObject,
    scale: Option<*mut UObject>,
    resolution: *mut UObject,
    textures: *mut UObject,
    display: Option<*mut UObject>,
    fps: Option<*mut UObject>,
    gameplay: [Option<*mut UObject>; 3],
    advanced: Vec<*mut UObject>,
}

impl Handles {
    unsafe fn resolve(a: CoreAccess<'_>, page: *mut UObject) -> RuntimeResult<Self> {
        let named = |name: &str| -> RuntimeResult<*mut UObject> {
            let o = unsafe { object(a, page, name)? };
            if live(a, o) { Ok(o) } else { Err(RuntimeError::new(&format!("Sound/Video page lacks {name}"))) }
        };
        let mut gameplay = [None; 3];
        let book = unsafe { object(a, page, "book")? };
        if live(a, book) {
            let input = unsafe { object(a, book, "InputPage")? };
            if live(a, input) {
                for (slot, (name, _)) in gameplay.iter_mut().zip(GAMEPLAY_CONTROLS) {
                    let control = unsafe { object(a, input, name)? };
                    if live(a, control) {
                        *slot = Some(control);
                    }
                }
            }
        }
        Ok(Self {
            music: named("MusicVolumeSlider")?,
            sound: named("SoundVolumeSlider")?,
            brightness: named("BrightnessSlider")?,
            object_detail: named("ObjectDetailSlider")?,
            scale: scale_slider(page),
            resolution: named("ResolutionCombo")?,
            textures: named("TextureDetailCombo")?,
            display: display_combo(page),
            fps: crate::stock_fps_menu::checkbox_of(a, page),
            gameplay,
            advanced: crate::stock_graphics_menu::advanced_combos(page),
        })
    }
}

unsafe fn slider_value(a: CoreAccess<'_>, slider: *mut UObject) -> RuntimeResult<f32> {
    Ok(unsafe { prop(a, slider, "Value", "Core.FloatProperty", 4)?.cast::<f32>().read_unaligned() })
}

/// The choices of a stock combo (`List.Items` is a sentinel followed by the items).
unsafe fn combo_items(a: CoreAccess<'_>, combo: *mut UObject) -> RuntimeResult<Vec<String>> {
    let list = unsafe { object(a, combo, "List")? };
    let mut item = unsafe { object(a, object(a, list, "Items")?, "Next")? };
    let mut out = Vec::new();
    while live(a, item) && out.len() < 64 {
        out.push(unsafe { read_string(a, item, "Value")? });
        item = unsafe { object(a, item, "Next")? };
    }
    Ok(out)
}

/// Copies the stock controls' current state into the view's signals.
unsafe fn refresh(a: CoreAccess<'_>, data: &Data, h: &Handles) -> RuntimeResult<()> {
    unsafe {
        data.music.set(slider_value(a, h.music)?);
        data.sound.set(slider_value(a, h.sound)?);
        data.brightness.set(slider_value(a, h.brightness)?);
        data.object_detail.set(slider_value(a, h.object_detail)?);
        data.has_scale.set(h.scale.is_some());
        data.has_display.set(h.display.is_some());
        data.has_fps.set(h.fps.is_some());
        if let Some(scale) = h.scale {
            data.scale.set(slider_value(a, scale)?);
        }
        data.resolution_options.set(combo_items(a, h.resolution)?);
        data.resolution.set(text(a, h.resolution)?);
        data.texture_options.set(combo_items(a, h.textures)?);
        data.textures.set(text(a, h.textures)?);
        if let Some(display) = h.display {
            data.display.set(text(a, display)?);
        }
        if let Some(fps) = h.fps {
            data.show_fps.set(read_boolean(a, fps, "bChecked")?);
        }
        for (i, control) in h.gameplay.iter().enumerate() {
            data.gameplay_available[i].set(control.is_some());
            if let Some(control) = control {
                data.gameplay[i].set(read_boolean(a, *control, "bChecked")?);
            }
        }
        let quality = crate::render_device_owner::quality_settings(a);
        for (signal, on) in data.quality.iter().zip(quality) {
            signal.set(on);
        }
        for (option, signal) in &data.extras {
            signal.set((option.get)(a));
        }
        for (row, combo) in data.advanced.iter().zip(&h.advanced) {
            row.current.set(text(a, *combo)?);
        }
    }
    Ok(())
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

unsafe fn float_param(
    a: CoreAccess<'_>,
    f: *mut UFunction,
    params: *const u8,
    size: usize,
    name: &str,
) -> Option<f32> {
    unsafe { param(a, f, params, size, name, "Core.FloatProperty", 4) }
        .map(|p| unsafe { p.cast::<f32>().read_unaligned() })
}

unsafe fn int_param(
    a: CoreAccess<'_>,
    f: *mut UFunction,
    params: *const u8,
    size: usize,
    name: &str,
) -> Option<i32> {
    unsafe { param(a, f, params, size, name, "Core.IntProperty", 4) }
        .map(|p| unsafe { p.cast::<i32>().read_unaligned() })
}

/// Builds the page's UI the first time it is painted (the stock controls exist by then).
unsafe fn create(a: CoreAccess<'_>, page: *mut UObject) -> RuntimeResult<PageUi> {
    let store = Store::new();
    let data = Data::new(&store);
    let metrics = HostMetrics::default();
    let view_data = data.clone();
    let mut ui = Ui::new(store, move || view(&view_data), metrics.clone())
        .with_stylesheet(ui_theme::stylesheet())
        .with_skin(ui_theme::skin());
    ui.resize(640., 480.);
    let handles = unsafe { Handles::resolve(a, page)? };
    unsafe { refresh(a, &data, &handles)? };
    Ok(PageUi { page: unsafe { Weak::new(page) }, ui, data, metrics, hidden: false })
}

/// Removes all stock controls from the page's window list.
unsafe fn hide_page_controls(a: CoreAccess<'_>, page: *mut UObject) -> RuntimeResult<()> {
    let mut child = unsafe { object(a, page, "FirstChildWindow")? };
    while live(a, child) {
        let next = unsafe { object(a, child, "NextSiblingWindow")? };
        let next = if live(a, next) { Some(unsafe { Weak::new(next) }) } else { None };
        if unsafe { read_boolean(a, child, "bWindowVisible")? } {
            unsafe { invoke(a, child, "HideWindow", &[], &[], std::ptr::null_mut())? };
        }
        let Some(next) = next.filter(|next| next.live(a)) else { break };
        child = next.p;
    }
    Ok(())
}

/// Re-hide mounted stock controls after the stock graphics owner updates their visibility.
pub(crate) unsafe fn hide_stock_controls(a: CoreAccess<'_>) -> RuntimeResult<()> {
    PAGES.with(|pages| {
        if let Ok(mut pages) = pages.try_borrow_mut() {
            pages.retain(|page| page.page.live(a));
        }
    });
    let mut index = 0;
    loop {
        // Drop the registry borrow before HideWindow can synchronously reenter.
        let page = PAGES
            .with(|pages| pages.try_borrow().ok().and_then(|pages| pages.get(index).map(|page| page.page)));
        let Some(page) = page else { break };
        if page.live(a) && unsafe { read_boolean(a, page.p, "bWindowVisible")? } {
            unsafe { hide_page_controls(a, page.p)? };
        }
        index += 1;
    }
    Ok(())
}

unsafe fn paint_callback(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<()> {
    if !is_page(a, receiver) || name_of(a, function.cast()) != "Paint" {
        return Ok(());
    }
    let sections = SECTION_LOG.with(|pending| std::mem::take(&mut *pending.borrow_mut()));
    for section in sections {
        if debug() {
            log(a, &format!("HP2_SETTINGS_SECTION selected={section:?}"));
        }
    }
    let result = (|| -> RuntimeResult<()> {
        let canvas_slot =
            unsafe { param(a, function, params, size, "C", "Core.ObjectProperty", size_of::<*mut c_void>()) };
        let Some(canvas) = canvas_slot.map(|p| unsafe { p.cast::<*mut UObject>().read_unaligned() }) else {
            return Ok(());
        };
        let surface = unsafe { Surface::new(a, receiver, canvas, TEXTURES.with(Rc::clone))? };
        let mounted = PAGES.with(|pages| {
            let mut pages = pages.borrow_mut();
            pages.retain(|page| page.page.live(a));
            pages.iter().any(|page| page.page.p == receiver)
        });
        if !mounted {
            let entry = unsafe { create(a, receiver)? };
            PAGES.with(|pages| {
                let mut pages = pages.borrow_mut();
                if entry.page.live(a) && !pages.iter().any(|page| page.page.p == receiver) {
                    pages.push(entry);
                }
            });
        }
        let state = PAGES.with(|pages| {
            pages
                .borrow()
                .iter()
                .find(|page| page.page.p == receiver && page.page.live(a))
                .map(|page| (page.page, page.hidden, Rc::clone(&page.data), page.metrics.clone()))
        });
        let Some((page, hidden, data, metrics)) = state else { return Ok(()) };
        // HideWindow, configuration reads, measurement and drawing may reenter.
        // Carry shared state or owned requests, never a registry borrow.
        if !hidden {
            unsafe { hide_page_controls(a, receiver)? };
            PAGES.with(|pages| {
                if let Some(entry) =
                    pages.borrow_mut().iter_mut().find(|entry| entry.page.p == receiver && entry.page.live(a))
                {
                    entry.hidden = true;
                }
            });
        }
        if !page.live(a) {
            return Ok(());
        }
        // While a command is waiting for the next tick, the stock controls are stale: do not overwrite the view.
        if data.queue.borrow().is_empty() {
            let handles = unsafe { Handles::resolve(a, receiver)? };
            unsafe { refresh(a, &data, &handles)? };
        }
        let requests = PAGES.with(|pages| {
            let mut pages = pages.borrow_mut();
            pages.iter_mut().find(|entry| entry.page.p == receiver && entry.page.live(a)).map(|entry| {
                entry.ui.update();
                entry.ui.text_requests()
            })
        });
        let Some(requests) = requests else { return Ok(()) };
        let mut learned = false;
        for (text_value, font) in requests {
            if !metrics.knows(&text_value, font) {
                let size = unsafe { surface.text_size(a, &text_value, font)? };
                metrics.learn(&text_value, font, size);
                learned = true;
            }
        }
        let commands = PAGES.with(|pages| {
            let mut pages = pages.borrow_mut();
            pages.iter_mut().find(|entry| entry.page.p == receiver && entry.page.live(a)).map(|entry| {
                if learned {
                    entry.ui.relayout();
                }
                entry.ui.draw()
            })
        });
        if let Some(commands) = commands {
            unsafe { surface.render(a, &commands, &metrics)? };
        }
        Ok(())
    })();
    if let Err(error) = &result {
        warn(a, error);
    }
    Ok(())
}

fn with_page(a: CoreAccess<'_>, receiver: *mut UObject, change: impl FnOnce(&mut PageUi)) {
    PAGES.with(|pages| {
        if let Ok(mut pages) = pages.try_borrow_mut()
            && let Some(entry) = pages.iter_mut().find(|p| p.page.p == receiver && p.page.live(a))
        {
            change(entry);
        }
    });
}

pub(crate) fn key_event(a: CoreAccess<'_>, page: *mut UObject, code: i32) -> bool {
    let Some(key) = crate::ui_host::key_from_code(code) else { return false };
    let mut handled = false;
    with_page(a, page, |p| {
        if key == Key::Escape && !p.ui.is_popup_open() && !p.ui.is_editing() {
            return;
        }
        if !matches!(code, 236 | 237) || p.ui.is_popup_open() {
            p.ui.key(key);
        }
        handled = true;
    });
    handled
}

unsafe fn input_callback(
    a: CoreAccess<'_>,
    receiver: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<hp2_core::ScriptPreCallDecision> {
    use hp2_core::ScriptPreCallDecision::{Consume, Continue};
    if !is_page(a, receiver) {
        return Ok(Continue);
    }
    // An explicit `Super.X()` call reaches the observer too; only the receiver's own dispatch counts.
    let name = name_of(a, function.cast());
    let name_id = a.intern_str(&name, FindName::Find)?;
    if unsafe { a.find_object_function_by_name(receiver, name_id, false)? } != function {
        return Ok(Continue);
    }
    let (x, y) =
        unsafe { (float_param(a, function, params, size, "X"), float_param(a, function, params, size, "Y")) };
    if debug() && name != "MouseMove" {
        log(a, &format!("HP2_UI_INPUT {name} {x:?} {y:?}"));
    }
    match (name.as_str(), x, y) {
        ("MouseMove", Some(x), Some(y)) => with_page(a, receiver, |p| p.ui.pointer_move(x, y)),
        ("LMouseDown", Some(x), Some(y)) => {
            with_page(a, receiver, |p| p.ui.pointer_down(x, y, PointerButton::Left))
        }
        ("LMouseUp", Some(x), Some(y)) => {
            with_page(a, receiver, |p| p.ui.pointer_up(x, y, PointerButton::Left))
        }
        ("MouseLeave", _, _) => with_page(a, receiver, |p| p.ui.pointer_move(-1000., -1000.)),
        ("KeyType", _, _) => {
            if let Some(ch) = unsafe { int_param(a, function, params, size, "Key") }
                .and_then(|k| u32::try_from(k).ok())
                .and_then(char::from_u32)
            {
                with_page(a, receiver, |p| p.ui.text(&ch.to_string()));
            }
        }
        _ => {}
    }
    Ok(Consume)
}

unsafe fn page_functions(a: CoreAccess<'_>, names: &[&str]) -> RuntimeResult<Option<Vec<*mut UFunction>>> {
    // `HP2_STOCK_MENUS=1` keeps the stock UnrealScript page (for comparison and as a fallback).
    if std::env::var_os("HP2_STOCK_MENUS").is_some() {
        return Ok(None);
    }
    let Some(page) = (unsafe { find_class(a, &format!("HGame.{PAGE_CLASS}"))? }) else { return Ok(None) };
    let mut out = Vec::new();
    for name in names {
        let f = unsafe {
            a.find_field(page.cast(), a.intern_str(name, FindName::Find)?, a.native_class("Core.Function")?)
        }
        .cast::<UFunction>();
        if f.is_null() {
            return Ok(None);
        }
        out.push(f);
    }
    Ok(Some(out))
}

/// Observe page painting for one draw.
pub(crate) unsafe fn install_paint(a: CoreAccess<'_>) -> RuntimeResult<Option<impl Drop + '_>> {
    let Some(functions) = (unsafe { page_functions(a, &["Paint"])? }) else { return Ok(None) };
    Ok(Some(unsafe { a.install_script_observer("ui-pages-paint", &functions, paint_callback)? }))
}

/// Route native page input before the stock handler; nested post-observers are suppressed.
pub(crate) unsafe fn install_input(a: CoreAccess<'_>) -> RuntimeResult<Option<impl Drop + '_>> {
    let Some(functions) =
        (unsafe { page_functions(a, &["MouseMove", "LMouseDown", "LMouseUp", "MouseLeave", "KeyType"])? })
    else {
        return Ok(None);
    };
    Ok(Some(unsafe { a.install_script_pre_observer("ui-pages-input", &functions, input_callback)? }))
}

/// Raises `DE_Change` on a stock control. The control's own script forwards it to the page's
/// `Notify`, exactly as a click would, so script-call hooks and observers see it.
unsafe fn notify(a: CoreAccess<'_>, _page: *mut UObject, control: *mut UObject) -> RuntimeResult<()> {
    const DE_CHANGE: u8 = 1;
    unsafe { invoke(a, control, "Notify", &[("E", V::U8(DE_CHANGE))], &[], std::ptr::null_mut())? };
    Ok(())
}

fn debug() -> bool {
    std::env::var_os("HP2_UI_DEBUG").is_some()
}

fn log(a: CoreAccess<'_>, line: &str) {
    if let Ok(category) = a.intern_str("Log", FindName::Add) {
        let _ = a.emit_log(category, &line.chars().map(u32::from).collect::<Vec<_>>());
    }
}

unsafe fn execute(a: CoreAccess<'_>, page: *mut UObject, h: &Handles, command: Command) -> RuntimeResult<()> {
    if debug() {
        let what = match &command {
            Command::Slider(c, v) => format!("slider {c:?} {v}"),
            Command::PickIndex(c, i) => format!("index {c:?} {i}"),
            Command::PickText(c, t) => format!("text {c:?} {t}"),
            Command::Check(c, on) => format!("check {c:?} {on}"),
            Command::Quality(i, on) => format!("quality {i} {on}"),
            Command::Extra(i, v) => format!("extra {i} {v}"),
            Command::OpenBindings => "open key bindings".to_owned(),
            Command::Back => "back".to_owned(),
        };
        log(a, &format!("HP2_UI_EXEC {what} active={}", crate::stock_menu_extensions::active()));
    }
    match command {
        Command::OpenBindings => unsafe { crate::retail_frontend::open_input_bindings(a, page)? },
        Command::Back => {
            let back = unsafe { object(a, page, "BackPageButton")? };
            unsafe {
                invoke(a, back, "Click", &[("X", V::F(0.)), ("Y", V::F(0.))], &[], std::ptr::null_mut())?
            };
        }
        Command::Slider(ctl, value) => {
            let slider = match ctl {
                Ctl::Music => Some(h.music),
                Ctl::Sound => Some(h.sound),
                Ctl::Brightness => Some(h.brightness),
                Ctl::ObjectDetail => Some(h.object_detail),
                Ctl::Scale => h.scale,
                _ => None,
            };
            if let Some(slider) = slider {
                unsafe {
                    invoke(a, slider, "SetValue", &[("NewValue", V::F(value))], &[], std::ptr::null_mut())?
                };
            }
        }
        Command::PickIndex(ctl, index) => {
            let combo = if ctl == Ctl::Resolution { h.resolution } else { h.textures };
            unsafe {
                invoke(
                    a,
                    combo,
                    "SetSelectedIndex",
                    &[("Index", V::I(i32::try_from(index).unwrap_or(0)))],
                    &[],
                    std::ptr::null_mut(),
                )?
            };
        }
        Command::PickText(ctl, choice) => {
            let combo = match ctl {
                Ctl::Display => h.display,
                Ctl::Advanced(i) => h.advanced.get(i).copied(),
                _ => None,
            };
            if let Some(combo) = combo {
                unsafe { set_text(a, combo, &choice)? };
                unsafe { notify(a, page, combo)? };
            }
        }
        Command::Quality(index, on) => {
            let units = |t: &str| t.chars().map(u32::from).collect::<Vec<_>>();
            let key = crate::render_device_owner::QUALITY_KEYS
                .get(index)
                .ok_or_else(|| RuntimeError::new("Unknown quality setting"))?;
            a.config_update_system_staged(&[(
                units(crate::render_device_owner::QUALITY_SECTION),
                units(key),
                units(if on { "True" } else { "False" }),
            )])?;
            let quality = crate::render_device_owner::quality_settings(a);
            #[cfg(feature = "renderer-wgpu")]
            unsafe {
                crate::render_device_owner::set_global_quality(a, quality)?
            };
            #[cfg(not(feature = "renderer-wgpu"))]
            let _ = quality;
        }
        Command::Extra(index, value) => {
            let set = PAGES.with(|pages| {
                pages
                    .borrow()
                    .iter()
                    .find(|p| p.page.p == page)
                    .and_then(|p| p.data.extras.get(index).map(|(o, _)| o.set))
            });
            let set = set.ok_or_else(|| RuntimeError::new("Unknown extra setting"))?;
            unsafe { set(a, value)? };
        }
        Command::Check(ctl, on) => {
            let control = match ctl {
                Ctl::ShowFps => h.fps,
                Ctl::Gameplay(i) => h.gameplay.get(i).copied().flatten(),
                _ => None,
            }
            .ok_or_else(|| RuntimeError::new("Settings checkbox unavailable"))?;
            unsafe { boolean(a, control, "bChecked", on)? };
            unsafe { notify(a, page, control)? };
        }
    }
    Ok(())
}

/// Runs the commands the view queued. Called inside the engine tick, where the stock hook that
/// drives the `stock_*` observers is active, so the same `Notify` path as a stock click runs.
pub(crate) unsafe fn tick(a: CoreAccess<'_>) -> RuntimeResult<()> {
    let work: Vec<(*mut UObject, Vec<Command>)> = PAGES.with(|pages| {
        let Ok(mut pages) = pages.try_borrow_mut() else { return Vec::new() };
        pages.retain(|p| p.page.live(a));
        pages
            .iter()
            .map(|p| (p.page.p, std::mem::take(&mut *p.data.queue.borrow_mut())))
            .filter(|(_, c)| !c.is_empty())
            .collect()
    });
    for (page, commands) in work {
        let handles = unsafe { Handles::resolve(a, page)? };
        for command in commands {
            unsafe { execute(a, page, &handles, command)? };
        }
    }
    Ok(())
}

pub(crate) fn dismiss_popup(a: CoreAccess<'_>, page: *mut UObject) -> bool {
    let mut dismissed = false;
    with_page(a, page, |p| {
        if p.ui.is_popup_open() {
            p.ui.key(Key::Escape);
            dismissed = true;
        }
    });
    dismissed
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use hp2_core::core_access::{CoreOptions, CoreOwner};

    pub(crate) fn bloom_strength_widget_pointer_value() -> f32 {
        let store = Store::new();
        let data = Data::new(&store);
        data.section.set(SettingsSection::Graphics);
        data.more.set(true);
        data.extras[BLOOM_STRENGTH_EXTRA].1.set(100.);
        let view_data = data.clone();
        let mut ui = Ui::new(store, move || view(&view_data), HostMetrics::default())
            .with_stylesheet(ui_theme::stylesheet())
            .with_skin(ui_theme::skin());
        ui.resize(640., 480.);
        let bloom = ui.rect_of(&key_of(Ctl::Quality(3))).unwrap();
        let rect = ui.rect_of(&format!("Extra{BLOOM_STRENGTH_EXTRA}")).unwrap();
        assert!(rect.y > bloom.y && rect.y - bloom.y <= ROW_H + 1.);
        assert!(!data.quality[3].get());
        let (x, y) = (rect.x + rect.w * 0.25, rect.y + rect.h / 2.);
        ui.pointer_move(x, y);
        ui.pointer_down(x, y, PointerButton::Left);
        ui.pointer_up(x, y, PointerButton::Left);
        let commands = std::mem::take(&mut *data.queue.borrow_mut());
        let value = commands
            .iter()
            .find_map(|command| match command {
                Command::Extra(BLOOM_STRENGTH_EXTRA, value) => Some(*value),
                _ => None,
            })
            .expect("slider must queue the bloom strength change");
        assert!((0. ..100.).contains(&value) && value % 5. == 0.);
        value
    }

    #[test]
    fn bloom_strength_widget_pointer_and_steps() {
        bloom_strength_widget_pointer_value();
    }

    #[test]
    fn gamepad_invert_widget_persistence_and_failed_write() {
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };

        // Startup publishes several process-wide SDL options. Keep this consumer
        // witness isolated from other library tests, including their controller state.
        if std::env::var_os("HP2_ISOLATED_INVERT_TEST").is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "ui_pages::tests::gamepad_invert_widget_persistence_and_failed_write",
                    "--nocapture",
                ])
                .env("HP2_ISOLATED_INVERT_TEST", "1")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }

        struct RestoreInvert(bool);
        impl Drop for RestoreInvert {
            fn drop(&mut self) {
                hp2_platform::input_options::set_gamepad_invert_y(self.0);
            }
        }

        let _restore = RestoreInvert(hp2_platform::input_options::gamepad_invert_y());
        let root = std::env::temp_dir().join(format!(
            "hp2-invert-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let ini = root.join("Game.ini");
        fs::write(&ini, b"[SDLDrv.SDLClient]\nGamepadInvertY=False\n").unwrap();
        let open = || {
            CoreOwner::new(CoreOptions {
                content_profile: None,
                data_root: root.clone(),
                system_ini: ini.clone(),
                user_ini: root.join("User.ini"),
                command_line: vec![],
                output: |_, _, _| Ok(()),
                log_file: None,
            })
            .unwrap()
        };
        let owner = open();
        let access = owner.access();
        hp2_platform::input_options::set_gamepad_invert_y(false);
        let store = Store::new();
        let data = Data::new(&store);
        data.section.set(SettingsSection::Input);
        data.extras[GAMEPAD_INVERT_Y_EXTRA].1.set((data.extras[GAMEPAD_INVERT_Y_EXTRA].0.get)(access));
        let view_data = data.clone();
        let mut ui = Ui::new(store, move || view(&view_data), HostMetrics::default())
            .with_stylesheet(ui_theme::stylesheet())
            .with_skin(ui_theme::skin());
        ui.resize(640., 480.);
        let rect = ui.rect_of(&format!("Extra{GAMEPAD_INVERT_Y_EXTRA}")).unwrap();
        let (x, y) = (rect.x + rect.w / 2., rect.y + rect.h / 2.);
        ui.pointer_move(x, y);
        ui.pointer_down(x, y, PointerButton::Left);
        ui.pointer_up(x, y, PointerButton::Left);
        let commands = std::mem::take(&mut *data.queue.borrow_mut());
        assert_eq!(commands.len(), 1);
        let Command::Extra(index, value) = commands.into_iter().next().unwrap() else {
            panic!("invert checkbox did not queue an extra option");
        };
        assert_eq!(index, GAMEPAD_INVERT_Y_EXTRA);
        assert_eq!(value, 1.);
        unsafe { (data.extras[index].0.set)(access, value).unwrap() };
        assert!(hp2_platform::input_options::gamepad_invert_y());
        assert!(crate::input_options::gamepad_invert_y(access));
        owner.shutdown().unwrap();

        let reopened = open();
        let access = reopened.access();
        assert!(crate::input_options::gamepad_invert_y(access));
        hp2_platform::input_options::set_gamepad_invert_y(false);
        crate::input_options::apply_persisted(access, false);
        assert!(hp2_platform::input_options::gamepad_invert_y(), "startup must publish the reopened setting");
        let reopened_store = Store::new();
        let reopened_data = Data::new(&reopened_store);
        reopened_data.extras[GAMEPAD_INVERT_Y_EXTRA]
            .1
            .set((reopened_data.extras[GAMEPAD_INVERT_Y_EXTRA].0.get)(access));
        assert_eq!(reopened_data.extras[GAMEPAD_INVERT_Y_EXTRA].1.get(), 1.);
        reopened_data.section.set(SettingsSection::Input);
        let reopened_view = reopened_data.clone();
        let reopened_ui = Ui::new(reopened_store, move || view(&reopened_view), HostMetrics::default())
            .with_stylesheet(ui_theme::stylesheet())
            .with_skin(ui_theme::skin());
        assert!(reopened_ui.rect_of(&format!("Extra{GAMEPAD_INVERT_Y_EXTRA}")).is_some());
        let displaced = root.with_extension("saved");
        fs::rename(&root, &displaced).unwrap();
        fs::write(&root, b"not a directory").unwrap();
        assert!(crate::input_options::set_gamepad_invert_y(access, false).is_err());
        assert!(crate::input_options::gamepad_invert_y(access), "failed write must retain cached value");
        assert!(hp2_platform::input_options::gamepad_invert_y(), "failed write must retain live value");
        fs::remove_file(&root).unwrap();
        fs::rename(&displaced, &root).unwrap();
        reopened.shutdown().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(feature = "compiled-script-catalog")]
    #[test]
    #[ignore = "requires retail data and HP2_ARTIFACT_DIR"]
    fn retail_input_routes_to_own_page_and_releases_navigation() {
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
        let source = PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("retail root"));
        let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact root"))
            .join(format!("pages-input-{}", std::process::id()));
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
        let previous_section = SECTION.with(|current| current.replace(SettingsSection::Display));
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
            let first = make("HGame.FESoundVideoPage");
            let second = make("HGame.FESoundVideoPage");
            let root_window = make("UWindow.UWindowRootWindow");
            let set_object = |object, name, value| {
                prop(a, object, name, "Core.ObjectProperty", size_of::<*mut UObject>())
                    .unwrap()
                    .cast::<*mut UObject>()
                    .write_unaligned(value);
            };
            set_object(root_window, "Root", root_window);
            for page in [first, second] {
                set_object(page, "Root", root_window);
                set_object(page, "ParentWindow", root_window);
                boolean(a, page, "bAlwaysBehind", true).unwrap();
                for (name, value) in [("WinWidth", 640_f32), ("WinHeight", 480.)] {
                    prop(a, page, name, "Core.FloatProperty", 4)
                        .unwrap()
                        .cast::<f32>()
                        .write_unaligned(value);
                }
            }
            // Mount the actual view directly: stock-control creation and paint
            // resources are separate acceptance, not faked by this input check.
            let mount = |page| {
                let store = Store::new();
                let data = Data::new(&store);
                let metrics = HostMetrics::default();
                let view_data = data.clone();
                let mut ui = Ui::new(store, move || view(&view_data), metrics.clone())
                    .with_stylesheet(ui_theme::stylesheet())
                    .with_skin(ui_theme::skin());
                ui.resize(640., 480.);
                PAGES.with(|pages| {
                    pages.borrow_mut().push(PageUi {
                        page: Weak::new(page),
                        ui,
                        data: data.clone(),
                        metrics,
                        hidden: false,
                    })
                });
                data
            };
            let first_data = mount(first);
            let second_data = mount(second);
            let guard = install_input(a).unwrap().expect("retail settings input observers");
            let coordinates = |page, key| {
                PAGES.with(|pages| {
                    let pages = pages.borrow();
                    let page = pages.iter().find(|entry| entry.page.p == page).unwrap();
                    let rect = page.ui.rect_of(key).unwrap();
                    (rect.x + rect.w / 2., rect.y + rect.h / 2.)
                })
            };
            let send = |page, name: &str, x, y| {
                invoke(a, page, name, &[("Y", V::F(y)), ("X", V::F(x))], &[], ptr::null_mut()).unwrap();
            };
            let click = |page, key| {
                let (x, y) = coordinates(page, key);
                send(page, "LMouseDown", x, y);
                send(page, "LMouseUp", x, y);
            };
            let (x, y) = coordinates(first, "SectionInput");
            send(first, "MouseMove", x, y);
            assert_eq!(first_data.section.get(), SettingsSection::Display, "hover is not activation");
            click(second, "SectionAudio");
            assert_eq!(second_data.section.get(), SettingsSection::Audio);
            assert_eq!(
                first_data.section.get(),
                SettingsSection::Display,
                "receiver identity must select its own cached view"
            );
            click(first, "SectionInput");
            assert_eq!(first_data.section.get(), SettingsSection::Input);
            assert_eq!(second_data.section.get(), SettingsSection::Audio);
            assert_eq!(SECTION.with(|current| current.get()), SettingsSection::Input);
            drop(guard);
            click(first, "SectionGraphics");
            assert_eq!(
                first_data.section.get(),
                SettingsSection::Input,
                "stock input alone must not mutate the Rust view"
            );
            PAGES.with(|pages| pages.borrow_mut().clear());
            SECTION_LOG.with(|log| log.borrow_mut().clear());
        }
        SECTION.with(|current| current.set(previous_section));
        owner.shutdown().unwrap();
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
        slider: *mut UObject,
        text_size: *mut UFunction,
        set_value: *mut UFunction,
        x: f32,
        y: f32,
        armed: bool,
        entries: usize,
        sets: usize,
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
        if receiver == witness.slider && function == witness.set_value {
            witness.sets += 1;
            WITNESS.with(|slot| slot.set(Some(witness)));
        } else if witness.armed && receiver == witness.page && function == witness.text_size {
            witness.armed = false;
            witness.entries += 1;
            WITNESS.with(|slot| slot.set(Some(witness)));
            // Observer-injected input at a genuine interpreted TextSize body boundary.
            unsafe {
                for name in ["LMouseDown", "LMouseUp"] {
                    invoke(
                        a,
                        witness.page,
                        name,
                        &[("X", V::F(witness.x)), ("Y", V::F(witness.y))],
                        &[],
                        ptr::null_mut(),
                    )?;
                }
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
    fn retail_slider_action_injected_during_page_text_size_is_delivered_once() {
        assert!(std::env::var_os("HP2_STOCK_MENUS").is_none());
        let source = std::path::PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("retail root"));
        let root = std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact root"))
            .join(format!("pages-paint-reentry-{}", std::process::id()));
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
        let previous_section = SECTION.with(|section| section.replace(SettingsSection::Display));
        // SAFETY: all fixture objects and function records remain owned by the live engine.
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
            let page = make("HGame.FESoundVideoPage");
            let root_window = make("UWindow.UWindowRootWindow");
            let canvas = make("Engine.Canvas");
            let white = a
                .static_load_object(
                    a.native_class("Engine.Texture").unwrap(),
                    ptr::null_mut(),
                    hp2_core::lit!("UWindow.WhiteTexture"),
                    0,
                )
                .unwrap();
            assert!(!white.is_null());
            let set_object = |o, name, value| {
                prop(a, o, name, "Core.ObjectProperty", size_of::<*mut UObject>())
                    .unwrap()
                    .cast::<*mut UObject>()
                    .write_unaligned(value);
            };
            let set_float = |o, name, value: f32| {
                prop(a, o, name, "Core.FloatProperty", 4).unwrap().cast::<f32>().write_unaligned(value);
            };
            set_object(root_window, "Root", root_window);
            set_object(page, "Root", root_window);
            set_object(page, "ParentWindow", root_window);
            boolean(a, page, "bAlwaysBehind", true).unwrap();
            boolean(a, page, "bWindowVisible", true).unwrap();
            set_float(page, "WinWidth", 640.);
            set_float(page, "WinHeight", 480.);
            let mut brightness = ptr::null_mut();
            for name in ["MusicVolumeSlider", "SoundVolumeSlider", "BrightnessSlider", "ObjectDetailSlider"] {
                let slider = make("HGame.HPMenuOptionHSlider");
                set_object(page, name, slider);
                set_object(slider, "Root", root_window);
                set_object(slider, "ParentWindow", page);
                set_object(slider, "OwnerWindow", page);
                set_object(slider, "NotifyWindow", page);
                set_float(slider, "WinLeft", 160.);
                set_float(slider, "WinTop", 200.);
                set_float(slider, "WinWidth", 133.);
                set_float(slider, "WinHeight", 24.);
                prop(a, slider, "Step", "Core.IntProperty", 4).unwrap().cast::<i32>().write_unaligned(1);
                set_float(slider, "MinValue", 2.);
                set_float(slider, "MaxValue", 10.);
                set_float(slider, "Value", 2.);
                if name == "BrightnessSlider" {
                    brightness = slider;
                }
            }
            for name in ["ResolutionCombo", "TextureDetailCombo"] {
                let combo = make("HGame.HPMenuOptionCombo");
                let edit = make("UWindow.UWindowEditBox");
                let list = make("UWindow.UWindowComboList");
                let sentinel = make("UWindow.UWindowComboListItem");
                set_object(page, name, combo);
                set_object(combo, "Root", root_window);
                set_object(combo, "ParentWindow", page);
                set_object(combo, "EditBox", edit);
                set_object(combo, "List", list);
                set_object(list, "Items", sentinel);
            }
            // One real visible child exercises the normal hide path; the remaining
            // handles are manually assembled, not claimed to have run Created.
            set_object(page, "FirstChildWindow", brightness);
            set_object(page, "LastChildWindow", brightness);
            boolean(a, brightness, "bWindowVisible", true).unwrap();
            boolean(a, brightness, "bAlwaysBehind", true).unwrap();
            let function = |receiver: *mut UObject, name: &str| {
                let id = a.intern_str(name, FindName::Find).unwrap();
                let result = a.find_object_function_by_name(receiver, id, false).unwrap();
                assert!(!result.is_null(), "missing {name}");
                result
            };
            let text_size = function(page, "TextSize");
            let set_value = function(brightness, "SetValue");
            WITNESS.with(|slot| {
                slot.set(Some(Witness {
                    page,
                    slider: brightness,
                    text_size,
                    set_value,
                    x: 0.,
                    y: 0.,
                    armed: false,
                    entries: 0,
                    sets: 0,
                }))
            });
            let _scope = a
                .install_script_scope_observer("pages-paint-reentry-witness", &[text_size, set_value], scope)
                .unwrap();
            let _input = install_input(a).unwrap().expect("retail settings input observer");
            let _paint = install_paint(a).unwrap().expect("retail settings paint observer");
            let paint = || {
                invoke(
                    a,
                    page,
                    "Paint",
                    &[("C", V::Obj(canvas)), ("X", V::F(0.)), ("Y", V::F(0.))],
                    &[],
                    ptr::null_mut(),
                )
                .unwrap()
            };
            paint();
            let (x, y) = PAGES.with(|pages| {
                let pages = pages.borrow();
                let entry = pages.iter().find(|entry| entry.page.p == page).expect("paint mounts the page");
                let rect = entry.ui.rect_of("Brightness").expect("brightness control is laid out");
                (rect.x + rect.w * 0.9, rect.y + rect.h / 2.)
            });
            for name in ["LMouseDown", "LMouseUp"] {
                invoke(a, page, name, &[("X", V::F(x)), ("Y", V::F(y))], &[], ptr::null_mut()).unwrap();
            }
            tick(a).unwrap();
            let expected = slider_value(a, brightness).unwrap();
            assert!(expected > 2., "ordinary page action must change the real slider");
            assert_eq!(WITNESS.with(Cell::get).unwrap().sets, 1, "ordinary action executes SetValue once");
            set_float(brightness, "Value", 2.);
            paint();
            PAGES.with(|pages| {
                let pages = pages.borrow();
                pages.iter().find(|entry| entry.page.p == page).unwrap().metrics.clear();
            });
            WITNESS.with(|slot| {
                let mut witness = slot.get().unwrap();
                witness.x = x;
                witness.y = y;
                witness.sets = 0;
                witness.armed = true;
                slot.set(Some(witness));
            });
            paint();
            assert_eq!(WITNESS.with(Cell::get).unwrap().entries, 1, "paint must enter retail TextSize");
            tick(a).unwrap();
            assert_eq!(
                slider_value(a, brightness).unwrap(),
                expected,
                "reentrant action must reach the real slider"
            );
            assert_eq!(WITNESS.with(Cell::get).unwrap().sets, 1, "reentrant action executes SetValue once");
            WITNESS.with(|slot| slot.set(None));
            PAGES.with(|pages| pages.borrow_mut().clear());
            SECTION_LOG.with(|log| log.borrow_mut().clear());
        }
        SECTION.with(|section| section.set(previous_section));
        owner.shutdown().unwrap();
    }
}
