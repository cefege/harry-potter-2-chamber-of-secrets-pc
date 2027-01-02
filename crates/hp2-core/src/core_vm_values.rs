//! Array and string storage helpers, function parameter values, and VM string
//! formatting and conversion.

use super::*;

pub(super) fn array_allocator() -> crate::array_storage::Hp2ArrayServices {
    crate::array_storage::system_allocator()
}

pub(super) fn array_error(status: i32) -> RuntimeError {
    RuntimeError::new("Core VM array operation failed").with_context(&status.to_string())
}

#[cfg(any(test, feature = "script-reference"))]
pub(super) fn assign_string_constant<H: VmHost>(
    _access: CoreAccess<'_>,
    _vm: &VmExecutor<'_, H>,
    unicode: bool,
    frame: *mut hp2_abi::engine::generated::FFrame,
    result: *mut c_void,
) -> RuntimeResult<()> {
    let arrays = array_allocator();
    unsafe {
        crate::vm_flow::execute_string_constant(
            unicode,
            std::ptr::addr_of_mut!((*frame).code),
            result.cast(),
            arrays,
        )
    }
    .map_err(array_error)
}

#[cfg(any(test, feature = "script-reference"))]
pub(super) fn string_argument<H: VmHost>(
    _access: CoreAccess<'_>,
    vm: &VmExecutor<'_, H>,
    frame: *mut hp2_abi::engine::generated::FFrame,
    result: *mut hp2_abi::engine::generated::TArrayRaw,
) -> RuntimeResult<()> {
    // SAFETY: dispatch supplies a live frame and an initialized FString result slot.
    vm.host().with_constructed_result(
        result.cast(),
        std::mem::size_of::<hp2_abi::engine::generated::TArrayRaw>(),
        || unsafe { vm.step_argument(frame, result.cast()) },
    )
}

pub(crate) fn release_string(
    _access: CoreAccess<'_>,
    value: *mut hp2_abi::engine::generated::TArrayRaw,
) -> RuntimeResult<()> {
    let arrays = array_allocator();
    let slots = unsafe { crate::vm_string::slots(value) };
    unsafe { crate::array_storage::release(slots, arrays) }.map_err(array_error)
}

pub(crate) fn construct_function_values(
    access: CoreAccess<'_>,
    function: *mut UFunction,
    data: *mut u8,
) -> RuntimeResult<()> {
    let structure = function.cast::<hp2_abi::engine::generated::UStruct>();
    unsafe {
        crate::object_properties::init_typed_properties(
            data,
            (*structure).properties_size,
            std::ptr::null(),
            0,
            0,
            || (*structure).constructor_link.cast(),
            |property| (*property.cast::<hp2_abi::engine::generated::UProperty>()).offset,
            |property| {
                let property = property.cast::<hp2_abi::engine::generated::UProperty>();
                (*property).element_size.saturating_mul((*property).array_dim)
            },
            |property| {
                (*property.cast::<hp2_abi::engine::generated::UProperty>()).constructor_link_next.cast()
            },
            |property, destination, source| {
                access
                    .property_value(
                        crate::property_value::Hp2ValueOperation::ValueCopyComplete,
                        property.cast(),
                        destination,
                        source,
                        0,
                        None,
                    )
                    .map(|_| ())
            },
            RuntimeError::new,
        )
    }
}

/// Initializes only a function's parameter prefix, without touching its caller-independent locals.
/// Constructor-linked properties are validated in their original order, including locals.
///
/// # Safety
/// `function` is live and `data` holds at least its writable parameter-prefix bytes.
pub(crate) unsafe fn construct_function_parameters(
    function: *mut UFunction,
    data: *mut u8,
) -> RuntimeResult<()> {
    const CPF_PARM: u32 = 0x80;
    let structure = function.cast::<hp2_abi::engine::generated::UStruct>();
    let size = unsafe { (*structure).properties_size };
    let prefix = i32::from(unsafe { (*function).parms_size });
    if data.is_null() || size < 0 || prefix > size {
        return Err(RuntimeError::new("Invalid property initialization storage"));
    }
    // Null defaults initialize managed parameter headers to zero, just like
    // init_typed_properties; it performs no property copies in that case.
    unsafe {
        std::ptr::write_bytes(data, 0, prefix as usize);
    }
    let mut property =
        unsafe { (*structure).constructor_link.cast::<hp2_abi::engine::generated::UProperty>() };
    while !property.is_null() {
        let (offset, extent, flags) = unsafe {
            (
                (*property).offset,
                (*property).element_size.saturating_mul((*property).array_dim),
                (*property).property_flags,
            )
        };
        if offset < 0
            || extent < 0
            || offset.saturating_add(extent) > size
            || (flags & CPF_PARM != 0 && offset.saturating_add(extent) > prefix)
        {
            return Err(RuntimeError::new("Invalid reflected property offset"));
        }
        property = unsafe { (*property).constructor_link_next.cast() };
    }
    Ok(())
}

pub(crate) fn destroy_function_values(
    access: CoreAccess<'_>,
    function: *mut UFunction,
    locals: *mut u8,
    parameter_values: bool,
) -> RuntimeResult<()> {
    const CPF_PARM: u32 = 0x80;
    let structure = function.cast::<hp2_abi::engine::generated::UStruct>();
    let mut first_error = None;
    let mut property =
        unsafe { (*structure).constructor_link.cast::<hp2_abi::engine::generated::UProperty>() };
    while !property.is_null() {
        let flags = unsafe { (*property).property_flags };
        if (flags & CPF_PARM != 0) == parameter_values {
            let offset = unsafe { (*property).offset };
            let extent = unsafe { (*property).element_size.checked_mul((*property).array_dim) };
            let size = unsafe { (*structure).properties_size };
            let outcome = if offset < 0
                || extent
                    .is_none_or(|width| width < 0 || offset.checked_add(width).is_none_or(|end| end > size))
            {
                Err(RuntimeError::new("Invalid function value offset"))
            } else {
                unsafe {
                    access.property_value(
                        crate::property_value::Hp2ValueOperation::ValueDestroy,
                        property,
                        locals.add(offset as usize).cast(),
                        std::ptr::null_mut(),
                        0,
                        None,
                    )
                }
                .map(|_| ())
            };
            if let Err(error) = outcome
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        property = unsafe { (*property).constructor_link_next.cast() };
    }
    first_error.map_or(Ok(()), Err)
}

pub(crate) fn write_string(
    value: *mut hp2_abi::engine::generated::TArrayRaw,
    text: &[u32],
) -> RuntimeResult<()> {
    let arrays = array_allocator();
    let len = text.iter().position(|unit| *unit == 0).unwrap_or(text.len());
    let count = len.checked_add(1).ok_or_else(|| RuntimeError::new("Core VM string exceeds INT size"))?;
    let slots = unsafe { crate::vm_string::slots(value) };
    unsafe {
        crate::array_storage::set(
            slots,
            i32::try_from(count).map_err(|_| RuntimeError::new("Core VM string exceeds INT size"))?,
            std::mem::size_of::<crate::ansi::Tchar>() as i32,
            c"FString".as_ptr().cast(),
            arrays,
        )
    }
    .map_err(array_error)?;
    // Every caller supplies a separate UTF-32 snapshot, never a view of `value`.
    // TCHAR and u32 have the same four-byte representation on supported platforms.
    unsafe {
        let destination = slots.data.read_unaligned().cast::<u32>();
        destination.copy_from_nonoverlapping(text.as_ptr(), len);
        destination.add(len).write(0);
    }
    unsafe {
        crate::array_storage::shrink(
            slots,
            std::mem::size_of::<crate::ansi::Tchar>() as i32,
            c"FString".as_ptr().cast(),
            arrays,
        )
    }
    .map_err(array_error)
}
pub(crate) fn formatted_vm_number(
    format: impl FnOnce(&mut [std::mem::MaybeUninit<crate::ansi::Tchar>; 512]),
) -> Vec<u32> {
    let mut buffer = [std::mem::MaybeUninit::uninit(); 512];
    format(&mut buffer);
    let mut output = Vec::new();
    for slot in &buffer {
        // SAFETY: the canonical formatter always writes a terminated TCHAR string.
        let unit = unsafe { slot.assume_init() };
        if unit == 0 {
            break;
        }
        output.push(unit as u32);
    }
    output
}

pub(crate) fn formatted_vm_vector(value: hp2_abi::FVector) -> Vec<u32> {
    let mut output = formatted_vm_number(|buffer| crate::ansi::format_float(value.x, buffer));
    output.push(u32::from(b','));
    output.extend(formatted_vm_number(|buffer| crate::ansi::format_float(value.y, buffer)));
    output.push(u32::from(b','));
    output.extend(formatted_vm_number(|buffer| crate::ansi::format_float(value.z, buffer)));
    output
}

pub(crate) fn formatted_vm_rotator(value: crate::math::FRotator) -> Vec<u32> {
    let mut output = formatted_vm_number(|buffer| crate::ansi::format_int(value.pitch & 65535, buffer));
    output.push(u32::from(b','));
    output.extend(formatted_vm_number(|buffer| crate::ansi::format_int(value.yaw & 65535, buffer)));
    output.push(u32::from(b','));
    output.extend(formatted_vm_number(|buffer| crate::ansi::format_int(value.roll & 65535, buffer)));
    output
}

pub(super) fn self_name_text(access: CoreAccess<'_>, name: i32) -> String {
    access
        .name_text(name)
        .map(|units| {
            let mut text = String::new();
            for &unit in units.iter() {
                if unit == 0 {
                    break;
                }
                if let Some(unit) = char::from_u32(unit) {
                    text.push(unit);
                }
            }
            text
        })
        .unwrap_or_default()
}

#[cfg(any(test, feature = "script-reference"))]
pub(super) fn object_path_text<H: VmHost>(
    vm: &VmExecutor<'_, H>,
    object: *mut UObject,
) -> RuntimeResult<Vec<u32>> {
    crate::core_reflection::object_path_text_with(object, &|name| vm.host().name_text(name))
}
#[cfg(any(test, feature = "script-reference"))]
pub(super) fn convert_string<H: VmHost>(
    access: CoreAccess<'_>,
    vm: &VmExecutor<'_, H>,
    opcode: u32,
    frame: *mut hp2_abi::engine::generated::FFrame,
    result: *mut c_void,
) -> RuntimeResult<crate::vm_owner::StepControl> {
    let spec = core_native_catalog::by_opcode(opcode as i32).ok_or_else(|| {
        RuntimeError::new("Core string conversion has no catalog identity").with_context(&opcode.to_string())
    })?;
    let name = spec.token_name;
    let units =
        if name.starts_with("intUObjectexecStringTo") { evaluate_string(vm, frame)? } else { Vec::new() };
    let mut text: Vec<crate::ansi::Tchar> = units.iter().map(|&unit| unit as crate::ansi::Tchar).collect();
    text.push(0);
    let ansi = if name.starts_with("intUObjectexecStringTo") {
        Some(match unsafe { crate::ansi::published_services() } {
            Ok(services) => services,
            Err(_) => {
                // SAFETY: this direct Rust-only VM path runs serialized on the engine thread.
                unsafe {
                    crate::ansi::initialize_os_services();
                }
                unsafe { crate::ansi::published_services() }.map_err(|status| {
                    RuntimeError::new("Core ANSI conversion services are unavailable")
                        .with_context(&status.to_string())
                })?
            }
        })
    } else {
        None
    };
    let parse_ansi = || ansi.ok_or_else(|| RuntimeError::new("Missing Core ANSI conversion services"));
    match name {
        "intUObjectexecStringToInt" => {
            let value = unsafe { crate::vm_convert::parse_string_to_int(text.as_ptr(), parse_ansi()?) }
                .map_err(|status| {
                    RuntimeError::new("Core string-to-int conversion failed")
                        .with_context(&status.to_string())
                })?;
            unsafe {
                result.cast::<i32>().write(value);
            }
        }
        "intUObjectexecStringToByte" => {
            let value = unsafe { crate::vm_convert::parse_string_to_int(text.as_ptr(), parse_ansi()?) }
                .map_err(|status| {
                    RuntimeError::new("Core string-to-byte conversion failed")
                        .with_context(&status.to_string())
                })?;
            unsafe {
                result.cast::<u8>().write(value as u8);
            }
        }
        "intUObjectexecStringToFloat" => {
            let value = unsafe { crate::vm_convert::parse_string_to_float(text.as_ptr(), parse_ansi()?) }
                .map_err(|status| {
                    RuntimeError::new("Core string-to-float conversion failed")
                        .with_context(&status.to_string())
                })?;
            unsafe {
                result.cast::<f32>().write(value);
            }
        }
        "intUObjectexecStringToBool" => {
            let value = unsafe { crate::vm_convert::parse_string_to_bool(text.as_ptr(), parse_ansi()?) }
                .map_err(|status| {
                    RuntimeError::new("Core string-to-bool conversion failed")
                        .with_context(&status.to_string())
                })?;
            unsafe {
                result.cast::<i32>().write(value);
            }
        }
        "intUObjectexecStringToName" => {
            let value = access.find_name(&units)?;
            unsafe {
                result.cast::<i32>().write(value);
            }
        }
        "intUObjectexecNameToString" => {
            let mut value = 0_i32;
            unsafe {
                vm.step_constructed_argument(frame, &raw mut value)?;
            }
            let text = vm.host().name_text(value)?;
            write_string(result.cast(), &text)?;
        }
        "intUObjectexecByteToString" => {
            let mut value = 0_u8;
            unsafe {
                vm.step_constructed_argument(frame, &raw mut value)?;
            }
            let text = formatted_vm_number(|buffer| crate::ansi::format_int(i32::from(value), buffer));
            write_string(result.cast(), &text)?;
        }
        "intUObjectexecIntToString" => {
            let mut value = 0_i32;
            unsafe {
                vm.step_constructed_argument(frame, &raw mut value)?;
            }
            let text = formatted_vm_number(|buffer| crate::ansi::format_int(value, buffer));
            write_string(result.cast(), &text)?;
        }
        "intUObjectexecFloatToString" => {
            let mut value = 0_f32;
            unsafe {
                vm.step_constructed_argument(frame, &raw mut value)?;
            }
            let text = formatted_vm_number(|buffer| crate::ansi::format_float(value, buffer));
            write_string(result.cast(), &text)?;
        }
        "intUObjectexecBoolToString" => {
            let mut value = 0_u32;
            unsafe {
                vm.step_constructed_argument(frame, &raw mut value)?;
            }
            let text = unsafe {
                let source = if value != 0 {
                    (&raw const crate::vm_convert::G_TRUE).cast::<crate::ansi::Tchar>()
                } else {
                    (&raw const crate::vm_convert::G_FALSE).cast::<crate::ansi::Tchar>()
                };
                let mut output = Vec::new();
                for offset in 0..64 {
                    let unit = source.add(offset).read();
                    if unit == 0 {
                        break;
                    }
                    output.push(unit as u32);
                }
                output
            };
            write_string(result.cast(), &text)?;
        }
        "intUObjectexecVectorToString" => {
            let mut value = hp2_abi::FVector { x: 0.0, y: 0.0, z: 0.0 };
            unsafe {
                vm.step_constructed_argument(frame, &raw mut value)?;
            }
            write_string(result.cast(), &formatted_vm_vector(value))?;
        }
        "intUObjectexecRotatorToString" => {
            let mut value = crate::math::FRotator { pitch: 0, yaw: 0, roll: 0 };
            unsafe {
                vm.step_constructed_argument(frame, &raw mut value)?;
            }
            write_string(result.cast(), &formatted_vm_rotator(value))?;
        }
        "intUObjectexecVectorToRotator" => {
            let mut value = hp2_abi::FVector { x: 0.0, y: 0.0, z: 0.0 };
            unsafe {
                vm.step_constructed_argument(frame, &raw mut value)?;
            }
            unsafe {
                result.cast::<crate::math::FRotator>().write(crate::math::vector_rotation(value));
            }
        }
        "intUObjectexecRotatorToVector" => {
            let mut value = crate::math::FRotator { pitch: 0, yaw: 0, roll: 0 };
            unsafe {
                vm.step_constructed_argument(frame, &raw mut value)?;
            }
            unsafe {
                result
                    .cast::<hp2_abi::FVector>()
                    .write(crate::math::rotator_vector(value, crate::math::trig_table()));
            }
        }
        "intUObjectexecStringToVector" => {
            let value = unsafe { crate::vm_convert::parse_string_to_vector(text.as_ptr(), parse_ansi()?) }
                .map_err(|status| {
                    RuntimeError::new("Core string-to-vector conversion failed")
                        .with_context(&status.to_string())
                })?;
            unsafe {
                result.cast::<hp2_abi::FVector>().write(value);
            }
        }
        "intUObjectexecStringToRotator" => {
            let value = unsafe { crate::vm_convert::parse_string_to_rotator(text.as_ptr(), parse_ansi()?) }
                .map_err(|status| {
                RuntimeError::new("Core string-to-rotator conversion failed")
                    .with_context(&status.to_string())
            })?;
            unsafe {
                result.cast::<crate::math::FRotator>().write(value);
            }
        }
        "intUObjectexecObjectToString" => {
            let mut object = std::ptr::null_mut::<UObject>();
            unsafe {
                vm.step_constructed_argument(frame, &raw mut object)?;
            }
            let text = object_path_text(vm, object)?;
            write_string(result.cast(), &text)?;
        }
        _ => return Err(RuntimeError::new("Unsupported Core string conversion identity").with_context(name)),
    }
    vm.host().result_written(result);
    Ok(crate::vm_owner::StepControl::Continue)
}

pub(super) fn trace_path(access: CoreAccess<'_>, object: *mut UObject) -> RuntimeResult<Vec<u8>> {
    let mut text = crate::core_reflection::object_path_text_with(object, &|name| access.name_text(name))?;
    text.push(0);
    // SAFETY: the text is NUL-terminated and the returned ANSI ring slot is copied immediately.
    let ansi = unsafe { crate::ansi::to_ansi_string(text.as_ptr().cast()) };
    if ansi.is_null() {
        return Err(RuntimeError::new("Core RNG trace path conversion failed"));
    }
    // SAFETY: `to_ansi_string` returns a NUL-terminated static-ring string.
    Ok(unsafe { std::ffi::CStr::from_ptr(ansi.cast()) }.to_bytes().to_vec())
}
