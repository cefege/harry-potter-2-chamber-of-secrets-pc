//! Menu styling and ornaments inspired by the retail starry title screen.
use std::sync::LazyLock;

use hp2_ui::{
    BlendMode, Color, Edges, Fit, Font, Node, PopupMetrics, Size, Skin, SkinPart, SliderMetrics, Style,
    Stylesheet, TextAlign, TextureRef, button, col, image, label,
};

// Opaque content surfaces (for example the language grid), not the book backdrop.
pub(crate) const BACKGROUND: Color = Color(13, 18, 26, 255);
pub(crate) const PANEL: Color = Color(20, 20, 43, 255);
pub(crate) const CONTROL: Color = Color(32, 32, 60, 255);
pub(crate) const HOVER: Color = Color(82, 70, 105, 255);
pub(crate) const ACCENT: Color = Color(189, 161, 109, 255);
pub(crate) const TEXT: Color = Color(255, 245, 221, 255);
// Keep interactive controls brighter than the decorative frame and blue backdrop.
const CONTROL_GOLD: Color = Color(232, 192, 115, 255);
pub(crate) const NAV_X: f32 = 28.;
pub(crate) const NAV_Y: f32 = 112.;
pub(crate) const NAV_W: f32 = 176.;
pub(crate) const NAV_H: f32 = 34.;
pub(crate) const NAV_STEP: f32 = 40.;
pub(crate) const CONTENT_X: f32 = 224.;
pub(crate) const CONTENT_W: f32 = 388.;
pub(crate) const BACK_Y: f32 = 376.;
pub(crate) fn skin() -> Skin {
    Skin::new()
        .with_color(SkinPart::ButtonIdle, Color(0, 0, 0, 0))
        .with_color(SkinPart::ButtonHover, HOVER)
        .with_color(SkinPart::ButtonDown, CONTROL)
        .with_color(SkinPart::BoxIdle, CONTROL)
        .with_color(SkinPart::BoxHover, HOVER)
        .with_color(SkinPart::ListBackground, PANEL)
        .with_color(SkinPart::ListRowSelected, HOVER)
        .with_color(SkinPart::SliderTrack, CONTROL_GOLD)
        .with_color(SkinPart::SliderTrackHover, TEXT)
        .with_color(SkinPart::SliderThumb, TEXT)
        .with_color(SkinPart::CheckOff, Color(28, 24, 20, 255))
        .with_color(SkinPart::CheckOffHover, Color(64, 48, 26, 255))
        .with_color(SkinPart::CheckOn, CONTROL_GOLD)
        .with_color(SkinPart::CheckOnHover, TEXT)
        .with_slider(SliderMetrics { track_dx: 0., thumb_start: 0., travel: 138., thumb_width: 10. })
        .with_check_size(18.)
        .with_box(0., 10.)
        .with_popup(PopupMetrics { row_height: 26., top: 4., bottom: 4., inset: 4., text_dx: 10. })
}

pub(crate) fn stylesheet() -> Stylesheet {
    Stylesheet::new()
        .with("header", Style { color: ACCENT, font: Font::Bold, ..Style::default() })
        .with("caption", Style { color: TEXT, font: Font::Bold, ..Style::default() })
        .with("selected-tab", Style { color: ACCENT, font: Font::Bold, ..Style::default() })
}

pub(crate) fn navigation(caption: &str) -> Node {
    button(caption)
        .font(Font::Bold)
        .color(TEXT)
        .text_align(TextAlign::Left)
        .padding(Edges { left: 12., ..Edges::default() })
        .width(Size::Px(NAV_W))
        .height(Size::Px(NAV_H))
}

pub(crate) fn heading(caption: &str) -> Node {
    label(caption).font(Font::Slot(4)).color(TEXT).height(Size::Px(34.))
}

// This authored SVG deliberately uses only filled rectangles. Convert its geometry
// once into ordinary UI nodes; no runtime file access or general SVG renderer is needed.
fn ornaments() -> &'static [(f32, f32, f32, f32)] {
    static RECTS: LazyLock<Vec<(f32, f32, f32, f32)>> = LazyLock::new(|| {
        include_str!("../assets/menu-ornament.svg")
            .lines()
            .filter(|line| line.trim_start().starts_with("<rect "))
            .map(|line| {
                let attr = |name: &str| -> f32 {
                    line.split_once(name)
                        .expect("ornament attribute")
                        .1
                        .split_once('"')
                        .expect("ornament attribute end")
                        .0
                        .parse()
                        .expect("numeric ornament attribute")
                };
                (attr("x=\""), attr("y=\""), attr("width=\""), attr("height=\""))
            })
            .collect()
    });
    &RECTS
}

pub(crate) fn frame(title: &str) -> Node {
    let mut frame = col().width(Size::Px(640.)).height(Size::Px(480.));
    if title == "Main Menu" {
        for (texture, x) in [("MenuArt.cosLogo1", 220.), ("MenuArt.cosLogo2", 320.)] {
            frame = frame.child(
                image(TextureRef(texture.into()), Fit::Stretch)
                    .at(x, 8.)
                    .width(Size::Px(100.))
                    .height(Size::Px(100.))
                    .color(Color(255, 255, 255, 255))
                    .blend(BlendMode::Masked),
            );
        }
    }
    for &(x, y, w, h) in ornaments() {
        // The key binding columns have a wider left side.
        if title == "Key bindings" && x == 211. && y == 104. {
            continue;
        }
        frame = frame.child(col().at(x, y).width(Size::Px(w)).height(Size::Px(h)).background(ACCENT));
    }
    if title == "Key bindings" {
        frame =
            frame.child(col().at(338., 104.).width(Size::Px(1.)).height(Size::Px(304.)).background(ACCENT));
    }
    if title != "Main Menu" {
        frame = frame.child(heading(title).at(28., 48.).width(Size::Px(180.)));
    }
    frame
}
