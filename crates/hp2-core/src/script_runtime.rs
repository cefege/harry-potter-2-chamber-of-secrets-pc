//! Synchronous compiled calls and pinned, property-aware call roots.

use crate::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use crate::fast_hash::FastMap;
use crate::object_archive::ObjectArchive;
use crate::object_owner::OwnedFunctionRecord;
use crate::property_value::Hp2ValueOperation;
use crate::script_binding::{
    self, CachedScriptBinding, CompiledBody, ScriptBindingDescriptor, ScriptBindingRegistry,
    ValidatedScriptBinding,
};
use crate::script_call::{CallOrigin, CallStorage, NativeCall};
use hp2_abi::engine::generated::{UField, UFunction, UObject, UProperty, UStruct};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::mem::MaybeUninit;
use std::ptr;

const CPF_SKIP_PARM: u32 = 0x2000;

const CPF_PARM: u32 = 0x80;
const CPF_RETURN_PARM: u32 = 0x400;
static ALL_PRESENT: [bool; u8::MAX as usize] = [true; u8::MAX as usize];

/// Catalog epoch, package SHA-256 and root name last verified for a linker.
type CheckedPackageProfile = (u64, [u8; 32], i32);

#[derive(Default)]
pub(crate) struct ScriptRuntime {
    registry: RefCell<ScriptBindingRegistry>,
    state_registry: RefCell<crate::script_state_binding::StateBindingRegistry>,
    pub(crate) replication: RefCell<crate::replication_binding::ReplicationRuntime>,
    pub(crate) frame_free: crate::frame_free_native::FrameFreeRegistry,
    catalog_epoch: Cell<u64>,
    profiles: RefCell<FastMap<usize, CheckedPackageProfile>>,
    roots: Cell<*const RootFrame>,
    /// The lvalue slots of the innermost executing compiled body, for the compiled
    /// body's `Frame` and for the interpreted or compiled callees it calls.
    lvalues: Cell<*const crate::vm_variable::EngineLvalueStorage>,
    pub(crate) interpreted_statement: Cell<*const crate::core_vm::InterpretedStateStatement>,
    initialized_lvalues: Cell<*const InitializedLvalue>,
}

impl ScriptRuntime {
    /// The slots of the innermost executing compiled body; null when none executes.
    pub(crate) fn published_lvalues(&self) -> *const crate::vm_variable::EngineLvalueStorage {
        self.lvalues.get()
    }

    /// State statements inherit the active call chain, or own fresh slots at a root step.
    pub(crate) fn with_state_lvalues<T>(&self, body: impl FnOnce() -> RuntimeResult<T>) -> RuntimeResult<T> {
        if !self.lvalues.get().is_null() {
            return body();
        }
        let own = crate::vm_variable::EngineLvalueStorage::new();
        let _slots = LvalueGuard { runtime: self, previous: self.lvalues.replace(&own) };
        body()
    }
}

/// Restores the published slots when a compiled call leaves, by return, error or unwind.
struct LvalueGuard<'a> {
    runtime: &'a ScriptRuntime,
    previous: *const crate::vm_variable::EngineLvalueStorage,
}
impl Drop for LvalueGuard<'_> {
    fn drop(&mut self) {
        self.runtime.lvalues.set(self.previous);
    }
}

struct InitializedLvalue {
    address: *mut c_void,
    extent: usize,
    previous: *const InitializedLvalue,
}

#[cfg(any(test, feature = "script-reference"))]
struct InitializedLvalueGuard<'a> {
    runtime: &'a ScriptRuntime,
    previous: *const InitializedLvalue,
}

#[cfg(any(test, feature = "script-reference"))]
impl Drop for InitializedLvalueGuard<'_> {
    fn drop(&mut self) {
        self.runtime.initialized_lvalues.set(self.previous);
    }
}

/// Additional initialized storage retained across synchronous collecting callbacks.
#[derive(Clone, Copy)]
pub enum ScriptRootRegion {
    Object {
        slot: *mut *mut UObject,
    },
    Property {
        property: *mut UProperty,
        storage: CallStorage,
    },
    PropertyElement {
        property: *mut UProperty,
        storage: CallStorage,
    },
    NativeManaged {
        address: *mut c_void,
        visit: for<'a> unsafe fn(CoreAccess<'a>, *mut c_void, &ObjectArchive<'_>) -> RuntimeResult<()>,
    },
    SuspendedStatePayload {
        slot: *mut Option<Box<dyn crate::script_state::SuspendedStatePayload>>,
    },
}

struct FunctionStorage {
    function: *mut UFunction,
    storage: CallStorage,
    result: Option<CallStorage>,
    result_initialized: Cell<bool>,
    arguments_only: bool,
    initialized: Cell<bool>,
    suspensions: Cell<u32>,
    borrowed_from: Cell<*mut u8>,
}

impl FunctionStorage {
    fn new(
        function: *mut UFunction,
        storage: CallStorage,
        result: Option<CallStorage>,
        arguments_only: bool,
        initialized: bool,
    ) -> Self {
        Self {
            function,
            storage,
            result,
            arguments_only,
            initialized: Cell::new(initialized),
            suspensions: Cell::new(0),
            borrowed_from: Cell::new(ptr::null_mut()),
            result_initialized: Cell::new(true),
        }
    }

    fn result_ready(&self) -> bool {
        self.result_initialized.get()
    }

    fn publish_result(&self) {
        self.result_initialized.set(true);
    }
}

struct RootFrame {
    previous: *const RootFrame,
    object: Cell<*mut UObject>,
    function: Cell<*mut UObject>,
    storage: *const FunctionStorage,
    regions: *const ScriptRootRegion,
    region_count: usize,
}

struct RootGuard<'a> {
    runtime: &'a ScriptRuntime,
    previous: *const RootFrame,
}
impl Drop for RootGuard<'_> {
    fn drop(&mut self) {
        self.runtime.roots.set(self.previous);
    }
}

struct BorrowGuard<'a, 'owner> {
    access: CoreAccess<'owner>,
    storage: &'a FunctionStorage,
}
impl Drop for BorrowGuard<'_, '_> {
    fn drop(&mut self) {
        let source = self.storage.borrowed_from.get();
        if !source.is_null() {
            self.access.adjust_argument_roots(source, false);
        }
    }
}

#[repr(align(16))]
struct AlignedLocals<const N: usize>(MaybeUninit<[u8; N]>);

/// Generated entries select the complete compile-time-sized function allocation.
///
/// # Safety
/// Called only by the common owner with a validated binding and initialized args.
/// The body must obey `CompiledBody`'s canonical property and reentry contracts.
pub unsafe fn local_entry<const N: usize, const ALIGN: usize>(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
    body: CompiledBody,
    origin: CallOrigin,
    observed_result: *mut c_void,
) -> RuntimeResult<()> {
    if N != call.signature().properties_size || ALIGN != call.signature().properties_align {
        return Err(RuntimeError::new("compiled entry local layout mismatch"));
    }
    let mut locals = AlignedLocals::<N>(MaybeUninit::uninit());
    let storage = CallStorage { address: locals.0.as_mut_ptr().cast(), len: N };
    // Canonical null-default function construction zeros the allocation and
    // validates constructor links; it does not invoke property copy callbacks.
    crate::core_vm::construct_function_values(access, function, storage.address)?;
    let source = call.parameter_storage();
    let prefix = usize::from(call.signature().parms_size);
    let root = FunctionStorage::new(function, storage, call.result_storage(), false, true);
    root.result_initialized.set(call.return_is_initialized());
    let mut working = unsafe { call.for_local_storage(storage, &root.result_initialized)? };
    unsafe {
        access.with_root_frame(object, function, &root, &[], || {
            let _borrow = BorrowGuard { access, storage: &root };
            if prefix != 0 {
                ptr::copy(source.address, storage.address, prefix);
                root.borrowed_from.set(source.address);
                access.adjust_argument_roots(source.address, true);
            }
            let execution = (|| {
                // The readiness sink is outside the mutably borrowed view.
                let mut executed = false;
                access.with_compiled_call(
                    object,
                    function,
                    storage.address,
                    observed_result,
                    origin,
                    || {
                        executed = crate::core_vm::run_compiled_script_scope(
                            access,
                            object,
                            function,
                            storage.address,
                            prefix,
                            || body(access, object, function, &mut working),
                        )?;
                        Ok(())
                    },
                )?;
                if executed {
                    crate::core_vm::complete_script_hooks(
                        access,
                        object,
                        function,
                        storage.address,
                        prefix,
                        origin,
                    )?;
                }
                Ok(())
            })();
            // Prefix writes are committed even on failure, before managed locals
            // are destroyed. Only the nested caller performs successful out copies.
            if prefix != 0 {
                ptr::copy(storage.address, source.address, prefix);
            }
            let cleanup = crate::core_vm::destroy_function_values(access, function, storage.address, false);
            if root.result_ready() || working.return_is_initialized() {
                call.mark_return_initialized();
            }
            preserve_first(execution, cleanup)
        })
    }
}

impl ScriptRuntime {
    pub(crate) fn catalog_epoch(&self) -> u64 {
        self.catalog_epoch.get()
    }

    /// Forces package profiles to be rechecked against every installed catalog.
    pub(crate) fn invalidate_package_profiles(&self) {
        self.catalog_epoch.set(self.catalog_epoch.get().wrapping_add(1));
        self.profiles.borrow_mut().clear();
    }
}

impl<'owner> CoreAccess<'owner> {
    pub(crate) fn has_compiled_scripts(self) -> bool {
        !self.script_runtime().registry.borrow().is_empty()
    }

    /// Installs immutable metadata before the corresponding packages are loaded.
    /// Existing loaded packages are checked before the registry changes.
    pub fn install_compiled_scripts(self, catalog: &'static [ScriptBindingDescriptor]) -> RuntimeResult<()> {
        let runtime = self.script_runtime();
        let mut candidate = runtime.registry.borrow().clone();
        candidate.install(catalog)?;
        crate::core_loader::visit_loaded_linkers(self, |linker, root| {
            candidate.verify_package(&package_name(self, root)?, self.linker_package_sha256(linker)?)
        })?;
        runtime.registry.replace(candidate);
        runtime.catalog_epoch.set(runtime.catalog_epoch.get().wrapping_add(1));
        runtime.profiles.borrow_mut().clear();
        Ok(())
    }

    /// Installs original-export state bindings before their packages are loaded.
    pub fn install_compiled_states(
        self,
        catalog: &'static [crate::script_state_binding::StateBindingDescriptor],
    ) -> RuntimeResult<()> {
        let runtime = self.script_runtime();
        let mut candidate = runtime.state_registry.borrow().clone();
        candidate.install(catalog)?;
        crate::core_loader::visit_loaded_linkers(self, |linker, root| {
            candidate.verify_package(&package_name(self, root)?, self.linker_package_sha256(linker)?)
        })?;
        runtime.state_registry.replace(candidate);
        runtime.catalog_epoch.set(runtime.catalog_epoch.get().wrapping_add(1));
        runtime.profiles.borrow_mut().clear();
        Ok(())
    }

    pub(crate) fn compiled_state_descriptor(
        self,
        digest: [u8; 32],
        row: i32,
    ) -> Option<&'static crate::script_state_binding::StateBindingDescriptor> {
        self.script_runtime().state_registry.borrow().select(digest, row)
    }

    /// # Safety
    /// The canonical function and its metadata remain stable during this lookup.
    pub(crate) unsafe fn compiled_script_binding(
        self,
        function: *mut UFunction,
    ) -> RuntimeResult<Option<ValidatedScriptBinding>> {
        unsafe {
            self.verify_script_node_profile(function.cast())?;
        }
        let runtime = self.script_runtime();
        if runtime.registry.borrow().is_empty() {
            return Ok(None);
        }
        if !self.contains_object(function) {
            return Err(RuntimeError::new("compiled function is not canonical"));
        }
        if unsafe { self.record_kind(function.cast())? }
            != crate::core_class_specs::NativeRecordKind::Function
        {
            return Err(RuntimeError::new("compiled target is not a function"));
        }
        let metadata_epoch = self.reflection_epoch();
        let catalog_epoch = runtime.catalog_epoch.get();
        if let Some(cached) = unsafe { OwnedFunctionRecord::compiled(function.cast())? }
            && cached.metadata_epoch == metadata_epoch
            && cached.catalog_epoch == catalog_epoch
        {
            return Ok(cached.binding);
        }
        // A cold descriptor must see the final linked/postload layout. Function
        // postload clears its owned tail, so cache only after it has completed.
        unsafe {
            self.conditional_post_load(function.cast())?;
        }
        let metadata_epoch = self.reflection_epoch();
        let catalog_epoch = runtime.catalog_epoch.get();
        let identity = unsafe { script_binding::function_identity(self, function)? };
        let known = runtime.registry.borrow().contains_identity(&identity);
        let binding = if known {
            let (_, digest) = unsafe { script_binding::function_profile(self, function)? };
            let selected = runtime.registry.borrow().select(&identity, digest)?;
            match selected {
                Some(descriptor) => Some(unsafe {
                    script_binding::validate_binding(self, function, descriptor, metadata_epoch)?
                }),
                None => None,
            }
        } else {
            None
        };
        unsafe {
            OwnedFunctionRecord::cache_compiled(
                function.cast(),
                CachedScriptBinding { metadata_epoch, catalog_epoch, binding },
            );
        }
        Ok(binding)
    }

    pub(crate) fn verify_compiled_catalog_package(
        self,
        linker: *mut UObject,
        root: *mut UObject,
    ) -> RuntimeResult<()> {
        let runtime = self.script_runtime();
        if runtime.registry.borrow().is_empty()
            && runtime.state_registry.borrow().is_empty()
            && !self.has_compiled_replication()
        {
            return Ok(());
        }
        // The retained-byte digest capability validates linker membership first.
        let digest = self.linker_package_sha256(linker)?;
        let epoch = runtime.catalog_epoch.get();
        if !self.contains_object(root) {
            return Err(RuntimeError::new("compiled package root is not canonical"));
        }
        let root_name = i32::from_ne_bytes(unsafe { (*root).name });
        if runtime.profiles.borrow().get(&(linker as usize)) == Some(&(epoch, digest, root_name)) {
            return Ok(());
        }
        let name = package_name(self, root)?;
        runtime.registry.borrow().verify_package(&name, digest)?;
        runtime.state_registry.borrow().verify_package(&name, digest)?;
        runtime.replication.borrow().registry.verify_package(&name, digest)?;
        runtime.profiles.borrow_mut().insert(linker as usize, (epoch, digest, root_name));
        Ok(())
    }

    /// # Safety
    /// Records and initialized parameter/result regions remain live through reentry.
    pub(crate) unsafe fn execute_compiled_script(
        self,
        object: *mut UObject,
        function: *mut UFunction,
        parameters: CallStorage,
        result: *mut c_void,
        origin: CallOrigin,
        binding: ValidatedScriptBinding,
        presence: Option<&[bool]>,
        result_initialized: bool,
        lvalues: *const crate::vm_variable::EngineLvalueStorage,
    ) -> RuntimeResult<()> {
        self.require_script_execution()?;
        unsafe {
            self.verify_script_node_profile(function.cast())?;
        }
        if !binding.is_current(self, self.reflection_epoch()) || binding.function != function {
            return Err(RuntimeError::new("compiled function binding is stale"));
        }
        let descriptor = binding.descriptor;
        let result_storage = binding.call_shape.return_field.and_then(|field| {
            (!result.is_null())
                .then_some(CallStorage { address: result.cast(), len: field.element_size * field.array_dim })
        });
        let presence = presence.unwrap_or(&ALL_PRESENT[..binding.call_shape.argument_count]);
        let result_initialized = result_initialized || result_storage.is_none();
        let mut call = unsafe {
            NativeCall::from_validated(
                &descriptor.signature,
                binding.call_shape,
                parameters,
                result_storage,
                presence,
                &[],
                result_initialized,
                0,
            )?
        };
        let root = FunctionStorage::new(function, parameters, result_storage, true, true);
        root.result_initialized.set(result_initialized);
        // The root's independently owned cell remains stable during the callback.
        unsafe {
            self.with_root_frame(object, function, &root, &[], || {
                struct EventExit<'owner>(CoreAccess<'owner>);
                impl Drop for EventExit<'_> {
                    fn drop(&mut self) {
                        end_event(self.0);
                    }
                }
                let _exit = EventExit(self);
                begin_event(self).map_err(|error| error.with_context("entering Core VM event"))?;
                // A script call continues its caller's slots; an event owns fresh ones, as the
                // interpreter's event entry does. The body's `Frame` reads the published set.
                let own = crate::vm_variable::EngineLvalueStorage::new();
                let runtime = self.script_runtime();
                let _slots = LvalueGuard {
                    runtime,
                    previous: runtime.lvalues.replace(if lvalues.is_null() { &own } else { lvalues }),
                };
                let outcome = call.with_result_sink(&root.result_initialized, |staged| {
                    (descriptor.entry)(self, object, function, staged, descriptor.body, origin, result)
                });
                if root.result_ready() {
                    self.publish_script_result(result);
                }
                outcome
            })
        }
        .map_err(|error| error.with_context(&format!("Core event {:#x}", function as usize)))
    }

    /// Runs a lowered nested function through the common admission, root and
    /// hook owner. It installs no production binding or bytecode replacement.
    ///
    /// # Safety
    /// Canonical records and initialized reflected parameter/result storage
    /// remain live through reentry. `body` implements the selected function,
    /// including its Rust-local ownership and any additional collecting roots.
    pub unsafe fn execute_lowered_script_function(
        self,
        object: *mut UObject,
        function: *mut UFunction,
        parameters: CallStorage,
        result: *mut c_void,
        body: impl FnOnce() -> RuntimeResult<()>,
    ) -> RuntimeResult<()> {
        self.require_script_execution()?;
        if !self.valid_script_receiver(object)
            || !self.contains_object(function)
            || unsafe { self.record_kind(function.cast())? }
                != crate::core_class_specs::NativeRecordKind::Function
        {
            return Err(RuntimeError::new("lowered script callback records are not canonical"));
        }
        let prefix = usize::from(unsafe { (*function).parms_size });
        if parameters.len < prefix || (prefix != 0 && parameters.address.is_null()) {
            return Err(RuntimeError::new("Invalid lowered script callback ABI"));
        }
        if unsafe { (*function).function_flags } & crate::vm_dispatch::FUNC_NATIVE != 0 {
            // A native has no source body to run: the lowered caller reaches the same frame-free
            // backend as an interpreted or compiled call, with no event admission or hooks.
            unsafe {
                self.verify_script_node_profile(function.cast())?;
            }
            return unsafe {
                self.execute_native_prefix(object, function, parameters.address, result, true, None)
            }
            .map_err(|error| error.with_context(&format!("Core event {:#x}", function as usize)));
        }
        let original = function;
        unsafe {
            self.verify_script_node_profile(function.cast())?;
        }
        let function = unsafe { crate::core_vm::redirect_script_function(self, object, function)? };
        let prefix = usize::from(unsafe { (*function).parms_size });
        if parameters.len < prefix || (prefix != 0 && parameters.address.is_null()) {
            return Err(RuntimeError::new("Invalid lowered script callback ABI"));
        }
        unsafe {
            self.verify_script_node_profile(function.cast())?;
        }
        let binding = unsafe { self.compiled_script_binding(function)? };
        let result_storage = if result.is_null() {
            None
        } else {
            unsafe { return_property(function) }
                .map(|property| {
                    property_extent(property).map(|len| CallStorage { address: result.cast(), len })
                })
                .transpose()?
        };
        let root = FunctionStorage::new(function, parameters, result_storage, true, true);
        unsafe {
            self.with_root_frame(object, function, &root, &[], || {
                crate::debug_trace::vm_call(self, object.cast(), function.cast());
                if let Some(binding) = binding {
                    return self.execute_compiled_script(
                        object,
                        function,
                        parameters,
                        result,
                        CallOrigin::Script,
                        binding,
                        None,
                        true,
                        ptr::null(),
                    );
                }
                if function != original {
                    #[cfg(any(test, feature = "script-reference"))]
                    return self.execute_unframed_script_callback(
                        object,
                        function,
                        parameters.address.cast(),
                        result,
                        ptr::null(),
                    );
                    #[cfg(not(any(test, feature = "script-reference")))]
                    return Err(RuntimeError::new("Script function has no compiled binding"));
                }
                struct EventExit<'owner>(CoreAccess<'owner>);
                impl Drop for EventExit<'_> {
                    fn drop(&mut self) {
                        end_event(self.0);
                    }
                }
                let _exit = EventExit(self);
                begin_event(self).map_err(|error| error.with_context("entering Core VM event"))?;
                let mut executed = false;
                self.with_compiled_call(
                    object,
                    function,
                    parameters.address,
                    result,
                    CallOrigin::Script,
                    || {
                        executed = crate::core_vm::run_compiled_script_scope(
                            self,
                            object,
                            function,
                            parameters.address,
                            prefix,
                            body,
                        )?;
                        Ok(())
                    },
                )?;
                if executed {
                    crate::core_vm::complete_script_hooks(
                        self,
                        object,
                        function,
                        parameters.address,
                        prefix,
                        CallOrigin::Script,
                    )?;
                }
                Ok(())
            })
        }
        .map_err(|error| error.with_context(&format!("Core event {:#x}", function as usize)))
    }

    /// Executes a marshalled nested script call, not a ProcessEvent admission.
    ///
    /// # Safety
    /// The view describes the resolved target's parameter ABI; all initialized
    /// values/lvalues and canonical records remain live through synchronous reentry.
    /// Managed input values have canonical ownership, not independent shallow aliases.
    pub unsafe fn execute_script_function(
        self,
        object: *mut UObject,
        function: *mut UFunction,
        call: &mut NativeCall<'_>,
    ) -> RuntimeResult<()> {
        self.require_script_execution()?;
        if !self.valid_script_receiver(object) || !self.contains_object(function) {
            return Err(RuntimeError::new("script callback records are not canonical"));
        }
        unsafe {
            self.verify_script_node_profile(function.cast())?;
        }
        if unsafe { (*function).function_flags } & crate::vm_dispatch::FUNC_NATIVE != 0 {
            return unsafe { self.execute_native_script_function(object, function, call) };
        }
        let function = unsafe { crate::core_vm::redirect_script_function(self, object, function)? };
        unsafe {
            self.verify_script_node_profile(function.cast())?;
        }
        let binding = unsafe { self.compiled_script_binding(function)? };
        let parameters = call.parameter_storage();
        let result = call.result_storage().map_or(ptr::null_mut(), |storage| storage.address.cast());
        let root = FunctionStorage::new(function, parameters, call.result_storage(), true, true);
        root.result_initialized.set(call.return_is_initialized());
        // The caller's slots: a compiled caller's body published them, so the callee, compiled
        // or interpreted, continues its call chain. Null outside one (a fresh chain).
        let lvalues = self.script_runtime().lvalues.get();
        unsafe {
            self.with_root_frame(object, function, &root, &[], || {
                crate::debug_trace::vm_call(self, object.cast(), function.cast());
                let execution = match binding {
                    Some(binding) => {
                        if !parameter_abi_matches(call.signature(), &binding.descriptor.signature) {
                            return Err(RuntimeError::new("compiled callback parameter ABI mismatch"));
                        }
                        self.execute_compiled_script(
                            object,
                            function,
                            parameters,
                            result,
                            CallOrigin::Script,
                            binding,
                            Some(call.presence()),
                            call.return_is_initialized(),
                            lvalues,
                        )
                    }
                    #[cfg(any(test, feature = "script-reference"))]
                    None => self.execute_unframed_script_callback(
                        object,
                        function,
                        parameters.address.cast(),
                        result,
                        lvalues,
                    ),
                    #[cfg(not(any(test, feature = "script-reference")))]
                    None => Err(RuntimeError::new("Script function has no compiled binding")),
                };
                if root.result_ready() {
                    call.mark_return_initialized();
                }
                execution?;
                // Prefix mutations have already returned, including on execution
                // failure; explicit out lvalues are committed only after success.
                self.copy_out_destinations(function, parameters, call.out_destinations(), false)
            })
        }
    }

    /// Executes a frame-free native for a compiled caller.
    unsafe fn execute_native_script_function(
        self,
        object: *mut UObject,
        function: *mut UFunction,
        call: &mut NativeCall<'_>,
    ) -> RuntimeResult<()> {
        let binding = unsafe { OwnedFunctionRecord::binding(function.cast())? };
        let native @ crate::object_owner::CanonicalNativeBinding::FrameFree(spec) = binding
            .ok_or_else(|| unsafe { crate::core_vm::missing_native_function_error(self, function) })?
        else {
            return Err(RuntimeError::new("Native functions require their frame-free native adapter"));
        };
        let (signature, _) = self.native_signature(function)?;
        if !parameter_abi_matches(call.signature(), signature) {
            return Err(RuntimeError::new("native callback parameter ABI mismatch"));
        }
        let opcode = u32::from(unsafe { (*function).i_native });
        if call.reference_arguments() & !self.frame_free_reference_mask(spec) != 0 {
            return Err(RuntimeError::new(
                "native call references arguments the native does not take by reference",
            ));
        }
        // Default hooks and handlers may reenter and collect: keep the receiver and the
        // caller-owned parameter/result storage rooted until the call ends.
        let parameters = call.parameter_storage().address;
        let result = call.result_storage().map_or(ptr::null_mut(), |storage| storage.address.cast());
        unsafe {
            self.with_script_argument_roots(object, function, parameters, result, || {
                if spec.default_for.is_some() {
                    for argument in 0..call.presence().len() {
                        if !call.presence()[argument] && !call.default_is_resolved(argument) {
                            { self.resolve_omitted_native_default(object, function, call, argument) }?;
                        }
                    }
                }
                self.run_frame_free_native(object, function, spec, call)
            })
        }
        .map_err(|error| error.with_context(&crate::vm_owner::native_error_context(native, opcode)))
    }

    /// Runs a frame-free native for a pre-marshalled caller (lowered call or script callback).
    ///
    /// Every argument is present and the prefix is the destination of any write, as for an
    /// interpreted nested call's callee frame; there are no out destinations to copy back.
    /// `result_initialized` states whether the caller's result already owns a value.
    ///
    /// # Safety
    /// `parameters` covers `parms_size` initialized bytes of the reflected layout and
    /// `result` is null or the return slot; both stay valid through synchronous reentry.
    pub(crate) unsafe fn execute_native_prefix(
        self,
        object: *mut UObject,
        function: *mut UFunction,
        parameters: *mut u8,
        result: *mut c_void,
        result_initialized: bool,
        caller: Option<crate::script_call::NativeCaller>,
    ) -> RuntimeResult<()> {
        let (signature, shape) = self.native_signature(function)?;
        let size = usize::from(signature.parms_size);
        let result_storage = match shape.return_field {
            Some(field) if !result.is_null() => {
                Some(CallStorage { address: result.cast(), len: field.element_size * field.array_dim })
            }
            _ => None,
        };
        // SAFETY: the signature is this function's own; storage obeys this method's contract.
        let mut call = unsafe {
            NativeCall::from_validated(
                signature,
                shape,
                CallStorage { address: parameters, len: size },
                result_storage,
                &ALL_PRESENT[..shape.argument_count],
                &[],
                result_initialized,
                0,
            )?
        };
        if let Some(caller) = caller {
            call.set_caller(caller);
        }
        unsafe { self.execute_native_script_function(object, function, &mut call) }
    }
    /// Owns reflected native-event locals without creating an execution frame.
    ///
    /// # Safety
    /// Records, the parameter prefix and any result destination remain live
    /// through synchronous reentry. `native` is this declaration's bound adapter.
    pub(crate) unsafe fn execute_marshaled_native_event(
        self,
        object: *mut UObject,
        function: *mut UFunction,
        parameters: *mut u8,
        result: *mut c_void,
        native: &'static crate::canonical_vm_native::FrameFreeNativeSpec,
    ) -> RuntimeResult<()> {
        let structure = function.cast::<UStruct>();
        // Validate retained metadata in the same order as the former event owner;
        // native execution never reads or advances the script bytes.
        let script = unsafe { ptr::addr_of!((*structure).script).read() };
        let script_length =
            usize::try_from(script.num).map_err(|_| RuntimeError::new("Invalid Core VM script size"))?;
        if script_length != 0 && script.data.is_null() {
            return Err(RuntimeError::new("Core VM function has script bytes but no script storage"));
        }
        let raw_size = unsafe { ptr::addr_of!((*structure).properties_size).read() };
        let raw_align = unsafe { ptr::addr_of!((*structure).properties_align).read() };
        let parameter_size = usize::from(unsafe { (*function).parms_size });
        let size = usize::try_from(raw_size).map_err(|_| RuntimeError::new("Invalid Core VM locals size"))?;
        let align = usize::try_from(raw_align)
            .ok()
            .filter(|align| align.is_power_of_two())
            .or_else(|| (size == 0 && raw_align == 0).then_some(1))
            .ok_or_else(|| RuntimeError::new("Invalid Core VM locals alignment"))?;
        if parameter_size > size {
            return Err(RuntimeError::new("Core VM parameter area exceeds locals size"));
        }
        if parameter_size != 0 && parameters.is_null() {
            return Err(RuntimeError::new("Missing Core VM parameter storage"));
        }
        let layout = std::alloc::Layout::from_size_align(size.max(1), align)
            .map_err(|_| RuntimeError::new("Invalid Core VM locals allocation layout"))?;
        // SAFETY: the validated nonzero layout is retained for matching teardown.
        let locals = ptr::NonNull::new(unsafe { std::alloc::alloc(layout) }).ok_or_else(|| {
            RuntimeError::new("Unable to allocate Core VM locals").with_context("allocating Core VM locals")
        })?;
        struct Locals {
            address: ptr::NonNull<u8>,
            layout: std::alloc::Layout,
        }
        impl Drop for Locals {
            fn drop(&mut self) {
                // SAFETY: this guard exclusively owns the matching allocation.
                unsafe {
                    std::alloc::dealloc(self.address.as_ptr(), self.layout);
                }
            }
        }
        let allocation = Locals { address: locals, layout };
        let locals = allocation.address.as_ptr();
        // SAFETY: both borrowed inputs and constructed locals stay rooted until
        // copyback and destruction complete; no Rust borrow crosses a callback.
        unsafe {
            self.with_vm_function_roots(object, function, parameters, locals, size, result, || {
                let mut entered = false;
                let mut constructed = false;
                let mut outcome = (|| {
                    entered = true;
                    begin_event(self).map_err(|error| error.with_context("entering Core VM event"))?;
                    (|| {
                        crate::core_vm::construct_function_values(self, function, locals)?;
                        self.vm_locals_initialized(function, locals)
                    })()
                    .map_err(|error| error.with_context("constructing Core VM locals"))?;
                    constructed = true;
                    if parameter_size != 0 {
                        ptr::copy_nonoverlapping(parameters, locals, parameter_size);
                    }
                    self.vm_parameters_copied(function, locals, parameters)?;
                    let offset = usize::from((*function).return_value_offset);
                    let destination = if result.is_null() && offset != usize::from(u16::MAX) {
                        if offset >= size {
                            return Err(RuntimeError::new("Function return slot exceeds locals storage"));
                        }
                        locals.add(offset).cast()
                    } else {
                        result
                    };
                    (|| {
                        let (signature, shape) = self.native_signature(function)?;
                        let result_storage = match shape.return_field {
                            Some(field) if !destination.is_null() => Some(CallStorage {
                                address: destination.cast(),
                                len: field.element_size * field.array_dim,
                            }),
                            _ => None,
                        };
                        let initialized = result_storage.is_none()
                            || self.script_result_initialized(
                                destination,
                                result_storage.map_or(0, |slot| slot.len),
                            );
                        let mut call = NativeCall::from_validated(
                            signature,
                            shape,
                            CallStorage { address: locals, len: parameter_size },
                            result_storage,
                            &ALL_PRESENT[..shape.argument_count],
                            &[],
                            initialized,
                            0,
                        )?;
                        call.set_caller(crate::script_call::NativeCaller {
                            object,
                            node: function.cast(),
                            offset: 0,
                        });
                        self.run_frame_free_native(object, function, native, &mut call)
                    })()
                    .map_err(|error| {
                        error.with_context(&crate::vm_owner::native_error_context(
                            crate::object_owner::CanonicalNativeBinding::FrameFree(native),
                            u32::from((*function).i_native),
                        ))
                    })
                })();
                if constructed {
                    if parameter_size != 0 {
                        ptr::copy_nonoverlapping(locals, parameters, parameter_size);
                    }
                    if let Err(error) = crate::core_vm::destroy_function_values(self, function, locals, false)
                        && outcome.is_ok()
                    {
                        outcome = Err(error.with_context("destroying Core VM locals"));
                    }
                }
                if entered {
                    end_event(self);
                }
                outcome
            })
        }
        .map_err(|error| error.with_context(&format!("Core event {:#x}", function as usize)))
    }

    /// Emits a script diagnostic attributed to the call's calling script node, as
    /// `FFrame::Logf` did for frame natives: `Obj (Node:00A4) text` at the caller's offset.
    ///
    /// Logf's 4096-TCHAR buffer applies: a payload of 4096 or more units is cleared. Fails when
    /// the call recorded no caller (a compiled caller must `NativeCall::set_caller`).
    pub fn log_native_call(self, call: &NativeCall<'_>, event: &str, text: &[u32]) -> RuntimeResult<()> {
        let caller = call
            .caller()
            .ok_or_else(|| RuntimeError::new("native call has no caller context for script logging"))?;
        crate::script_diagnostics::log_with_context(
            self,
            event,
            if text.len() < 4096 { text } else { &[] },
            || (caller.object, caller.node.cast(), caller.offset),
        )
    }

    /// Resolves one omitted optional's native default at the caller's own evaluation point.
    ///
    /// A compiled caller evaluates its argument expressions in order. Call this for an omitted
    /// optional exactly where the original would step it, so a later argument that mutates the
    /// receiver cannot change an earlier default. `execute_script_function` resolves any
    /// omitted optional still unresolved, in argument order, immediately before the handler.
    ///
    /// # Safety
    /// `object`, `function` and `call` obey `execute_script_function`'s contract.
    pub unsafe fn resolve_omitted_native_default(
        self,
        object: *mut UObject,
        function: *mut UFunction,
        call: &NativeCall<'_>,
        argument: usize,
    ) -> RuntimeResult<()> {
        if call.is_present(argument)? || call.default_is_resolved(argument) {
            return Err(RuntimeError::new("native default is for an unresolved omitted optional"));
        }
        let binding = unsafe { OwnedFunctionRecord::binding(function.cast())? };
        let crate::object_owner::CanonicalNativeBinding::FrameFree(spec) = binding
            .ok_or_else(|| unsafe { crate::core_vm::missing_native_function_error(self, function) })?
        else {
            return Err(RuntimeError::new("Native functions require their frame-free native adapter"));
        };
        if let Some(hook) = spec.default_for {
            unsafe {
                hook(self, object, argument, call.argument_slot(argument)?)?;
            }
        }
        call.mark_default_resolved(argument)
    }

    /// Runs a frame-free native over borrowed call storage.
    ///
    /// The handler writes results and out values directly. Out destinations are therefore
    /// committed after the handler even when it fails, as the frame adapters' direct
    /// lvalue writes were. A skip-parm out with no copy-in value is not committed after a
    /// failure, because the handler may not have written it. The handler error wins over
    /// a copyback error.
    ///
    /// # Safety
    /// `call` borrows the validated storage for `function`; see `NativeCall::new`.
    pub(crate) unsafe fn run_frame_free_native(
        self,
        object: *mut UObject,
        function: *mut UFunction,
        spec: &'static crate::canonical_vm_native::FrameFreeNativeSpec,
        call: &mut NativeCall<'_>,
    ) -> RuntimeResult<()> {
        let parameters = call.parameter_storage();
        let root = FunctionStorage::new(function, parameters, call.result_storage(), true, true);
        root.result_initialized.set(call.return_is_initialized());
        unsafe {
            self.with_root_frame(object, function, &root, &[], || {
                let outcome = call.with_result_sink(&root.result_initialized, |staged| {
                    (spec.handler)(self, object, staged)
                });
                if root.result_ready() {
                    self.publish_script_result(
                        call.result_storage().map_or(ptr::null_mut(), |slot| slot.address.cast()),
                    );
                }
                // Iterator handlers write the caller's lvalue live at each step; a copyback after
                // `break` would overwrite body edits.
                let copied = if call.outputs_live() {
                    Ok(())
                } else {
                    self.copy_out_destinations(
                        function,
                        parameters,
                        call.out_destinations(),
                        outcome.is_err(),
                    )
                };
                outcome.and(copied)
            })
        }
    }

    /// Copies callee out values into the caller's explicit lvalues in argument order.
    unsafe fn copy_out_destinations(
        self,
        function: *mut UFunction,
        parameters: CallStorage,
        destinations: &[crate::script_call::OutDestination],
        failed: bool,
    ) -> RuntimeResult<()> {
        for destination in destinations {
            let property = unsafe { argument_property(self, function, destination.argument)? };
            if failed && unsafe { (*property).property_flags } & CPF_SKIP_PARM != 0 {
                continue;
            }
            let offset = usize::try_from(unsafe { (*property).offset })
                .map_err(|_| RuntimeError::new("negative out argument offset"))?;
            let source = unsafe { parameters.address.add(offset) };
            if destination.bit_mask != 0 {
                let mask =
                    unsafe { (*property.cast::<hp2_abi::engine::generated::UBoolProperty>()).bit_mask };
                let value = unsafe { source.cast::<u32>().read_unaligned() } & mask != 0;
                let target = destination.storage.address.cast::<u32>();
                let previous = unsafe { target.read_unaligned() };
                unsafe {
                    target.write_unaligned(
                        (previous & !destination.bit_mask) | if value { destination.bit_mask } else { 0 },
                    );
                }
            } else {
                unsafe {
                    self.property_value(
                        Hp2ValueOperation::ValueCopyComplete,
                        property,
                        destination.storage.address.cast(),
                        source.cast(),
                        0,
                        None,
                    )?;
                }
            }
        }
        Ok(())
    }

    /// # Safety
    /// The canonical function's parameter prefix contains initialized property
    /// values and remains writable through synchronous callbacks and copyback.
    pub(crate) unsafe fn with_script_argument_roots<R>(
        self,
        object: *mut UObject,
        function: *mut UFunction,
        parameters: *mut u8,
        result: *mut c_void,
        body: impl FnOnce() -> RuntimeResult<R>,
    ) -> RuntimeResult<R> {
        unsafe { self.with_script_result_roots(object, function, parameters, result, false, body) }
    }

    /// # Safety
    /// As `with_script_argument_roots`; a non-null result is a constructed value.
    pub(crate) unsafe fn with_initialized_script_argument_roots<R>(
        self,
        object: *mut UObject,
        function: *mut UFunction,
        parameters: *mut u8,
        result: *mut c_void,
        body: impl FnOnce() -> RuntimeResult<R>,
    ) -> RuntimeResult<R> {
        unsafe { self.with_script_result_roots(object, function, parameters, result, true, body) }
    }

    unsafe fn with_script_result_roots<R>(
        self,
        object: *mut UObject,
        function: *mut UFunction,
        parameters: *mut u8,
        result: *mut c_void,
        initialized: bool,
        body: impl FnOnce() -> RuntimeResult<R>,
    ) -> RuntimeResult<R> {
        if function.is_null() {
            return body();
        }
        let result_property = if result.is_null() { None } else { unsafe { return_property(function) } };
        let result = match result_property {
            Some(property) => Some(CallStorage { address: result.cast(), len: property_extent(property)? }),
            None => None,
        };
        let storage =
            CallStorage { address: parameters, len: usize::from(unsafe { (*function).parms_size }) };
        let root = FunctionStorage::new(function, storage, result, true, true);
        root.result_initialized.set(initialized);
        unsafe { self.with_root_frame(object, function, &root, &[], body) }
    }

    #[cfg(any(test, feature = "script-reference"))]
    pub(crate) fn with_initialized_lvalue<R>(
        self,
        address: *mut c_void,
        extent: usize,
        body: impl FnOnce() -> R,
    ) -> R {
        let runtime = self.script_runtime();
        let value = InitializedLvalue { address, extent, previous: runtime.initialized_lvalues.get() };
        let _guard =
            InitializedLvalueGuard { runtime, previous: runtime.initialized_lvalues.replace(&value) };
        body()
    }

    /// Whether an active owner or assignment has constructed this destination.
    pub(crate) fn script_result_initialized(self, result: *mut c_void, extent: usize) -> bool {
        if result.is_null() {
            return false;
        }
        let mut lvalue = self.script_runtime().initialized_lvalues.get();
        while !lvalue.is_null() {
            let value = unsafe { &*lvalue };
            if value.address == result && value.extent >= extent {
                return true;
            }
            lvalue = value.previous;
        }
        let mut current = self.script_runtime().roots.get();
        while !current.is_null() {
            let frame = unsafe { &*current };
            if !frame.storage.is_null() {
                let storage = unsafe { &*frame.storage };
                if storage.result.is_some_and(|slot| slot.address == result.cast() && slot.len >= extent)
                    && storage.result_ready()
                {
                    return true;
                }
            }
            current = frame.previous;
        }
        false
    }

    /// Publish a completed result to all active owners of the same destination.
    pub(crate) fn publish_script_result(self, result: *mut c_void) {
        if result.is_null() {
            return;
        }
        let mut current = self.script_runtime().roots.get();
        while !current.is_null() {
            let frame = unsafe { &*current };
            if !frame.storage.is_null() {
                let storage = unsafe { &*frame.storage };
                if storage.result.is_some_and(|slot| slot.address == result.cast()) {
                    storage.publish_result();
                }
            }
            current = frame.previous;
        }
    }

    /// # Safety
    /// Every supplied region remains initialized and live until the closure returns.
    /// No conflicting Rust borrows or pointers escaping the closure may exist.
    pub unsafe fn with_script_roots<R>(
        self,
        regions: &[ScriptRootRegion],
        body: impl FnOnce() -> RuntimeResult<R>,
    ) -> RuntimeResult<R> {
        unsafe { self.with_root_frame(ptr::null_mut(), ptr::null_mut(), ptr::null(), regions, body) }
    }

    /// Roots borrowed marshalled inputs and constructed locals for reflected calls.
    /// The caller owns the allocation and construction/destruction lifecycle.
    pub(crate) unsafe fn with_vm_function_roots<R>(
        self,
        object: *mut UObject,
        function: *mut UFunction,
        arguments: *mut u8,
        locals: *mut u8,
        size: usize,
        result: *mut c_void,
        body: impl FnOnce() -> RuntimeResult<R>,
    ) -> RuntimeResult<R> {
        let return_property = unsafe { return_property(function) };
        let result = match return_property {
            Some(property) if !result.is_null() => {
                Some(CallStorage { address: result.cast(), len: property_extent(property)? })
            }
            _ => None,
        };
        let arguments = FunctionStorage::new(
            function,
            CallStorage { address: arguments, len: usize::from(unsafe { (*function).parms_size }) },
            result,
            true,
            true,
        );
        let working =
            FunctionStorage::new(function, CallStorage { address: locals, len: size }, result, false, false);
        arguments.result_initialized.set(false);
        working.result_initialized.set(false);
        unsafe {
            self.with_root_frame(object, function, &arguments, &[], || {
                self.with_root_frame(object, function, &working, &[], || {
                    let _borrow = BorrowGuard { access: self, storage: &working };
                    body()
                })
            })
        }
    }

    pub(crate) fn vm_locals_initialized(
        self,
        function: *mut UFunction,
        locals: *mut u8,
    ) -> RuntimeResult<()> {
        let root = self.find_working_storage(function, locals)?;
        // SAFETY: the active root is pinned through the current VM call scope.
        unsafe {
            (*root).initialized.set(true);
        }
        Ok(())
    }

    pub(crate) fn vm_parameters_copied(
        self,
        function: *mut UFunction,
        locals: *mut u8,
        arguments: *mut u8,
    ) -> RuntimeResult<()> {
        let root = self.find_working_storage(function, locals)?;
        if unsafe { (*root).storage.len != 0 && (*function).parms_size != 0 } {
            if !unsafe { (*root).borrowed_from.get() }.is_null() {
                return Err(RuntimeError::new("function parameters transferred twice"));
            }
            unsafe {
                (*root).borrowed_from.set(arguments);
            }
            self.adjust_argument_roots(arguments, true);
        }
        Ok(())
    }

    fn find_working_storage(
        self,
        function: *mut UFunction,
        locals: *mut u8,
    ) -> RuntimeResult<*const FunctionStorage> {
        let mut current = self.script_runtime().roots.get();
        while !current.is_null() {
            let frame = unsafe { &*current };
            if !frame.storage.is_null() {
                let storage = unsafe { &*frame.storage };
                if !storage.arguments_only
                    && storage.function == function
                    && storage.storage.address == locals
                {
                    return Ok(frame.storage);
                }
            }
            current = frame.previous;
        }
        Err(RuntimeError::new("VM call has no scoped function root"))
    }

    fn adjust_argument_roots(self, address: *mut u8, suspend: bool) {
        let mut current = self.script_runtime().roots.get();
        while !current.is_null() {
            let frame = unsafe { &*current };
            if !frame.storage.is_null() {
                let storage = unsafe { &*frame.storage };
                if storage.arguments_only && storage.storage.address == address {
                    let depth = storage.suspensions.get();
                    storage.suspensions.set(if suspend {
                        depth.checked_add(1).expect("argument-root suspension overflow")
                    } else {
                        depth.checked_sub(1).expect("unbalanced argument-root suspension")
                    });
                }
            }
            current = frame.previous;
        }
    }

    /// Finds a class-owned default without dereferencing an untrusted receiver pointer.
    /// Defaults are not object-table members; their owning class is the GC identity.
    fn default_receiver_class(self, object: *mut UObject) -> Option<*mut UObject> {
        if object.is_null() || self.contains_object(object) {
            return None;
        }
        for index in 0..self.object_count() {
            let candidate = self.object_at(index);
            if candidate.is_null() {
                continue;
            }
            // SAFETY: object_at returns a live canonical record and its class metadata.
            if unsafe { self.record_kind(candidate) }.ok()
                != Some(crate::core_class_specs::NativeRecordKind::Class)
            {
                continue;
            }
            // SAFETY: the kind check proves this is a live class record. Compare pointers
            // before touching the supplied receiver, which may be arbitrary or stale.
            let class = candidate.cast::<hp2_abi::engine::generated::UClass>();
            if unsafe { self.default_object(class) }.ok() == Some(object) {
                return Some(candidate);
            }
        }
        None
    }

    fn valid_script_receiver(self, object: *mut UObject) -> bool {
        self.contains_object(object) || self.default_receiver_class(object).is_some()
    }

    unsafe fn with_root_frame<R>(
        self,
        object: *mut UObject,
        function: *mut UFunction,
        storage: *const FunctionStorage,
        regions: &[ScriptRootRegion],
        body: impl FnOnce() -> RuntimeResult<R>,
    ) -> RuntimeResult<R> {
        let runtime = self.script_runtime();
        // A default receiver is storage owned by its class, not a UObject-table entry.
        // Preserve the actual receiver for execution but root its class for collection.
        let root_object = self.default_receiver_class(object).unwrap_or(object);
        let frame = std::pin::pin!(RootFrame {
            previous: runtime.roots.get(),
            object: Cell::new(root_object),
            function: Cell::new(function.cast()),
            storage,
            regions: regions.as_ptr(),
            region_count: regions.len()
        });
        runtime.roots.set(frame.as_ref().get_ref());
        let _guard = RootGuard { runtime, previous: frame.previous };
        body()
    }

    pub(crate) fn serialize_compiled_script_roots(self, archive: &ObjectArchive<'_>) -> RuntimeResult<()> {
        let mut current = self.script_runtime().roots.get();
        while !current.is_null() {
            let frame = unsafe { &*current };
            serialize_identity(&frame.object, archive)?;
            serialize_identity(&frame.function, archive)?;
            if !frame.storage.is_null() {
                unsafe {
                    serialize_storage(self, &*frame.storage, archive)?;
                }
            }
            for index in 0..frame.region_count {
                match unsafe { frame.regions.add(index).read() } {
                    ScriptRootRegion::Object { slot } => {
                        if slot.is_null() {
                            return Err(RuntimeError::new("null compiled object root slot"));
                        }
                        unsafe {
                            archive.serialize_object_slot(slot)?;
                        }
                    }
                    ScriptRootRegion::Property { property, storage } => unsafe {
                        serialize_property(self, property, storage, archive)?;
                    },
                    ScriptRootRegion::PropertyElement { property, storage } => unsafe {
                        if !self.contains_object(property) {
                            return Err(RuntimeError::new("compiled root property is not canonical"));
                        }
                        let size = usize::try_from((*property).element_size)
                            .ok()
                            .filter(|size| *size != 0)
                            .ok_or_else(|| {
                            RuntimeError::new("invalid compiled property element extent")
                        })?;
                        if storage.address.is_null() || storage.len < size {
                            return Err(RuntimeError::new("compiled root property storage is too small"));
                        }
                        crate::core_property::serialize_property_value(
                            self,
                            property,
                            archive,
                            storage.address.cast(),
                        )?;
                    },
                    ScriptRootRegion::NativeManaged { address, visit } => unsafe {
                        visit(self, address, archive)?;
                    },
                    ScriptRootRegion::SuspendedStatePayload { slot } => {
                        if slot.is_null() {
                            return Err(RuntimeError::new("null suspended state payload root slot"));
                        }
                        if let Some(payload) = unsafe { &mut *slot } {
                            unsafe {
                                payload.serialize_references(archive)?;
                            }
                        }
                    }
                }
            }
            current = frame.previous;
        }
        Ok(())
    }
}

pub(crate) fn package_name(access: CoreAccess<'_>, root: *mut UObject) -> RuntimeResult<String> {
    if !access.contains_object(root) {
        return Err(RuntimeError::new("compiled package has no canonical root"));
    }
    unsafe { access.object_path_text(root)? }
        .into_iter()
        .map(|unit| {
            char::from_u32(unit).ok_or_else(|| RuntimeError::new("compiled package name is not Unicode"))
        })
        .collect()
}

fn field_abi_matches(
    a: &script_binding::ScriptFieldDescriptor,
    b: &script_binding::ScriptFieldDescriptor,
) -> bool {
    a.kind == b.kind
        && a.offset == b.offset
        && a.element_size == b.element_size
        && a.array_dim == b.array_dim
        && a.bit_mask == b.bit_mask
        && a.type_identity == b.type_identity
        && a.fixed_count == b.fixed_count
        && (a.property_flags & 0x580) == (b.property_flags & 0x580)
        && match (a.inner, b.inner) {
            (None, None) => true,
            (Some(a), Some(b)) => field_abi_matches(a, b),
            _ => false,
        }
}

fn parameter_abi_matches(a: &script_binding::ScriptSignature, b: &script_binding::ScriptSignature) -> bool {
    if ptr::eq(a, b) {
        return true;
    }
    if a.parms_size != b.parms_size
        || a.num_parms != b.num_parms
        || a.return_value_offset != b.return_value_offset
    {
        return false;
    }
    let mut a = a.fields.iter().filter(|field| field.property_flags & u64::from(CPF_PARM) != 0);
    let mut b = b.fields.iter().filter(|field| field.property_flags & u64::from(CPF_PARM) != 0);
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if field_abi_matches(a, b) => {}
            _ => return false,
        }
    }
}

fn serialize_identity(slot: &Cell<*mut UObject>, archive: &ObjectArchive<'_>) -> RuntimeResult<()> {
    let previous = slot.get();
    let mut object = previous;
    unsafe {
        archive.serialize_object_slot(&mut object)?;
    }
    if slot.get() == previous {
        slot.set(object);
    }
    Ok(())
}

pub(crate) fn property_extent(property: *mut UProperty) -> RuntimeResult<usize> {
    let (size, dim) = unsafe { ((*property).element_size, (*property).array_dim) };
    if size <= 0 || dim <= 0 {
        return Err(RuntimeError::new("invalid compiled property extent"));
    }
    (size as usize)
        .checked_mul(dim as usize)
        .ok_or_else(|| RuntimeError::new("compiled property extent overflow"))
}

unsafe fn serialize_property(
    access: CoreAccess<'_>,
    property: *mut UProperty,
    storage: CallStorage,
    archive: &ObjectArchive<'_>,
) -> RuntimeResult<()> {
    if !access.contains_object(property) {
        return Err(RuntimeError::new("compiled root property is not canonical"));
    }
    let extent = property_extent(property)?;
    if storage.address.is_null() || storage.len < extent {
        return Err(RuntimeError::new("compiled root property storage is too small"));
    }
    let (size, count) = unsafe { ((*property).element_size as usize, (*property).array_dim as usize) };
    for index in 0..count {
        unsafe {
            crate::core_property::serialize_property_value(
                access,
                property,
                archive,
                storage.address.add(index * size).cast(),
            )?;
        }
    }
    Ok(())
}

unsafe fn serialize_storage(
    access: CoreAccess<'_>,
    root: &FunctionStorage,
    archive: &ObjectArchive<'_>,
) -> RuntimeResult<()> {
    if !root.initialized.get() {
        return Ok(());
    }
    let visit_storage = !root.arguments_only || root.suspensions.get() == 0;
    let mut property = unsafe { (*root.function.cast::<UStruct>()).property_link.cast::<UProperty>() };
    while !property.is_null() {
        let (flags, offset) = unsafe { ((*property).property_flags, (*property).offset) };
        if visit_storage && (!root.arguments_only || flags & CPF_PARM != 0) {
            let offset = usize::try_from(offset)
                .map_err(|_| RuntimeError::new("compiled root has a negative offset"))?;
            let extent = property_extent(property)?;
            if offset.checked_add(extent).is_none_or(|end| end > root.storage.len) {
                return Err(RuntimeError::new("compiled root exceeds storage"));
            }
            let storage = CallStorage { address: unsafe { root.storage.address.add(offset) }, len: extent };
            unsafe {
                serialize_property(access, property, storage, archive)?;
            }
        }
        if flags & CPF_RETURN_PARM != 0
            && root.result_ready()
            && let Some(result) = root.result
        {
            let in_place =
                offset >= 0 && result.address == { root.storage.address.wrapping_add(offset as usize) };
            if !in_place || !visit_storage {
                unsafe {
                    serialize_property(access, property, result, archive)?;
                }
            }
        }
        // Reload after the potentially reentrant archive operation.
        property = unsafe { (*property).property_link_next.cast() };
    }
    Ok(())
}

pub(crate) unsafe fn return_property(function: *mut UFunction) -> Option<*mut UProperty> {
    let mut property = unsafe { (*function.cast::<UStruct>()).property_link.cast::<UProperty>() };
    while !property.is_null() {
        if unsafe { (*property).property_flags } & CPF_RETURN_PARM != 0 {
            return Some(property);
        }
        property = unsafe { (*property).property_link_next.cast() };
    }
    None
}

unsafe fn argument_property(
    access: CoreAccess<'_>,
    function: *mut UFunction,
    ordinal: usize,
) -> RuntimeResult<*mut UProperty> {
    let mut field = unsafe { (*function.cast::<UStruct>()).children.cast::<UField>() };
    let mut remaining = ordinal;
    while !field.is_null() {
        if script_binding::is_property(unsafe { access.record_kind(field.cast())? }) {
            let property = field.cast::<UProperty>();
            if unsafe { (*property).property_flags } & (CPF_PARM | CPF_RETURN_PARM) == CPF_PARM {
                if remaining == 0 {
                    return Ok(property);
                }
                remaining -= 1;
            }
        }
        field = unsafe { (*field).next.cast() };
    }
    Err(RuntimeError::new("compiled out argument index out of range"))
}

fn preserve_first(first: RuntimeResult<()>, cleanup: RuntimeResult<()>) -> RuntimeResult<()> {
    match first {
        Err(error) => Err(error),
        Ok(()) => cleanup,
    }
}

// The serialized process VM may synchronously reenter through its log callback.
static mut RECURSION_DIAGNOSTIC_ACTIVE: bool = false;

struct RecursionDiagnostic;
impl Drop for RecursionDiagnostic {
    fn drop(&mut self) {
        unsafe {
            RECURSION_DIAGNOSTIC_ACTIVE = false;
        }
    }
}

pub(crate) fn begin_event(access: CoreAccess<'_>) -> RuntimeResult<()> {
    // All callers install their matching exit before attempting this entry.
    let depth = unsafe { crate::vm_guard::enter_live_recursion() };
    crate::timing_globals::enter_script_scope();
    let legacy_overflow = access.vm_enter_event();
    let limit = crate::vm_guard::HP2_VM_RECURSE_LIMIT;
    if legacy_overflow || depth > limit {
        let message = format!("Infinite script recursion ({limit} calls) detected");
        // Reentrant overflow reporting must fail before calling the logger again,
        // even when a callback has reset the legacy counter.
        if depth > limit + 1 || unsafe { RECURSION_DIAGNOSTIC_ACTIVE } {
            return Err(RuntimeError::new(&message));
        }
        unsafe {
            RECURSION_DIAGNOSTIC_ACTIVE = true;
        }
        let _diagnostic = RecursionDiagnostic;
        let category = access.intern_str("Critical", crate::name_owner::FindName::Add)?;
        let text = message.chars().map(u32::from).collect::<Vec<_>>();
        access.emit_log(category, &text)?;
        if depth > limit {
            return Err(RuntimeError::new(&message));
        }
    }
    Ok(())
}
pub(crate) fn end_event(access: CoreAccess<'_>) {
    access.vm_exit_event();
    crate::timing_globals::leave_script_scope();
    unsafe {
        crate::vm_guard::leave_live_recursion();
    }
}

#[cfg(test)]
#[path = "script_runtime_stale_binding_tests.rs"]
mod stale_binding_tests;
