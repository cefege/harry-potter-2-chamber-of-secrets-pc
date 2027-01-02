//! Frame-free native bindings for the source-shared `Engine.ScriptedTexture` natives.
//!
//! Handlers read a marshalled `NativeCall`; the interpreted bridge and compiled callers share
//! them. The bridge/caller owns and destroys the FString parameters.

use hp2_abi::engine::generated::{FColor, TArrayRaw, UFont, UObject, UTexture};
use hp2_core::{
    canonical_vm_native::FrameFreeNativeSpec,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    native_text::fstring_units,
    script_call::{CallValue, NativeCall},
};

pub(crate) static FRAME_FREE_NATIVES: [FrameFreeNativeSpec; 5] = [
    FrameFreeNativeSpec {
        class_name: "Engine.ScriptedTexture",
        function_name: "DrawText",
        native_index: Some(472),
        handler: draw_text,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.ScriptedTexture",
        function_name: "DrawTile",
        native_index: Some(473),
        handler: draw_tile,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.ScriptedTexture",
        function_name: "DrawColoredText",
        native_index: Some(474),
        handler: draw_colored_text,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.ScriptedTexture",
        function_name: "ReplaceTexture",
        native_index: Some(475),
        handler: replace_texture,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.ScriptedTexture",
        function_name: "TextSize",
        native_index: Some(476),
        handler: text_size,
        default_for: None,
    },
];

/// The `Len()` units of a string argument, read in place from its checked FString slot.
fn text_argument<'a>(
    call: &'a NativeCall<'_>,
    argument: usize,
) -> RuntimeResult<&'a [hp2_core::ansi::Tchar]> {
    let slot = call.value_address(CallValue::Argument(argument), 0)?;
    if slot.field.kind != "Core.StrProperty" || slot.extent != size_of::<TArrayRaw>() {
        return Err(RuntimeError::new("native call value kind or width mismatch"));
    }
    // SAFETY: the checked, initialized slot lives in the call's parameter storage,
    // which this borrow of the call outlives.
    Ok(unsafe { fstring_units(slot.address.cast::<TArrayRaw>()) })
}

fn color_argument(call: &NativeCall<'_>, argument: usize) -> RuntimeResult<u32> {
    let slot = call.value_address(CallValue::Argument(argument), 0)?;
    if slot.field.kind != "Core.StructProperty"
        || slot.extent != size_of::<FColor>()
        || !slot
            .field
            .type_identity
            .is_some_and(|identity| identity.eq_ignore_ascii_case("Core.Object.Color"))
    {
        return Err(RuntimeError::new("native call value is not a Color"));
    }
    // SAFETY: this initialized, checked struct contains exactly four bytes.
    let color = unsafe { slot.address.cast::<FColor>().read_unaligned() };
    Ok(u32::from_ne_bytes([color.r, color.g, color.b, color.a]))
}

unsafe fn draw_text(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let x = call.float(CallValue::Argument(0), 0)?;
    let y = call.float(CallValue::Argument(1), 0)?;
    let units = text_argument(call, 2)?;
    let font = call.object(CallValue::Argument(3), 0)?.cast::<UFont>();
    unsafe {
        crate::scripted_texture_owner::draw_text(
            access,
            object,
            Some(call),
            x,
            y,
            units.as_ptr().cast_mut().cast(),
            units.len(),
            font,
        )
    }
}

unsafe fn draw_colored_text(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let x = call.float(CallValue::Argument(0), 0)?;
    let y = call.float(CallValue::Argument(1), 0)?;
    let units = text_argument(call, 2)?;
    let font = call.object(CallValue::Argument(3), 0)?.cast::<UFont>();
    let color = color_argument(call, 4)?;
    unsafe {
        crate::scripted_texture_owner::draw_colored_text(
            access,
            object,
            Some(call),
            x,
            y,
            units.as_ptr().cast_mut().cast(),
            units.len(),
            font,
            color,
        )
    }
}

unsafe fn draw_tile(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let mut rect = [0.0_f32; 8];
    for (slot, value) in rect.iter_mut().enumerate() {
        *value = call.float(CallValue::Argument(slot), 0)?;
    }
    let texture = call.object(CallValue::Argument(8), 0)?.cast::<UTexture>();
    let masked = call.boolean(CallValue::Argument(9), 0)?;
    unsafe {
        crate::scripted_texture_owner::draw_tile(
            access,
            object,
            Some(call),
            crate::scr_tex::TileRect {
                x: rect[0],
                y: rect[1],
                xl: rect[2],
                yl: rect[3],
                u: rect[4],
                v: rect[5],
                ul: rect[6],
                vl: rect[7],
            },
            texture,
            masked,
        )
    }
}

unsafe fn replace_texture(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let texture = call.object(CallValue::Argument(0), 0)?.cast::<UTexture>();
    unsafe { crate::scripted_texture_owner::replace_texture(access, object, Some(call), texture) }
}

unsafe fn text_size(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let units = text_argument(call, 0)?;
    let font = call.object(CallValue::Argument(3), 0)?.cast::<UFont>();
    let size = unsafe {
        crate::scripted_texture_owner::text_size(
            access,
            object,
            Some(call),
            units.as_ptr().cast_mut().cast(),
            units.len(),
            font,
        )?
    };
    if let Some((width, height)) = size {
        call.set_float(CallValue::Argument(1), 0, width)?;
        call.set_float(CallValue::Argument(2), 0, height)?;
    }
    Ok(())
}
