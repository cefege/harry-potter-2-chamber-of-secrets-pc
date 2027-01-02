//! Config, localization, property-text and dynamic-load natives.

use super::{ARG0, ARG1, ARG2, RETURN};
use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::script_call::{CallValue, NativeCall};
use hp2_abi::engine::generated::{TArrayRaw, UClass, UObject, UProperty};

/// `SaveConfig()`.
pub(super) unsafe fn save_config(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    // SAFETY: the receiver is a live canonical object.
    unsafe { access.save_config(object, crate::object_config::CPF_CONFIG_FLAG, None) }
}

/// `StaticSaveConfig()`: saves the receiver class's default object.
pub(super) unsafe fn static_save_config(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    // SAFETY: the receiver is a live canonical object whose class has defaults.
    unsafe {
        let class = (*object).class.cast::<UClass>();
        let defaults = access.default_object(class)?;
        access.save_config(defaults, crate::object_config::CPF_CONFIG_FLAG, None)
    }
}

/// `Localize(Section, Key, Package)`.
pub(super) unsafe fn localize(
    access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let section = call.string(ARG0, 0)?;
    let key = call.string(ARG1, 0)?;
    let package = call.string(ARG2, 0)?;
    let localized = access.localize_text(&section, &key, Some(&package), None, false)?;
    call.set_string(RETURN, 0, &localized)
}

/// `GetLanguage()`.
pub(super) unsafe fn language(
    access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    call.set_string(RETURN, 0, &access.language_text()?)
}

/// Finds the receiver class's property named `name`, or null.
unsafe fn property_named(
    access: CoreAccess<'_>,
    object: *mut UObject,
    name: &[u32],
) -> RuntimeResult<(*mut UClass, *mut UProperty)> {
    let name = access.find_name(name)?;
    // SAFETY: the receiver is a live canonical object.
    let class = unsafe { (*object).class.cast::<UClass>() };
    let field_class = access.native_class("Property")?;
    // SAFETY: the class chain is live canonical metadata.
    let property = unsafe { access.find_field(class.cast(), name, field_class) }.cast::<UProperty>();
    Ok((class, property))
}

/// `GetPropertyText(PropName)`: an unknown property is the empty string.
pub(super) unsafe fn get_property_text(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let name = call.string(ARG0, 0)?;
    // SAFETY: as in `property_named`; the defaults and property belong to the receiver's class.
    unsafe {
        let (class, property) = property_named(access, object, &name)?;
        if property.is_null() {
            return call.set_string(RETURN, 0, &[]);
        }
        let defaults = access.default_object(class)?;
        let text = access.property_export_text(property, object, defaults, 0)?;
        call.set_string(RETURN, 0, &text)
    }
}

/// `SetPropertyText(PropName, PropValue)`: an unknown property is ignored.
pub(super) unsafe fn set_property_text(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let name = call.string(ARG0, 0)?;
    let value = call.string(ARG1, 0)?;
    // SAFETY: as in `get_property_text`.
    unsafe {
        let (class, property) = property_named(access, object, &name)?;
        if property.is_null() {
            return Ok(());
        }
        let defaults = access.default_object(class)?;
        access.property_import_text(property, object, &value, defaults, 0)?;
    }
    Ok(())
}

/// `DynamicLoadObject(ObjectName, ObjectClass, opt MayFail)`.
pub(super) unsafe fn dynamic_load_object(
    access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    const LOAD_NO_WARN: u32 = 0x0002;
    const LOAD_QUIET: u32 = 0x2000;
    let name = call.string(ARG0, 0)?;
    let class = call.object(ARG1, 0)?.cast::<UClass>();
    let may_fail = call.boolean(ARG2, 0)?;
    // MayFail controls quiet diagnostics, not the fatal LOAD_NoFail bit.
    let flags = LOAD_NO_WARN | if may_fail { LOAD_QUIET } else { 0 };
    // SAFETY: the class is a caller-supplied canonical class or null.
    let loaded = unsafe { access.static_load_object(class, std::ptr::null_mut(), &name, flags) }?;
    // SAFETY: the loaded object is a live canonical object or null.
    unsafe { call.set_object(RETURN, 0, loaded) }
}

/// `Commandlet.Main(Parms) -> Int`.
pub(super) unsafe fn commandlet_main(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let slot = call.value_address(CallValue::Argument(0), 0)?;
    if slot.field.kind != "Core.StrProperty" || slot.extent != size_of::<TArrayRaw>() {
        return Err(RuntimeError::new("native call value is not a String"));
    }
    // SAFETY: the bridge-owned FString copy is live for the call; the callee swaps it out and
    // back, so the owner's release sees the (possibly mutated) header.
    let returned = unsafe {
        crate::core_vm::commandlet_main_owned(access, object, &mut *slot.address.cast::<TArrayRaw>())?
    };
    call.set_int(RETURN, 0, returned)
}
