//! Retail folio presentation; selection and navigation remain owned by the script controls.
use hp2_abi::engine::generated::{UClass, UObject};
use hp2_core::core_access::{CoreAccess, RuntimeResult};
use hp2_ui::{BlendMode, Fit, Rect, TextureRef};

use super::{
    Entry, Item, bool_of, boolean, f32_of, i32_of, live, object, object_array, object_of, place,
    prop, string_of,
};

const CARD_X: f32 = 224.;
const CARD_Y: f32 = 112.;
const CARD_SIZE: f32 = 152.;

unsafe fn artwork(
    a: CoreAccess<'_>,
    out: &mut Vec<Entry>,
    index: i32,
    texture: *mut UObject,
    rect: Rect,
    blend: BlendMode,
) {
    if live(a, texture) {
        out.push(Entry {
            index,
            rect,
            disabled: false,
            item: Item::Artwork {
                texture: TextureRef(format!("#{}", unsafe { (*texture).index })),
                fit: Fit::Stretch,
                blend,
            },
        });
    }
}

/// Reposition existing controls without changing their visibility or notification targets.
pub(super) unsafe fn layout(a: CoreAccess<'_>, page: *mut UObject) -> RuntimeResult<()> {
    unsafe {
        for (i, name) in ["BronzeButton", "SilverButton", "GoldButton"]
            .into_iter()
            .enumerate()
        {
            let button = object(a, page, name)?;
            if live(a, button) {
                place(a, button, Rect::new(28., 112. + i as f32 * 40., 176., 34.))?;
            }
        }
        for (name, x) in [("BackButton", 224.), ("ForwardButton", 420.)] {
            let button = object(a, page, name)?;
            if live(a, button) {
                place(a, button, Rect::new(x, 440., 192., 32.))?;
            }
        }
        for name in ["PreviousPageLabel", "NextPageLabel"] {
            let label = object(a, page, name)?;
            if live(a, label) {
                boolean(a, label, "bWindowVisible", false)?;
            }
        }
        let harry = object(a, page, "HarryCardBmp")?;
        if live(a, harry) {
            place(a, harry, Rect::new(28., 272., 176., 34.))?;
        }
        let (cards, count) = object_array(a, page, "SmallCardBmp")?;
        for i in 0..count {
            let card = cards
                .add(i * size_of::<*mut UObject>())
                .cast::<*mut UObject>()
                .read_unaligned();
            if live(a, card) {
                place(
                    a,
                    card,
                    Rect::new(
                        224. + (i % 5) as f32 * 78.,
                        286. + (i / 5) as f32 * 74.,
                        70.,
                        70.,
                    ),
                )?;
                boolean(a, card, "bStretched", true)?;
            }
        }
    }
    Ok(())
}

pub(super) unsafe fn flat_caption(
    a: CoreAccess<'_>,
    page: *mut UObject,
    child: *mut UObject,
) -> Option<String> {
    for (field, caption, count) in [
        ("BronzeButton", "Bronze", "strCardCountBronze"),
        ("SilverButton", "Silver", "strCardCountSilver"),
        ("GoldButton", "Gold", "strCardCountGold"),
    ] {
        if unsafe { object_of(a, page, field) } == child {
            return Some(format!("{caption}  {}", unsafe {
                string_of(a, page, count)
            }));
        }
    }
    if unsafe { object_of(a, page, "HarryCardBmp") } == child {
        return Some("Harry's card".into());
    }
    for (button, label, caption) in [
        ("BackButton", "PreviousPageLabel", "Previous"),
        ("ForwardButton", "NextPageLabel", "Next"),
    ] {
        if unsafe { object_of(a, page, button) } == child {
            let range = unsafe { string_of(a, object_of(a, page, label), "Text") };
            return Some(format!("{caption}  {range}"));
        }
    }
    None
}

/// The window's GetMouseXY subtracts each ancestor position from the root cursor.
unsafe fn mouse(a: CoreAccess<'_>, page: *mut UObject) -> (f32, f32) {
    let root = unsafe { object_of(a, page, "Root") };
    if !live(a, root) {
        return (320., 240.);
    }
    let mut x = unsafe { f32_of(a, root, "MouseX") } as i32 as f32;
    let mut y = unsafe { f32_of(a, root, "MouseY") } as i32 as f32;
    let mut window = page;
    while live(a, window) && window != root {
        x -= unsafe { f32_of(a, window, "WinLeft") };
        y -= unsafe { f32_of(a, window, "WinTop") };
        window = unsafe { object_of(a, window, "ParentWindow") };
    }
    (x, y)
}

pub(super) unsafe fn append(
    a: CoreAccess<'_>,
    page: *mut UObject,
    out: &mut Vec<Entry>,
) -> RuntimeResult<()> {
    unsafe {
        let current = object_of(a, page, "textureCurrLargeCard");
        let class = prop(
            a,
            page,
            "classCurWC",
            "Core.ClassProperty",
            size_of::<*mut UClass>(),
        )?
        .cast::<*mut UClass>()
        .read_unaligned();
        let rect = Rect::new(CARD_X, CARD_Y, CARD_SIZE, CARD_SIZE);
        if live(a, class.cast()) {
            let defaults = a.default_object(class)?;
            if bool_of(a, defaults, "bIsLayered") {
                let (layers, count) = object_array(a, defaults, "textureLayers")?;
                let (x, y) = mouse(a, page);
                let dx = ((x - 320.) / 320.) * 6. * CARD_SIZE / 128.;
                let dy = ((y - 240.) / 240.) * 6. * CARD_SIZE / 128.;
                for i in (0..count.min(3)).rev() {
                    let texture = layers
                        .add(i * size_of::<*mut UObject>())
                        .cast::<*mut UObject>()
                        .read_unaligned();
                    let shift = if i == 2 && bool_of(a, defaults, "bLastLayerIsFire") {
                        0.
                    } else {
                        i as f32
                    };
                    artwork(
                        a,
                        out,
                        -100 - i as i32,
                        texture,
                        Rect::new(rect.x + dx * shift, rect.y + dy * shift, rect.w, rect.h),
                        BlendMode::Inherit,
                    );
                }
            } else {
                artwork(a, out, -100, current, rect, BlendMode::Inherit);
            }
        } else {
            artwork(a, out, -100, current, rect, BlendMode::Inherit);
        }
        out.push(Entry {
            index: -110,
            rect: Rect::new(390., 112., 222., 160.),
            disabled: false,
            item: Item::Wrapped {
                text: string_of(a, page, "strCurrDesc"),
                font: 0,
                color: crate::ui_theme::TEXT,
            },
        });

        for (field, count, y, size) in [
            ("textureBronzeHealth", "nBronzeHealthBars", 238., 14.),
            ("textureSilverKey", "nSilverKeys", 252., 14.),
        ] {
            let texture = object_of(a, page, field);
            for i in 0..i32_of(a, page, count).max(0) {
                artwork(
                    a,
                    out,
                    if y == 238. { -200 - i } else { -300 - i },
                    texture,
                    Rect::new(28. + i as f32 * 15., y, size, size),
                    BlendMode::Inherit,
                );
            }
        }
        let selected = object_of(a, page, "HilitedCard");
        let (cards, count) = object_array(a, page, "SmallCardBmp")?;
        let selected_is_card = (0..count).any(|i| {
            cards
                .add(i * size_of::<*mut UObject>())
                .cast::<*mut UObject>()
                .read_unaligned()
                == selected
        });
        if selected_is_card && live(a, selected) && bool_of(a, selected, "bWindowVisible") {
            let scale = 1. + f32_of(a, page, "fHilitedCardScale");
            artwork(
                a,
                out,
                -400,
                object_of(a, selected, "OverTexture"),
                Rect::new(
                    f32_of(a, selected, "WinLeft"),
                    f32_of(a, selected, "WinTop"),
                    f32_of(a, selected, "WinWidth") * scale,
                    f32_of(a, selected, "WinHeight") * scale,
                ),
                BlendMode::Translucent,
            );
        }
    }
    Ok(())
}

pub(super) fn replaces(name: &str) -> bool {
    matches!(
        name,
        "BeforePaint"
            | "PaintLargeCard"
            | "PaintWizardText"
            | "PaintCardStatData"
            | "HiliteSelectedCard"
    )
}
