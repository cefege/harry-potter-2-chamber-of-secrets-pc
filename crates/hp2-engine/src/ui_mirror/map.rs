//! Retail map tiles and map-owned control geometry; navigation remains in script.
use std::cell::RefCell;

use hp2_abi::engine::generated::{UClass, UObject, UProperty, UStruct, UStructProperty};
use hp2_core::{
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    name_owner::FindName,
};
use hp2_ui::{Fit, Rect, TextureRef};

use super::{Entry, Item, Weak, f32_of, i32_of, live, object_of, place};

// DrawBackground uses a 640x480 viewport into a 3x2 grid of 256px tiles.
const SCALE: f32 = 388. / 640.;
const X: f32 = 224.;
const Y: f32 = 112.;

struct Control {
    object: Weak,
    original: Rect,
    applied: Rect,
}
struct Page {
    object: Weak,
    controls: Vec<Control>,
}
thread_local! {
    static PAGES: RefCell<Vec<Page>> = const { RefCell::new(Vec::new()) };
}

unsafe fn rect(a: CoreAccess<'_>, control: *mut UObject) -> Rect {
    unsafe {
        Rect::new(
            f32_of(a, control, "WinLeft"),
            f32_of(a, control, "WinTop"),
            f32_of(a, control, "WinWidth"),
            f32_of(a, control, "WinHeight"),
        )
    }
}

fn transform(r: Rect) -> Rect {
    Rect::new(X + r.x * SCALE, Y + r.y * SCALE, r.w * SCALE, r.h * SCALE)
}

// Buttons is a fixed array of sButtonInfo, not an object-property array. Its
// MapButton member is the actual control created by AddMapButton.
unsafe fn map_buttons(a: CoreAccess<'_>, page: *mut UObject) -> RuntimeResult<Vec<*mut UObject>> {
    let invalid = || RuntimeError::new("Invalid retail map button array layout");
    let class = unsafe { (*page).class.cast::<UClass>() };
    let p = unsafe {
        a.find_field(
            class.cast(),
            a.intern_str("Buttons", FindName::Find)?,
            a.native_class("Core.StructProperty")?,
        )
    }
    .cast::<UProperty>();
    if p.is_null() {
        return Err(invalid());
    }
    let (offset, count, stride, class_size, st) = unsafe {
        (
            (*p).offset,
            (*p).array_dim,
            (*p).element_size,
            (*class).properties_size,
            (*p.cast::<UStructProperty>()).r#struct.cast::<UStruct>(),
        )
    };
    let (offset, count, stride, class_size) = (
        usize::try_from(offset).map_err(|_| invalid())?,
        usize::try_from(count).map_err(|_| invalid())?,
        usize::try_from(stride).map_err(|_| invalid())?,
        usize::try_from(class_size).map_err(|_| invalid())?,
    );
    if st.is_null()
        || count == 0
        || stride == 0
        || count
            .checked_mul(stride)
            .and_then(|n| offset.checked_add(n))
            .is_none_or(|end| end > class_size)
    {
        return Err(invalid());
    }
    let member = unsafe {
        a.find_field(
            st,
            a.intern_str("MapButton", FindName::Find)?,
            a.native_class("Core.ObjectProperty")?,
        )
    }
    .cast::<UProperty>();
    if member.is_null() {
        return Err(invalid());
    }
    let member_offset = usize::try_from(unsafe { (*member).offset }).map_err(|_| invalid())?;
    if unsafe { (*member).array_dim } != 1
        || usize::try_from(unsafe { (*member).element_size }).ok()
            != Some(size_of::<*mut UObject>())
        || member_offset
            .checked_add(size_of::<*mut UObject>())
            .is_none_or(|end| end > stride)
    {
        return Err(invalid());
    }
    let total =
        usize::try_from(unsafe { i32_of(a, page, "TotalNumMapButtons") }).map_err(|_| invalid())?;
    if total > count {
        return Err(invalid());
    }
    let mut buttons = Vec::with_capacity(total + 1);
    for i in 0..total {
        let button = unsafe {
            page.cast::<u8>()
                .add(offset + i * stride + member_offset)
                .cast::<*mut UObject>()
                .read_unaligned()
        };
        if !live(a, button) {
            return Err(invalid());
        }
        buttons.push(button);
    }
    let marker = unsafe { object_of(a, page, "HarryLocationButton") };
    if !live(a, marker) {
        return Err(invalid());
    }
    buttons.push(marker);
    Ok(buttons)
}

/// # Safety
/// `page` must be a live retail FEMapPage on the UI thread.
pub(super) unsafe fn layout(a: CoreAccess<'_>, page: *mut UObject) -> RuntimeResult<()> {
    let buttons = unsafe { map_buttons(a, page)? };
    let marker = unsafe { object_of(a, page, "HarryLocationButton") };
    PAGES.with(|pages| -> RuntimeResult<()> {
        let mut pages = pages.borrow_mut();
        pages.retain(|p| p.object.live(a));
        let pos = match pages.iter().position(|p| p.object.p == page) {
            Some(pos) => pos,
            None => {
                pages.push(Page {
                    object: unsafe { Weak::new(page) },
                    controls: Vec::new(),
                });
                pages.len() - 1
            }
        };
        let controls = &mut pages[pos].controls;
        controls.retain(|c| c.object.live(a) && buttons.contains(&c.object.p));
        for button in buttons {
            let current = unsafe { rect(a, button) };
            let index = match controls.iter().position(|c| c.object.p == button) {
                Some(index) => index,
                None => {
                    controls.push(Control {
                        object: unsafe { Weak::new(button) },
                        original: current,
                        applied: current,
                    });
                    controls.len() - 1
                }
            };
            let c = &mut controls[index];
            // Tick writes the marker's native WinLeft/WinTop each frame. Detect
            // those writes separately from our preceding transformed placement.
            if button == marker {
                if current.x != c.applied.x {
                    c.original.x = current.x;
                }
                if current.y != c.applied.y {
                    c.original.y = current.y;
                }
            }
            c.applied = transform(c.original);
            unsafe { place(a, button, c.applied)? };
        }
        Ok(())
    })
}

/// # Safety
/// `page` must be a live retail FEMapPage on the UI thread.
pub(super) unsafe fn append(
    a: CoreAccess<'_>,
    page: *mut UObject,
    out: &mut Vec<Entry>,
) -> RuntimeResult<()> {
    let page_number = unsafe { i32_of(a, page, "nCurrPage") };
    if !(0..=3).contains(&page_number) {
        return Ok(());
    }
    for row in 0..2 {
        for col in 0..3 {
            let width = if col == 2 { 128. } else { 256. };
            let height = if row == 1 { 224. } else { 256. };
            let tile = row * 3 + col + 1;
            out.push(Entry {
                index: -100 - tile,
                rect: Rect::new(
                    X + col as f32 * 256. * SCALE,
                    Y + row as f32 * 256. * SCALE,
                    width * SCALE,
                    height * SCALE,
                ),
                disabled: false,
                item: Item::Artwork {
                    texture: TextureRef(format!("HGame.Icons.Map{page_number}Texture{tile}")),
                    fit: Fit::Region(0., 0., width, height),
                    blend: hp2_ui::BlendMode::Inherit,
                },
            });
        }
    }
    Ok(())
}

/// # Safety
/// The arguments must be live UI objects on the UI thread.
pub(super) unsafe fn flat_caption(
    _a: CoreAccess<'_>,
    _page: *mut UObject,
    _child: *mut UObject,
) -> Option<String> {
    None
}

pub(super) fn replaces(name: &str) -> bool {
    name == "DrawBackground"
}
