//! Native result layouts for skipped null-context expressions. Script operands
//! retain their package widths; no expression or callback is executed here.

use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::expression_archive::{self, ExpressionOps, Hp2ExprOperand};
use std::cell::Cell;
// Used only by the null-context result evaluation behind script-reference.
#[cfg(any(test, feature = "script-reference"))]
use crate::{core_class_specs::NativeRecordKind as Kind, expression_archive::token};
#[cfg(any(test, feature = "script-reference"))]
use hp2_abi::engine::generated::{
    FFrame, TArrayRaw, UArrayProperty, UClass, UClassProperty, UField, UFunction, UObject, UObjectProperty,
    UProperty, UStruct, UStructProperty,
};
#[cfg(any(test, feature = "script-reference"))]
use std::ptr;

#[derive(Clone, Copy)]
#[cfg(any(test, feature = "script-reference"))]
enum ValueType {
    Property(*mut UProperty, bool),
    Object { class: *mut UClass, represented_class: *mut UClass },
    Bytes(usize),
}

#[cfg(any(test, feature = "script-reference"))]
enum IndexedFunction {
    UnknownNative,
    MissingDeclaration,
    Found(*mut UFunction),
}

#[cfg(any(test, feature = "script-reference"))]
impl ValueType {
    fn extent(self) -> RuntimeResult<usize> {
        match self {
            Self::Property(property, false) => crate::script_runtime::property_extent(property),
            Self::Property(property, true) => usize::try_from(unsafe { (*property).element_size })
                .ok()
                .filter(|size| *size != 0)
                .ok_or_else(|| RuntimeError::new("Invalid context element extent")),
            Self::Object { .. } => Ok(std::mem::size_of::<*mut UObject>()),
            Self::Bytes(size) => Ok(size),
        }
    }

    fn receiver_class(self, access: CoreAccess<'_>, defaults: bool) -> RuntimeResult<*mut UClass> {
        let class = match self {
            Self::Property(property, _) => match unsafe { access.record_kind(property.cast())? } {
                Kind::ClassProperty if defaults => unsafe {
                    (*property.cast::<UClassProperty>()).meta_class.cast()
                },
                Kind::ClassProperty | Kind::ObjectProperty => unsafe {
                    (*property.cast::<UObjectProperty>()).property_class.cast()
                },
                _ => return Err(RuntimeError::new("Context receiver property is not object-valued")),
            },
            Self::Object { class, represented_class } => {
                if defaults {
                    represented_class
                } else {
                    class
                }
            }
            Self::Bytes(_) => {
                return Err(RuntimeError::new("Context receiver expression is not object-valued"));
            }
        };
        if class.is_null() {
            return Err(RuntimeError::new("Context receiver has no declared class"));
        }
        Ok(class)
    }
}

struct Types<'access, 'script> {
    #[cfg_attr(
        not(any(test, feature = "script-reference")),
        expect(
            dead_code,
            reason = "read only by the null-context result evaluation behind script-reference"
        )
    )]
    access: CoreAccess<'access>,
    script: &'script [u8],
    position: Cell<i32>,
}

impl Types<'_, '_> {
    fn operand(&self, offset: i32, width: usize) -> RuntimeResult<&[u8]> {
        let start =
            usize::try_from(offset).map_err(|_| RuntimeError::new("Negative context operand offset"))?;
        self.script
            .get(
                start
                    ..start
                        .checked_add(width)
                        .ok_or_else(|| RuntimeError::new("Context operand overflow"))?,
            )
            .ok_or_else(|| RuntimeError::new("Context operand outside script"))
    }

    fn byte(&self, offset: i32) -> RuntimeResult<u8> {
        Ok(self.operand(offset, 1)?[0])
    }
    fn index(&self, offset: i32) -> RuntimeResult<i32> {
        Ok(i32::from_ne_bytes(self.operand(offset, 4)?.try_into().expect("four-byte operand")))
    }

    #[cfg(any(test, feature = "script-reference"))]
    fn object(&self, offset: i32) -> RuntimeResult<*mut UObject> {
        let index = self.index(offset)?;
        if index == -1 {
            return Ok(ptr::null_mut());
        }
        let object = self.access.object_at(index);
        if object.is_null() {
            return Err(RuntimeError::new("Invalid context metadata index"));
        }
        Ok(object)
    }

    #[cfg(any(test, feature = "script-reference"))]
    fn property(&self, offset: i32) -> RuntimeResult<*mut UProperty> {
        let property = self.object(offset)?;
        if property.is_null()
            || !crate::script_binding::is_property(unsafe { self.access.record_kind(property)? })
        {
            return Err(RuntimeError::new("Context operand is not property metadata"));
        }
        Ok(property.cast())
    }

    fn skip(&self, offset: i32) -> RuntimeResult<i32> {
        let mut end = offset;
        self.position.set(offset);
        // SAFETY: this adapter bounds every operand and changes only the local
        // cursor; the shared runtime grammar never dispatches script or natives.
        unsafe {
            expression_archive::scan_runtime_with(&raw mut end, self)?;
        }
        Ok(end)
    }

    #[cfg(any(test, feature = "script-reference"))]
    fn function_result(&self, function: *mut UFunction) -> RuntimeResult<ValueType> {
        if function.is_null() || unsafe { self.access.record_kind(function.cast())? } != Kind::Function {
            return Err(RuntimeError::new("Context operand is not function metadata"));
        }
        // SAFETY: the canonical function's linked return property is live; no
        // callback occurs while reading its metadata.
        Ok(match unsafe { crate::script_runtime::return_property(function) } {
            Some(property) => ValueType::Property(property, false),
            None => ValueType::Bytes(0),
        })
    }

    #[cfg(any(test, feature = "script-reference"))]
    fn named_function(&self, scope: *mut UClass, name: i32) -> RuntimeResult<*mut UFunction> {
        let function_class = self.access.native_class("Function")?;
        // SAFETY: scope is canonical declared receiver metadata, not a fabricated
        // instance of the missing receiver. Inherited signatures use find_field.
        let function =
            unsafe { self.access.find_field(scope.cast(), name, function_class) }.cast::<UFunction>();
        if function.is_null() {
            return Err(RuntimeError::new("Missing context function metadata"));
        }
        Ok(function)
    }

    #[cfg(any(test, feature = "script-reference"))]
    fn indexed_function(&self, opcode: u16) -> RuntimeResult<*mut UFunction> {
        match self.find_indexed_function(opcode)? {
            IndexedFunction::Found(function) => Ok(function),
            IndexedFunction::UnknownNative => {
                Err(RuntimeError::new("Missing indexed context native identity"))
            }
            IndexedFunction::MissingDeclaration => {
                Err(RuntimeError::new("Missing indexed context return metadata"))
            }
        }
    }

    #[cfg(any(test, feature = "script-reference"))]
    fn find_indexed_function(&self, opcode: u16) -> RuntimeResult<IndexedFunction> {
        let class_name = if let Some(spec) = crate::core_native_catalog::by_opcode(i32::from(opcode)) {
            spec.token_name
                .strip_prefix("intU")
                .and_then(|name| name.split_once("exec"))
                .map(|(class, _)| class)
                .ok_or_else(|| RuntimeError::new("Malformed Core native identity"))?
        } else if let Some(class_name) = self.access.external_native_class_name(opcode) {
            class_name
        } else {
            return Ok(IndexedFunction::UnknownNative);
        };
        let mut class = self.access.native_class(class_name)?;
        // Numeric intrinsics bind by index, not compiler-dependent operator
        // spelling. Restrict the walk to the canonical catalog's class chain.
        while !class.is_null() {
            let mut field = unsafe { (*class.cast::<UStruct>()).children.cast::<UField>() };
            while !field.is_null() {
                if unsafe { self.access.record_kind(field.cast())? } == Kind::Function
                    && unsafe { (*field.cast::<UFunction>()).i_native } == opcode
                {
                    return Ok(IndexedFunction::Found(field.cast()));
                }
                field = unsafe { (*field).next.cast() };
            }
            class = unsafe { (*class.cast::<UField>()).super_field.cast() };
        }
        Ok(IndexedFunction::MissingDeclaration)
    }

    #[cfg(any(test, feature = "script-reference"))]
    fn object_type(&self, object: *mut UObject) -> RuntimeResult<ValueType> {
        if object.is_null() {
            return Ok(ValueType::Object {
                class: self.access.native_class("Object")?,
                represented_class: ptr::null_mut(),
            });
        }
        Ok(ValueType::Object {
            class: unsafe { (*object).class.cast() },
            represented_class: if unsafe { self.access.record_kind(object)? } == Kind::Class {
                object.cast()
            } else {
                ptr::null_mut()
            },
        })
    }

    #[cfg(any(test, feature = "script-reference"))]
    fn value_type(&self, offset: i32, scope: *mut UClass) -> RuntimeResult<ValueType> {
        use token::*;
        let opcode = self.byte(offset)?;
        let operand = offset + 1;
        Ok(match opcode {
            LOCAL_VARIABLE | INSTANCE_VARIABLE | DEFAULT_VARIABLE | NATIVE_PARM | STRUCT_MEMBER => {
                ValueType::Property(self.property(operand)?, false)
            }
            BOOL_VARIABLE | INT_CONST | FLOAT_CONST | NAME_CONST | INT_ZERO | INT_ONE | TRUE | FALSE
            | INT_CONST_BYTE | DYN_ARRAY_COUNT | STRUCT_CMP_EQ | STRUCT_CMP_NE => ValueType::Bytes(4),
            BYTE_CONST => ValueType::Bytes(1),
            ROTATION_CONST | VECTOR_CONST => ValueType::Bytes(12),
            STRING_CONST | UNICODE_STRING_CONST => ValueType::Bytes(std::mem::size_of::<TArrayRaw>()),
            NO_OBJECT => self.object_type(ptr::null_mut())?,
            OBJECT_CONST => self.object_type(self.object(operand)?)?,
            SELF => ValueType::Object { class: scope, represented_class: ptr::null_mut() },
            DYNAMIC_CAST | META_CAST => {
                let class = self.object(operand)?;
                if class.is_null() || unsafe { self.access.record_kind(class)? } != Kind::Class {
                    return Err(RuntimeError::new("Invalid context cast class"));
                }
                if opcode == META_CAST {
                    ValueType::Object {
                        class: self.access.native_class("Class")?,
                        represented_class: class.cast(),
                    }
                } else {
                    ValueType::Object { class: class.cast(), represented_class: ptr::null_mut() }
                }
            }
            FINAL_FUNCTION => self.function_result(self.object(operand)?.cast())?,
            VIRTUAL_FUNCTION | GLOBAL_FUNCTION => {
                self.function_result(self.named_function(scope, self.index(operand)?)?)?
            }
            CONTEXT | CLASS_CONTEXT => {
                let receiver = self.value_type(operand, scope)?;
                let header = self.skip(operand)?;
                self.operand(header, 3)?;
                self.value_type(header + 3, receiver.receiver_class(self.access, opcode == CLASS_CONTEXT)?)?
            }
            ARRAY_ELEMENT | DYN_ARRAY_ELEMENT => {
                let array = self.value_type(self.skip(operand)?, scope)?;
                let ValueType::Property(mut property, _) = array else {
                    return Err(RuntimeError::new("Context array expression has no property"));
                };
                if opcode == DYN_ARRAY_ELEMENT {
                    if unsafe { self.access.record_kind(property.cast())? } != Kind::ArrayProperty {
                        return Err(RuntimeError::new("Context array operand has no inner property"));
                    }
                    property = unsafe { (*property.cast::<UArrayProperty>()).inner.cast() };
                    if property.is_null() {
                        return Err(RuntimeError::new("Context array inner property is null"));
                    }
                }
                ValueType::Property(property, true)
            }
            SKIP => self.value_type(operand + 2, scope)?,
            NEW => {
                let mut class_operand = operand;
                for _ in 0..3 {
                    class_operand = self.skip(class_operand)?;
                }
                ValueType::Object {
                    class: self.value_type(class_operand, scope)?.receiver_class(self.access, true)?,
                    represented_class: ptr::null_mut(),
                }
            }
            NOTHING | END_FUNCTION_PARMS | EAT_STRING => ValueType::Bytes(0),
            code if (MIN_CONVERSION..MAX_CONVERSION).contains(&code) => {
                let name = crate::core_native_catalog::by_opcode(i32::from(code))
                    .ok_or_else(|| RuntimeError::new("Missing context conversion identity"))?
                    .token_name;
                let target = name
                    .rsplit_once("To")
                    .map(|(_, target)| target)
                    .ok_or_else(|| RuntimeError::new("Malformed context conversion identity"))?;
                ValueType::Bytes(match target {
                    "Byte" => 1,
                    "Int" | "Bool" | "Float" | "Name" => 4,
                    "Vector" | "Rotator" => 12,
                    "String" => std::mem::size_of::<TArrayRaw>(),
                    _ => return Err(RuntimeError::new("Invalid context conversion result")),
                })
            }
            code if code >= EXTENDED_NATIVE => {
                let index = if code < FIRST_NATIVE {
                    (u16::from(code - EXTENDED_NATIVE) << 8) | u16::from(self.byte(operand)?)
                } else {
                    u16::from(code)
                };
                self.function_result(self.indexed_function(index)?)?
            }
            _ => return Err(RuntimeError::new("Invalid value expression in null context")),
        })
    }
}

impl ExpressionOps for Types<'_, '_> {
    type Error = RuntimeError;
    unsafe fn transfer(&self, code: *mut i32, kind: Hp2ExprOperand) -> RuntimeResult<bool> {
        use Hp2ExprOperand::*;
        let offset = unsafe { code.read() };
        let width = match kind {
            ExprByte => 1,
            ExprWord => 2,
            _ => 4,
        };
        self.operand(offset, width)?;
        let none = kind == ExprName && self.index(offset)? == 0;
        let next = offset + width as i32;
        unsafe {
            code.write(next);
        }
        self.position.set(next);
        Ok(none)
    }
    unsafe fn read_script(&self, offset: i32, width: i32) -> RuntimeResult<u32> {
        Ok(match width {
            1 => u32::from(self.byte(offset)?),
            2 => u32::from(u16::from_ne_bytes(self.operand(offset, 2)?.try_into().expect("word operand"))),
            4 => self.index(offset)? as u32,
            _ => return Err(RuntimeError::new("Invalid context scan operand width")),
        })
    }
    fn version(&self) -> i32 {
        i32::MAX
    }
    fn tell(&self) -> RuntimeResult<i32> {
        Ok(self.position.get())
    }
    fn seek(&self, position: i32) -> RuntimeResult<()> {
        self.position.set(position);
        Ok(())
    }
    fn teleporter(&self) -> RuntimeResult<bool> {
        Ok(false)
    }
    fn scope<F: FnMut() -> RuntimeResult<u8>>(&self, mut body: F) -> RuntimeResult<u8> {
        body()
    }
    fn debug_lookahead<F: FnOnce() -> RuntimeResult<i32>>(&self, body: F) -> RuntimeResult<i32> {
        if self.position.get() as usize == self.script.len() { Ok(-1) } else { body() }
    }
    fn check_alignment(&self, code: i32) -> RuntimeResult<()> {
        if code & 3 == 0 { Ok(()) } else { Err(RuntimeError::new("Unaligned context label table")) }
    }
    fn bad_token(&self, _: u8) -> RuntimeResult<()> {
        Err(RuntimeError::new("Invalid context expression token"))
    }
}

pub(super) fn expression_end(access: CoreAccess<'_>, script: &[u8], offset: i32) -> RuntimeResult<i32> {
    Types { access, script, position: Cell::new(offset) }.skip(offset)
}

/// Resolves a member expression's complete aggregate before evaluating it.
///
/// # Safety
/// The receiver and declaring struct are live canonical metadata and `script`
/// is the active frame's retained script.
#[cfg(any(test, feature = "script-reference"))]
pub(super) unsafe fn member_parent(
    access: CoreAccess<'_>,
    script: &[u8],
    offset: i32,
    receiver: *mut UObject,
    declaring: *mut UStruct,
) -> RuntimeResult<*mut UStruct> {
    let types = Types { access, script, position: Cell::new(offset) };
    // SAFETY: the caller supplies the live receiver and declaring metadata.
    let class = unsafe { (*receiver).class.cast::<UClass>() };
    let parent = types.value_type(offset, class)?;
    match parent {
        ValueType::Property(property, single)
            if unsafe { access.record_kind(property.cast())? } == Kind::StructProperty
                && (single || unsafe { (*property).array_dim } == 1) =>
        {
            // SAFETY: the reflected property's type and inheritance chain are canonical.
            let structure = unsafe { (*property.cast::<UStructProperty>()).r#struct.cast::<UStruct>() };
            if unsafe { crate::object_model::is_child_of(structure.cast(), declaring.cast()) }
                && usize::try_from(unsafe { (*structure).properties_size }).ok() == Some(parent.extent()?)
            {
                Ok(structure)
            } else {
                Err(RuntimeError::new("Struct member parent has an incompatible reflected layout"))
            }
        }
        // Literal and conversion expressions report their exact byte extent,
        // but not a reflected property. They cannot carry a derived tail.
        ValueType::Bytes(size)
            if size != 0 && usize::try_from(unsafe { (*declaring).properties_size }).ok() == Some(size) =>
        {
            Ok(declaring)
        }
        _ => Err(RuntimeError::new("Struct member parent is not a compatible aggregate")),
    }
}

/// # Safety
/// The canonical frame/script and receiver remain live throughout this pure
/// metadata query. No callback or expression execution occurs under its borrows.
#[cfg(any(test, feature = "script-reference"))]
pub(super) unsafe fn result_size(
    access: CoreAccess<'_>,
    frame: *mut FFrame,
    object: *mut UObject,
    receiver_code: *mut u8,
    result_code: *mut u8,
    class_context: bool,
) -> RuntimeResult<usize> {
    // SAFETY: the caller supplies its active canonical frame and script.
    let script = unsafe { ptr::addr_of!((*(*frame).node.cast::<UStruct>()).script).read_unaligned() };
    if script.data.is_null() || script.num < 0 {
        return Err(RuntimeError::new("Missing context script storage"));
    }
    let bytes = unsafe { std::slice::from_raw_parts(script.data.cast::<u8>(), script.num as usize) };
    let offset = |code: *mut u8| -> RuntimeResult<i32> {
        let offset = (code as usize)
            .checked_sub(script.data as usize)
            .filter(|offset| *offset < bytes.len())
            .ok_or_else(|| RuntimeError::new("Context cursor outside script"))?;
        i32::try_from(offset).map_err(|_| RuntimeError::new("Context script offset exceeds INT"))
    };
    let types = Types { access, script: bytes, position: Cell::new(0) };
    let expression = offset(result_code)?;
    let mut scope =
        if object.is_null() { ptr::null_mut() } else { unsafe { (*object).class.cast::<UClass>() } };
    // Property, exact and indexed calls carry their own result metadata. Only
    // expressions with receiver-relative lookup need the skipped receiver type.
    if matches!(
        types.byte(expression)?,
        token::VIRTUAL_FUNCTION
            | token::GLOBAL_FUNCTION
            | token::CONTEXT
            | token::CLASS_CONTEXT
            | token::ARRAY_ELEMENT
            | token::DYN_ARRAY_ELEMENT
    ) {
        scope = types.value_type(offset(receiver_code)?, scope)?.receiver_class(access, class_context)?;
    }
    types.value_type(expression, scope)?.extent()
}

/// # Safety
/// The frame and skipped expression belong to live canonical script storage.
/// This examines indexed-call metadata only; it never evaluates skipped arguments.
#[cfg(any(test, feature = "script-reference"))]
pub(super) unsafe fn skip_null_iterator(
    access: CoreAccess<'_>,
    frame: *mut FFrame,
    result_code: *mut u8,
) -> RuntimeResult<()> {
    const FUNC_ITERATOR: u32 = 0x4;
    let script = unsafe { ptr::addr_of!((*(*frame).node.cast::<UStruct>()).script).read_unaligned() };
    if script.data.is_null() || script.num < 0 {
        return Err(RuntimeError::new("Missing context script storage"));
    }
    let bytes = unsafe { std::slice::from_raw_parts(script.data.cast::<u8>(), script.num as usize) };
    let offset = |code: *mut u8| -> RuntimeResult<i32> {
        let offset = (code as usize)
            .checked_sub(script.data as usize)
            .filter(|offset| *offset < bytes.len())
            .ok_or_else(|| RuntimeError::new("Context cursor outside script"))?;
        i32::try_from(offset).map_err(|_| RuntimeError::new("Context script offset exceeds INT"))
    };
    let types = Types { access, script: bytes, position: Cell::new(0) };
    let expression = offset(result_code)?;
    let opcode = types.byte(expression)?;
    if opcode < token::EXTENDED_NATIVE {
        return Ok(());
    }
    let index = if opcode < token::FIRST_NATIVE {
        (u16::from(opcode - token::EXTENDED_NATIVE) << 8) | u16::from(types.byte(expression + 1)?)
    } else {
        u16::from(opcode)
    };
    let IndexedFunction::Found(function) = types.find_indexed_function(index)? else {
        return Ok(());
    };
    // SAFETY: the lookup walks live canonical function declarations.
    if unsafe { (*function).function_flags } & FUNC_ITERATOR == 0 {
        return Ok(());
    }
    let cursor = offset(unsafe { (*frame).code })?;
    let end_word: [u8; 2] = types.operand(cursor, 2)?.try_into().expect("two-byte iterator end");
    let end = i32::from(u16::from_ne_bytes(end_word));
    if end < cursor + 2 || types.byte(end)? != 0x30 {
        return Err(RuntimeError::new("Null-context iterator end does not name IteratorPop"));
    }
    // SAFETY: the checked IteratorPop is in live canonical script storage;
    // its successor may be the valid one-past-end cursor.
    unsafe {
        let pop = script.data.cast::<u8>().add(end as usize);
        let after = pop.add(1);
        (*frame).code = after;
        access.publish_interpreted_state_cursor(frame);
        crate::vm_owner::observe_frame_statement(frame, pop, Some(after));
    }
    Ok(())
}
