//! Scoped ownership for discarded interpreted expression results.
use crate::{
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    core_class_specs::NativeRecordKind,
    property_value::Hp2ValueOperation,
    script_call::CallStorage,
    script_runtime::ScriptRootRegion,
};
use hp2_abi::engine::generated::{
    TArrayRaw, UArrayProperty, UFixedArrayProperty, UObject, UProperty, UStruct, UStructProperty,
};
use std::{
    alloc::{self, Layout},
    ffi::c_void,
    ptr,
};

struct Storage<'a> {
    access: CoreAccess<'a>,
    property: *mut UProperty,
    address: *mut u8,
    element: bool,
    allocation: Option<Layout>,
    live: bool,
}

impl Storage<'_> {
    fn destroy(&mut self) -> RuntimeResult<()> {
        if !self.live {
            return Ok(());
        }
        self.live = false;
        unsafe { destroy_property(self.access, self.property, self.address, self.element) }
    }
}

impl Drop for Storage<'_> {
    fn drop(&mut self) {
        // Unwinding still releases the value and allocation; ordinary exits report teardown errors.
        let _ = self.destroy();
        if let Some(layout) = self.allocation {
            unsafe {
                alloc::dealloc(self.address, layout);
            }
        }
    }
}

unsafe fn destroy_property(
    access: CoreAccess<'_>,
    property: *mut UProperty,
    address: *mut u8,
    element: bool,
) -> RuntimeResult<()> {
    let kind = unsafe { access.record_kind(property.cast())? };
    let size = usize::try_from(unsafe { (*property).element_size })
        .map_err(|_| RuntimeError::new("invalid discarded property size"))?;
    let count = if element {
        1
    } else {
        usize::try_from(unsafe { (*property).array_dim })
            .map_err(|_| RuntimeError::new("invalid discarded property count"))?
    };
    let mut first = Ok(());
    if kind == NativeRecordKind::StructProperty {
        let structure = unsafe { (*property.cast::<UStructProperty>()).r#struct.cast::<UStruct>() };
        let mut field = unsafe { (*structure).constructor_link.cast::<UProperty>() };
        while !field.is_null() {
            let offset = unsafe { (*field).offset };
            let next = unsafe { (*field).constructor_link_next.cast::<UProperty>() };
            for index in 0..count {
                let result = if offset < 0 {
                    Err(RuntimeError::new("negative discarded struct field offset"))
                } else {
                    unsafe {
                        destroy_property(access, field, address.add(index * size + offset as usize), false)
                    }
                };
                first = combine(first, result);
            }
            field = next;
        }
        return first;
    }
    for index in 0..count {
        let value = unsafe { address.add(index * size) };
        let outcome = match kind {
            NativeRecordKind::StringProperty => {
                crate::core_vm::release_string(access, value.cast::<TArrayRaw>())
            }
            NativeRecordKind::ArrayProperty => {
                let inner = unsafe { (*property.cast::<UArrayProperty>()).inner.cast::<UProperty>() };
                let array = value.cast::<TArrayRaw>();
                let mut result = Ok(());
                if unsafe { (*inner).property_flags } & 0x0040_0000 != 0 {
                    let count = unsafe { (*array).num }.max(0) as usize;
                    let data = unsafe { ptr::addr_of!((*array).data).read_unaligned().cast::<u8>() };
                    match usize::try_from(unsafe { (*inner).element_size }) {
                        Ok(size) if size > 0 => {
                            for item in 0..count {
                                result = combine(result, unsafe {
                                    destroy_property(access, inner, data.add(item * size), false)
                                });
                            }
                        }
                        _ if count != 0 => {
                            result = Err(RuntimeError::new("invalid discarded array element size"))
                        }
                        _ => {}
                    }
                }
                let slots = unsafe { crate::vm_string::slots(array) };
                let release =
                    unsafe { crate::array_storage::release(slots, crate::array_storage::system_allocator()) }
                        .map_err(|status| {
                            RuntimeError::new("Core VM array operation failed")
                                .with_context(&status.to_string())
                        });
                combine(result, release)
            }
            NativeRecordKind::FixedArrayProperty => {
                let fixed = property.cast::<UFixedArrayProperty>();
                let inner = unsafe { (*fixed).inner.cast::<UProperty>() };
                let inner_size = usize::try_from(unsafe { (*inner).element_size })
                    .map_err(|_| RuntimeError::new("invalid discarded fixed-array element size"))?;
                let inner_count = usize::try_from(unsafe { (*fixed).count })
                    .map_err(|_| RuntimeError::new("invalid discarded fixed-array count"))?;
                let mut result = Ok(());
                for item in 0..inner_count {
                    result = combine(result, unsafe {
                        destroy_property(access, inner, value.add(item * inner_size), false)
                    });
                }
                result
            }
            _ => unsafe {
                access
                    .property_value(
                        Hp2ValueOperation::ValueDestroy,
                        property,
                        value.cast(),
                        ptr::null_mut(),
                        0,
                        None,
                    )
                    .map(|_| ())
            },
        };
        first = combine(first, outcome);
    }
    first
}

fn combine<T>(outcome: RuntimeResult<T>, cleanup: RuntimeResult<()>) -> RuntimeResult<T> {
    match (outcome, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Ok(_), Err(error)) | (Err(error), Ok(())) => Err(error),
        (Err(mut first), Err(later)) => {
            first = first.with_utf32_context(later.diagnostic().to_vec());
            for context in later.context() {
                first = first.with_utf32_context(context.clone());
            }
            Err(first)
        }
    }
}

/// Runs a writer against an initialized reflected destination, rooted until destruction.
pub(crate) unsafe fn with_property<R>(
    access: CoreAccess<'_>,
    property: *mut UProperty,
    element: bool,
    run: impl FnOnce(*mut c_void) -> RuntimeResult<R>,
) -> RuntimeResult<R> {
    let extent = if element {
        usize::try_from(unsafe { (*property).element_size })
            .ok()
            .filter(|size| *size != 0)
            .ok_or_else(|| RuntimeError::new("invalid discarded property element extent"))?
    } else {
        crate::script_runtime::property_extent(property)?
    };
    let mut inline = 0u128;
    let (address, allocation) = if extent <= std::mem::size_of::<u128>() {
        ((&raw mut inline).cast::<u8>(), None)
    } else {
        let layout = Layout::from_size_align(extent, 16)
            .map_err(|_| RuntimeError::new("invalid discarded property layout"))?;
        let address = unsafe { alloc::alloc_zeroed(layout) };
        if address.is_null() {
            return Err(RuntimeError::new("unable to allocate discarded property"));
        }
        (address, Some(layout))
    };
    let owner = Storage { access, property, address, element, allocation, live: true };
    let mut property_root = property.cast::<UObject>();
    let storage = CallStorage { address, len: extent };
    let value_root = if element {
        ScriptRootRegion::PropertyElement { property, storage }
    } else {
        ScriptRootRegion::Property { property, storage }
    };
    let roots = [ScriptRootRegion::Object { slot: &mut property_root }, value_root];
    unsafe {
        access.with_script_roots(&roots, || {
            let mut owner = owner;
            let outcome = access.with_initialized_lvalue(address.cast(), extent, || run(address.cast()));
            combine(outcome, owner.destroy())
        })
    }
}

/// String-producing opcode constants/conversions have no reflected property.
pub(crate) fn with_string<R>(
    access: CoreAccess<'_>,
    run: impl FnOnce(*mut c_void) -> RuntimeResult<R>,
) -> RuntimeResult<R> {
    struct StringOwner<'a> {
        access: CoreAccess<'a>,
        value: TArrayRaw,
        live: bool,
    }
    impl Drop for StringOwner<'_> {
        fn drop(&mut self) {
            if self.live {
                let _ = crate::core_vm::release_string(self.access, &raw mut self.value);
            }
        }
    }
    let mut owner =
        StringOwner { access, value: TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 }, live: true };
    let address = (&raw mut owner.value).cast();
    let outcome = access.with_initialized_lvalue(address, std::mem::size_of::<TArrayRaw>(), || run(address));
    owner.live = false;
    combine(outcome, crate::core_vm::release_string(access, &raw mut owner.value))
}

/// Owns the result promised by a raw native's immutable registration.
pub(crate) unsafe fn with_native<R>(
    access: CoreAccess<'_>,
    kind: crate::canonical_vm_native::VmNativeResult,
    run: impl FnOnce(*mut c_void) -> RuntimeResult<R>,
) -> RuntimeResult<R> {
    use crate::canonical_vm_native::VmNativeResult;
    if matches!(kind, VmNativeResult::Void) {
        return run(ptr::null_mut());
    }
    if matches!(kind, VmNativeResult::String) {
        return with_string(access, run);
    }
    if let VmNativeResult::Plain { size, align } = kind {
        macro_rules! inline_plain {
            ($value:expr) => {{
                let mut value = $value;
                let address = (&raw mut value).cast::<c_void>();
                return access.with_initialized_lvalue(address, size, || run(address));
            }};
        }
        match (size, align) {
            (1, 1) => inline_plain!(0u8),
            (4, 1 | 2 | 4) => inline_plain!(0u32),
            (8, 1 | 2 | 4 | 8) => inline_plain!(0u64),
            (12, 1 | 2 | 4) => inline_plain!([0u32; 3]),
            _ => {}
        }
    }
    let layout = kind.layout()?.expect("non-void native result has a layout");
    let mut inline = 0u128;
    let allocation =
        if layout.size() <= std::mem::size_of::<u128>() && layout.align() <= std::mem::align_of::<u128>() {
            None
        } else {
            Some(layout)
        };
    let address = if let Some(layout) = allocation {
        let address = unsafe { alloc::alloc_zeroed(layout) };
        if address.is_null() {
            return Err(RuntimeError::new("unable to allocate discarded native result"));
        }
        address
    } else {
        (&raw mut inline).cast::<u8>()
    };
    struct NativeStorage<'a> {
        access: CoreAccess<'a>,
        address: *mut u8,
        allocation: Option<Layout>,
        destroy: Option<for<'b> unsafe fn(CoreAccess<'b>, *mut c_void) -> RuntimeResult<()>>,
    }
    impl NativeStorage<'_> {
        fn destroy(&mut self) -> RuntimeResult<()> {
            match self.destroy.take() {
                Some(destroy) => unsafe { destroy(self.access, self.address.cast()) },
                None => Ok(()),
            }
        }
    }
    impl Drop for NativeStorage<'_> {
        fn drop(&mut self) {
            let _ = self.destroy();
            if let Some(layout) = self.allocation {
                unsafe {
                    alloc::dealloc(self.address, layout);
                }
            }
        }
    }
    let owner = NativeStorage {
        access,
        address,
        allocation,
        destroy: match kind {
            VmNativeResult::Managed { destroy, .. } => Some(destroy),
            _ => None,
        },
    };
    let root = match kind {
        VmNativeResult::Object => Some(ScriptRootRegion::Object { slot: address.cast() }),
        VmNativeResult::Managed { visit, .. } => {
            Some(ScriptRootRegion::NativeManaged { address: address.cast(), visit })
        }
        _ => None,
    };
    let roots = root.as_slice();
    unsafe {
        access.with_script_roots(roots, || {
            let mut owner = owner;
            let outcome =
                access.with_initialized_lvalue(address.cast(), layout.size(), || run(address.cast()));
            combine(outcome, owner.destroy())
        })
    }
}
