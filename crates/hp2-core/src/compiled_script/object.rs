//! Handwritten bodies for frozen retail Core.Object functions.
use crate::{
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    math,
    name_owner::FindName,
    script_binding::{ScriptFieldDescriptor, ScriptSignature},
    script_call::{CallStorage, CallValue, NativeCall},
};
use hp2_abi::{
    FVector,
    engine::generated::{UFunction, UObject},
};

const fn field(
    identity: &'static str,
    kind: &'static str,
    offset: usize,
    size: usize,
    flags: u64,
    type_identity: Option<&'static str>,
) -> ScriptFieldDescriptor {
    ScriptFieldDescriptor {
        identity,
        kind,
        offset,
        element_size: size,
        array_dim: 1,
        property_flags: flags,
        bit_mask: 0,
        type_identity,
        inner: None,
        fixed_count: None,
    }
}

// The original plane operators make a virtual, observable nested PlaneF call.
const PLANE_F_SIGNATURE: ScriptSignature = ScriptSignature {
    properties_size: 48,
    properties_align: 4,
    parms_size: 32,
    num_parms: 5,
    return_value_offset: 16,
    function_flags: 8194,
    fields: &[
        field("Core.Object.PlaneF.X", "Core.FloatProperty", 0, 4, 128, None),
        field("Core.Object.PlaneF.Y", "Core.FloatProperty", 4, 4, 128, None),
        field("Core.Object.PlaneF.Z", "Core.FloatProperty", 8, 4, 128, None),
        field("Core.Object.PlaneF.W", "Core.FloatProperty", 12, 4, 128, None),
        field(
            "Core.Object.PlaneF.ReturnValue",
            "Core.StructProperty",
            16,
            16,
            1408,
            Some("Core.Object.Plane"),
        ),
        field("Core.Object.PlaneF.p", "Core.StructProperty", 32, 16, 0, Some("Core.Object.Plane")),
    ],
};

fn plane_address(call: &NativeCall<'_>, value: CallValue) -> RuntimeResult<*mut f32> {
    let slot = call.value_address(value, 0)?;
    if slot.field.kind != "Core.StructProperty"
        || slot.extent != 16
        || !slot.field.type_identity.is_some_and(|s| s.eq_ignore_ascii_case("Core.Object.Plane"))
    {
        return Err(RuntimeError::new("native call value is not a Plane"));
    }
    Ok(slot.address.cast())
}

fn read_plane(call: &NativeCall<'_>, value: CallValue) -> RuntimeResult<[f32; 4]> {
    let p = plane_address(call, value)?;
    // SAFETY: the validated plane has four initialized, possibly unaligned floats.
    Ok(unsafe {
        [p.read_unaligned(), p.add(1).read_unaligned(), p.add(2).read_unaligned(), p.add(3).read_unaligned()]
    })
}

fn write_plane(call: &mut NativeCall<'_>, value: CallValue, data: [f32; 4]) -> RuntimeResult<()> {
    let p = plane_address(call, value)?;
    // SAFETY: the validated plane is writable and contains no managed fields.
    unsafe {
        for (i, v) in data.into_iter().enumerate() {
            p.add(i).write_unaligned(v);
        }
        if value == CallValue::Return {
            call.mark_return_initialized();
        }
    }
    Ok(())
}

/// # Safety
/// The call owner supplies a validated retail function and rooted storage.
pub unsafe fn vec(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let v = FVector {
        x: call.float(CallValue::Argument(0), 0)?,
        y: call.float(CallValue::Argument(1), 0)?,
        z: call.float(CallValue::Argument(2), 0)?,
    };
    call.set_vector(CallValue::Local(4), 0, v)?;
    call.set_vector(CallValue::Return, 0, call.vector(CallValue::Local(4), 0)?)
}

/// # Safety
/// The call owner supplies a validated retail function and rooted storage.
pub unsafe fn v_size_2d(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let mut v = call.vector(CallValue::Argument(0), 0)?;
    v.z = 0.0;
    call.set_vector(CallValue::Argument(0), 0, v)?;
    call.set_float(CallValue::Return, 0, (math::dot3(v, v) as f64).sqrt() as f32)
}

/// # Safety
/// The call owner supplies a validated retail function and rooted storage.
pub unsafe fn plane_f(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let p = [
        call.float(CallValue::Argument(0), 0)?,
        call.float(CallValue::Argument(1), 0)?,
        call.float(CallValue::Argument(2), 0)?,
        call.float(CallValue::Argument(3), 0)?,
    ];
    write_plane(call, CallValue::Local(5), p)?;
    let p = read_plane(call, CallValue::Local(5))?;
    write_plane(call, CallValue::Return, p)
}

/// # Safety
/// The call owner supplies a validated retail function and rooted storage.
pub unsafe fn plane_v(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let v = call.vector(CallValue::Argument(0), 0)?;
    let p = [v.x, v.y, v.z, call.float(CallValue::Argument(1), 0)?];
    write_plane(call, CallValue::Local(3), p)?;
    let p = read_plane(call, CallValue::Local(3))?;
    write_plane(call, CallValue::Return, p)
}

/// # Safety
/// The call owner supplies a validated retail function and rooted storage.
pub unsafe fn plane_c(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let p = [call.float(CallValue::Argument(0), 0)?; 4];
    write_plane(call, CallValue::Local(2), p)?;
    let p = read_plane(call, CallValue::Local(2))?;
    write_plane(call, CallValue::Return, p)
}

unsafe fn call_plane_f(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    call: &mut NativeCall<'_>,
    values: [f32; 4],
) -> RuntimeResult<()> {
    let name = access.intern_str("PlaneF", FindName::Find)?;
    let function = unsafe { access.find_object_function_by_name(receiver, name, false)? };
    let result = plane_address(call, CallValue::Return)?;
    let mut params = [0f32; 8];
    params[..4].copy_from_slice(&values);
    let mut nested = unsafe {
        NativeCall::new(
            &PLANE_F_SIGNATURE,
            CallStorage { address: params.as_mut_ptr().cast(), len: 32 },
            Some(CallStorage { address: result.cast(), len: 16 }),
            &[true; 4],
            &[],
        )?
    };
    unsafe {
        access.execute_script_function(receiver, function, &mut nested)?;
        call.mark_return_initialized();
    }
    Ok(())
}

/// # Safety
/// The call owner supplies a validated retail function and rooted storage.
pub unsafe fn add_plane_plane(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = read_plane(call, CallValue::Argument(0))?;
    let b = read_plane(call, CallValue::Argument(1))?;
    unsafe { call_plane_f(access, receiver, call, [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]]) }
}

/// # Safety
/// The call owner supplies a validated retail function and rooted storage.
pub unsafe fn subtract_plane_plane(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = read_plane(call, CallValue::Argument(0))?;
    let b = read_plane(call, CallValue::Argument(1))?;
    unsafe { call_plane_f(access, receiver, call, [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]]) }
}

/// # Safety
/// The call owner supplies a validated retail function and rooted storage.
pub unsafe fn multiply_plane_float(
    access: CoreAccess<'_>,
    receiver: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = read_plane(call, CallValue::Argument(0))?;
    let b = call.float(CallValue::Argument(1), 0)?;
    unsafe { call_plane_f(access, receiver, call, [a[0] * b, a[1] * b, a[2] * b, a[3] * b]) }
}

/// # Safety
/// The call owner supplies a validated retail function and rooted storage.
pub unsafe fn add_equal_plane_plane(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = read_plane(call, CallValue::Argument(0))?;
    let b = read_plane(call, CallValue::Argument(1))?;
    let p = [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]];
    write_plane(call, CallValue::Argument(0), p)?;
    write_plane(call, CallValue::Return, p)
}

/// # Safety
/// The call owner supplies a validated retail function and rooted storage.
pub unsafe fn subtract_equal_plane_plane(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = read_plane(call, CallValue::Argument(0))?;
    let b = read_plane(call, CallValue::Argument(1))?;
    let p = [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
    write_plane(call, CallValue::Argument(0), p)?;
    write_plane(call, CallValue::Return, p)
}

/// # Safety
/// The call owner supplies a validated retail function and rooted storage.
pub unsafe fn multiply_equal_plane_float(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let a = read_plane(call, CallValue::Argument(0))?;
    let b = call.float(CallValue::Argument(1), 0)?;
    let p = [a[0] * b, a[1] * b, a[2] * b, a[3] * b];
    write_plane(call, CallValue::Argument(0), p)?;
    write_plane(call, CallValue::Return, p)
}

/// # Safety
/// The call owner supplies a validated retail function and rooted storage.
pub unsafe fn begin_state(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    Ok(())
}

/// # Safety
/// The call owner supplies a validated retail function and rooted storage.
pub unsafe fn end_state(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    Ok(())
}
