//! Script hook installation (body replacements, redirects, scope, pre- and post-call
//! observers) and their dispatch from the VM call path.

use super::*;

impl<'a> CoreAccess<'a> {
    /// Replaces selected interpreted bodies without replacing VM call policy.
    ///
    /// Pre-observers still run first. Scope observers surround the replacement;
    /// normal successful-body observers and script post-call hooks still run.
    /// Nested calls use their normal observation policy, not the pre-hook guard.
    /// `Continue` runs the original body and is only valid before side effects;
    /// `Consume` completes a successfully replaced body.
    ///
    /// # Errors
    /// Rejects stale/native records, an empty selection, duplicate keys, or a
    /// function already bound by another replacement.
    ///
    /// # Safety
    /// The guard must drop before the Core owner and selected records. The
    /// callback must preserve the reflected frame layout and keep the receiver,
    /// function, script, frame and locals stable through synchronous reentry.
    /// This binding does not root objects or permit destructive GC reentry.
    pub unsafe fn install_script_body_replacement(
        self,
        key: &'static str,
        functions: &[*mut UFunction],
        callback: ScriptBodyReplacement,
    ) -> RuntimeResult<impl Drop + 'a + use<'a>> {
        // SAFETY: this preserves the caller's record and callback obligations.
        unsafe { self.install_body_callback(key, functions, ScriptBodyCallback::Body(callback)) }
    }

    /// Replaces a returning interpreted body with its original result address.
    ///
    /// This uses the same pre-observer, scope, post-call and error policy as
    /// `install_script_body_replacement`. No temporary return slot or delayed
    /// copy is introduced. `Continue` must occur before replacement effects.
    ///
    /// # Errors
    /// Rejects the same invalid selections as `install_script_body_replacement`,
    /// and functions without a reflected return destination.
    ///
    /// # Safety
    /// The caller must uphold `install_script_body_replacement`'s lifetime and
    /// reentry rules. The callback must validate the return layout and effective
    /// destination before writing. An ignored explicit result uses the VM's
    /// return-local slot, not a null pointer or temporary. A null destination
    /// must be rejected before effects. The callback must not retain or invalidate
    /// result storage. This binding adds no GC roots or destructive GC permission.
    pub unsafe fn install_script_result_body_replacement(
        self,
        key: &'static str,
        functions: &[*mut UFunction],
        callback: ScriptBodyResultReplacement,
    ) -> RuntimeResult<impl Drop + 'a + use<'a>> {
        // SAFETY: the result-aware callback inherits the documented obligations.
        unsafe { self.install_body_callback(key, functions, ScriptBodyCallback::Result(callback)) }
    }

    unsafe fn install_body_callback(
        self,
        key: &'static str,
        functions: &[*mut UFunction],
        callback: ScriptBodyCallback,
    ) -> RuntimeResult<impl Drop + 'a + use<'a>> {
        if functions.is_empty() {
            return Err(RuntimeError::new("Script body replacement requires functions"));
        }
        let mut entries = Vec::new();
        for &function in functions {
            if function.is_null() {
                return Err(RuntimeError::new("Null script body function"));
            }
            // SAFETY: the caller supplies stable canonical records.
            let index = unsafe { (*function.cast::<UObject>()).index };
            if index < 0
                || self.object_at(index) != function.cast()
                || unsafe { (*function).function_flags } & crate::vm_dispatch::FUNC_NATIVE != 0
            {
                return Err(RuntimeError::new("Invalid script body function"));
            }
            if matches!(callback, ScriptBodyCallback::Result(_))
                // SAFETY: the canonical live function was validated above.
                && unsafe { (*function).return_value_offset } == u16::MAX
            {
                return Err(RuntimeError::new("Result body replacement requires a return value"));
            }
            if !entries.iter().any(|&(candidate, _)| candidate == function) {
                entries.push((function, index));
            }
        }
        SCRIPT_BODY_BINDINGS.with(|slot| {
            let mut bindings = slot.borrow_mut();
            if bindings.iter().any(|binding| {
                binding.key == key
                    || binding
                        .functions
                        .iter()
                        .any(|(candidate, _)| entries.iter().any(|(function, _)| function == candidate))
            }) {
                return Err(RuntimeError::new("Script body replacement already installed"));
            }
            bindings.push(ScriptBodyBinding { key, functions: entries, callback });
            Ok(ScriptBodyGuard { key, _access: PhantomData, _thread: PhantomData })
        })
    }

    /// Temporarily substitute one interpreted function for one live receiver.
    /// The caller must validate semantic and reflected frame compatibility.
    /// The guard must not outlive the owner or any of the supplied records.
    ///
    /// # Safety
    /// `object`, `from` and `to` must each be null or point to a readable object
    /// (indices are read before ownership is checked) and must stay live records
    /// of this owner until the guard is dropped. `to` must accept `from`'s
    /// reflected parameter frame for `object`; this is not checked.
    pub unsafe fn install_script_redirect(
        self,
        object: *mut UObject,
        from: *mut UFunction,
        to: *mut UFunction,
    ) -> RuntimeResult<impl Drop + 'a> {
        if object.is_null() || from.is_null() || to.is_null() {
            return Err(RuntimeError::new("Null script redirect record"));
        }
        let indices =
            unsafe { [(*object).index, (*from.cast::<UObject>()).index, (*to.cast::<UObject>()).index] };
        if [object, from.cast(), to.cast()]
            .into_iter()
            .zip(indices)
            .any(|(p, i)| i < 0 || self.object_at(i) != p.cast())
            || unsafe {
                ((*from).function_flags | (*to).function_flags) & crate::vm_dispatch::FUNC_NATIVE != 0
            }
        {
            return Err(RuntimeError::new("Invalid script redirect record"));
        }
        SCRIPT_REDIRECT.with(|slot| {
            if slot.get().is_some() {
                return Err(RuntimeError::new("Script redirect already installed"));
            }
            slot.set(Some(ScriptRedirect {
                object,
                object_index: indices[0],
                from,
                from_index: indices[1],
                to,
                to_index: indices[2],
            }));
            Ok(ScriptRedirectGuard(PhantomData))
        })
    }

    /// Surround selected script bodies with paired enter/exit callbacks.
    /// Callbacks must validate receiver and frame and cannot retain parameters.
    /// The thread-bound guard must be dropped before the owner and records.
    ///
    /// # Safety
    /// Every entry of `functions` must be null or point to a readable `UFunction`
    /// (its object index is read before ownership is checked), and each must stay
    /// a live record of this owner until the guard is dropped. `callback` must
    /// validate receiver and frame and must not retain parameter storage.
    pub unsafe fn install_script_scope_observer(
        self,
        key: &'static str,
        functions: &[*mut UFunction],
        callback: ScriptScopeHook,
    ) -> RuntimeResult<impl Drop + 'a + use<'a>> {
        if functions.is_empty() {
            return Err(RuntimeError::new("Script scope observer requires functions"));
        }
        let mut entries = Vec::new();
        for &function in functions {
            if function.is_null() {
                return Err(RuntimeError::new("Null script scope observer function"));
            }
            let object = function.cast::<UObject>();
            let index = unsafe { (*object).index };
            if index < 0
                || self.object_at(index) != object.cast()
                || unsafe { (*function).function_flags } & crate::vm_dispatch::FUNC_NATIVE != 0
            {
                return Err(RuntimeError::new("Invalid script scope observer function"));
            }
            if !entries.iter().any(|&(p, _)| p == function) {
                entries.push((function, index));
            }
        }
        SCRIPT_SCOPE_OBSERVERS.with(|slot| {
            let mut observers = slot.borrow_mut();
            if observers.iter().any(|item| item.key == key) {
                return Err(RuntimeError::new("Script scope observer key already installed"));
            }
            observers.push(ScriptScopeObserver {
                key,
                selection: ScriptScopeSelection::Fixed(entries),
                callback,
            });
            Ok(ScriptScopeObserverGuard { key, _access: PhantomData, _thread: PhantomData })
        })
    }

    /// Select resolved interpreted calls and surround their bodies with paired callbacks.
    /// Selection and callbacks run synchronously, without an observer-list borrow.
    /// Nested calls made inside a selector or callback are not observed by scope
    /// observers, as with the fixed-list API. When an entered resolved observer
    /// and script execution both fail, the script error stays primary and the
    /// exit error is retained as diagnostic context.
    ///
    /// # Safety
    /// The guard must be dropped before the Core owner. Selectors and callbacks
    /// must not retain the supplied records or parameter storage. They may reenter
    /// only if the active VM's receiver, function, script, frame, locals and other
    /// active borrows remain live and stable through all reentry and until VM
    /// execution and cleanup finish. In particular, a collection must not collect
    /// or tear down these records; callers must ensure suitable roots. This API
    /// does not root active VM records or make their destruction safe.
    pub unsafe fn install_resolved_script_scope_observer(
        self,
        key: &'static str,
        selector: for<'b> unsafe fn(CoreAccess<'b>, *mut UObject, *mut UFunction) -> RuntimeResult<bool>,
        callback: ScriptScopeHook,
    ) -> RuntimeResult<impl Drop + 'a + use<'a>> {
        SCRIPT_SCOPE_OBSERVERS.with(|slot| {
            let mut observers = slot.borrow_mut();
            if observers.iter().any(|item| item.key == key) {
                return Err(RuntimeError::new("Script scope observer key already installed"));
            }
            observers.push(ScriptScopeObserver {
                key,
                selection: ScriptScopeSelection::Resolved(selector),
                callback,
            });
            Ok(ScriptScopeObserverGuard { key, _access: PhantomData, _thread: PhantomData })
        })
    }

    /// Observe selected interpreted calls before their script bodies execute.
    /// The callback may consume only a void call whose out parameters it has
    /// handled. It must validate receiver identity and reflected frame layout.
    /// Records must remain live until this thread-bound guard is dropped.
    ///
    /// # Safety
    /// Every entry of `functions` must be null or point to a readable `UFunction`
    /// (its object index is read before ownership is checked), and each must stay
    /// a live record of this owner until the guard is dropped. `callback` may
    /// consume only void calls whose out parameters it fills, and must validate
    /// receiver identity and frame layout.
    pub unsafe fn install_script_pre_observer(
        self,
        key: &'static str,
        functions: &[*mut UFunction],
        callback: ScriptPreCallHook,
    ) -> RuntimeResult<impl Drop + 'a + use<'a>> {
        if functions.is_empty() {
            return Err(RuntimeError::new("Script pre-observer requires functions"));
        }
        let mut entries = Vec::new();
        for &function in functions {
            if function.is_null() {
                return Err(RuntimeError::new("Null script pre-observer function"));
            }
            let object = function.cast::<UObject>();
            let index = unsafe { (*object).index };
            if index < 0
                || self.object_at(index) != object.cast()
                || unsafe { (*function).function_flags } & crate::vm_dispatch::FUNC_NATIVE != 0
            {
                return Err(RuntimeError::new("Invalid script pre-observer function"));
            }
            if !entries.iter().any(|&(p, _)| p == function) {
                entries.push((function, index));
            }
        }
        SCRIPT_PRE_OBSERVERS.with(|slot| {
            let mut observers = slot.borrow_mut();
            if observers.iter().any(|item| item.key == key) {
                return Err(RuntimeError::new("Script pre-observer key already installed"));
            }
            observers.push(ScriptPreObserver { key, functions: entries, callback });
            Ok(ScriptPreObserverGuard { key, _access: PhantomData, _thread: PhantomData })
        })
    }

    /// Install an independent scoped observer alongside the legacy post-call
    /// hook. Callbacks must validate receiver identity and reflected frames.
    /// The owner, functions and callback must outlive the returned guard.
    ///
    /// # Safety
    /// Every entry of `functions` must be null or point to a readable `UFunction`
    /// (its object index is read before ownership is checked), and each must stay
    /// a live record of this owner until the guard is dropped. `callback` must
    /// validate receiver identity and reflected frame layout before reading parameters.
    pub unsafe fn install_script_observer(
        self,
        key: &'static str,
        functions: &[*mut UFunction],
        callback: ScriptPostCallHook,
    ) -> RuntimeResult<impl Drop + 'a + use<'a>> {
        if functions.is_empty() {
            return Err(RuntimeError::new("Script observer requires functions"));
        }
        let mut entries = Vec::new();
        for &function in functions {
            if function.is_null() {
                return Err(RuntimeError::new("Null script observer function"));
            }
            let object = function.cast::<UObject>();
            let index = unsafe { (*object).index };
            if index < 0
                || self.object_at(index) != object.cast()
                || unsafe { (*function).function_flags } & crate::vm_dispatch::FUNC_NATIVE != 0
            {
                return Err(RuntimeError::new("Invalid script observer function"));
            }
            if !entries.iter().any(|&(p, _)| p == function) {
                entries.push((function, index));
            }
        }
        SCRIPT_OBSERVERS.with(|slot| {
            let mut observers = slot.borrow_mut();
            if observers.iter().any(|item| item.key == key) {
                return Err(RuntimeError::new("Script observer key already installed"));
            }
            observers.push(ScriptObserver { key, functions: entries, callback });
            Ok(ScriptObserverGuard { key, _access: PhantomData, _thread: PhantomData })
        })
    }

    /// Install one engine-thread hook for exactly 2 reflected script functions.
    /// Drop the returned guard before shutting down the owner or unloading its
    /// packages. Installation fails rather than replacing an existing hook.
    ///
    /// # Safety
    /// Both functions must be live, non-native records belonging to this owner
    /// until the guard is dropped. The callback must validate receiver class and
    /// reflected parameter layout before use, and must not retain raw borrows.
    pub unsafe fn install_script_post_call_hook(
        self,
        functions: [*mut UFunction; 2],
        callback: ScriptPostCallHook,
    ) -> RuntimeResult<impl Drop + 'a> {
        unsafe {
            self.install_script_post_call_hook_three([functions[0], functions[1], functions[1]], callback)
        }
    }

    /// Install a hook for three live interpreted functions on the engine thread.
    /// The same lifetime and reentrancy rules as `install_script_post_call_hook` apply.
    ///
    /// # Safety
    /// Each entry of `functions` must be null or point to a readable `UFunction`
    /// (its object index is read before ownership is checked). All three must stay
    /// live, non-native records of this owner until the guard is dropped, and
    /// `callback` must validate receiver class and parameter layout and not retain
    /// raw borrows.
    pub unsafe fn install_script_post_call_hook_three(
        self,
        functions: [*mut UFunction; 3],
        callback: ScriptPostCallHook,
    ) -> RuntimeResult<impl Drop + 'a> {
        if functions.iter().any(|f| f.is_null()) {
            return Err(RuntimeError::new("Script hook requires 3 functions"));
        }
        for function in functions {
            let object = function.cast::<UObject>();
            if self.object_at(unsafe { (*object).index }) != object.cast()
                || unsafe { (*function).function_flags } & crate::vm_dispatch::FUNC_NATIVE != 0
            {
                return Err(RuntimeError::new("Script hook function is foreign or native"));
            }
        }
        SCRIPT_HOOK.with(|slot| {
            if slot.get().is_some() {
                return Err(RuntimeError::new("Script hook already installed on this thread"));
            }
            slot.set(Some(ScriptHook { functions, callback }));
            Ok(ScriptHookGuard(PhantomData))
        })
    }
}

pub(super) fn script_post_call_hook(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<()> {
    let hook = SCRIPT_HOOK.with(Cell::get);
    let Some(hook) = hook.filter(|hook| hook.functions.contains(&function)) else {
        return Ok(());
    };
    SCRIPT_HOOK_ACTIVE.with(|active| {
        if active.replace(true) {
            return Ok(());
        }
        let _guard = ScriptHookActiveGuard;
        unsafe { (hook.callback)(access, object, function, params, size) }
    })
}

pub(super) fn script_observers(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<()> {
    let observers = SCRIPT_OBSERVERS.with(|slot| {
        slot.borrow()
            .iter()
            .filter(|item| item.functions.iter().any(|(candidate, _)| *candidate == function))
            .cloned()
            .collect::<Vec<_>>()
    });
    if observers.is_empty() {
        return Ok(());
    }
    SCRIPT_OBSERVERS_ACTIVE.with(|active| {
        if active.replace(true) {
            return Ok(());
        }
        let _guard = ScriptObserversActiveGuard;
        for item in observers {
            if let Some((_, index)) = item.functions.iter().find(|(candidate, _)| *candidate == function) {
                if access.object_at(*index) != function.cast() {
                    return Err(RuntimeError::new("Stale script observer function"));
                }
                unsafe {
                    (item.callback)(access, object, function, params, size)?;
                }
            }
        }
        Ok(())
    })
}

pub(super) fn script_pre_observers(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    let observers = SCRIPT_PRE_OBSERVERS.with(|slot| {
        slot.borrow()
            .iter()
            .filter(|item| item.functions.iter().any(|(candidate, _)| *candidate == function))
            .cloned()
            .collect::<Vec<_>>()
    });
    if observers.is_empty() {
        return Ok(ScriptPreCallDecision::Continue);
    }
    SCRIPT_PRE_OBSERVERS_ACTIVE.with(|active| {
        if active.replace(true) {
            return Ok(ScriptPreCallDecision::Continue);
        }
        let _guard = ScriptPreObserversActiveGuard;
        for item in observers {
            if let Some((_, index)) = item.functions.iter().find(|(candidate, _)| *candidate == function) {
                if access.object_at(*index) != function.cast() {
                    return Err(RuntimeError::new("Stale script pre-observer function"));
                }
                if unsafe { (item.callback)(access, object, function, params, size)? }
                    == ScriptPreCallDecision::Consume
                {
                    if unsafe { (*function).return_value_offset } != u16::MAX {
                        return Err(RuntimeError::new("Cannot consume a script call with a return value"));
                    }
                    return Ok(ScriptPreCallDecision::Consume);
                }
            }
        }
        Ok(ScriptPreCallDecision::Continue)
    })
}

fn script_scope_callback(
    access: CoreAccess<'_>,
    item: &ScriptScopeObserver,
    object: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    SCRIPT_SCOPE_CALLBACK_ACTIVE.with(|active| {
        if active.replace(true) {
            return Ok(());
        }
        let _guard = ScriptScopeActiveGuard;
        unsafe { (item.callback)(access, object, function, params, size, phase) }
    })
}
pub(super) fn script_scope_enter(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<Vec<ScriptScopeObserver>> {
    if SCRIPT_SCOPE_CALLBACK_ACTIVE.with(Cell::get) {
        return Ok(Vec::new());
    }
    let candidates = SCRIPT_SCOPE_OBSERVERS.with(|slot| {
        slot.borrow()
            .iter()
            .filter(|item| match &item.selection {
                ScriptScopeSelection::Fixed(functions) => {
                    functions.iter().any(|(candidate, _)| *candidate == function)
                }
                ScriptScopeSelection::Resolved(_) => true,
            })
            .cloned()
            .collect::<Vec<_>>()
    });
    let mut entered: Vec<ScriptScopeObserver> = Vec::new();
    for item in candidates {
        let selected = match &item.selection {
            ScriptScopeSelection::Fixed(functions) => {
                match functions.iter().find(|(candidate, _)| *candidate == function) {
                    None => Ok(false),
                    Some((_, index)) if access.object_at(*index) != function.cast() => {
                        Err(RuntimeError::new("Stale script scope function"))
                    }
                    Some(_) => Ok(true),
                }
            }
            ScriptScopeSelection::Resolved(selector) => {
                if object.is_null() || function.is_null() {
                    Err(RuntimeError::new("Null resolved script scope record"))
                } else {
                    let object_index = unsafe { (*object).index };
                    let function_index = unsafe { (*function.cast::<UObject>()).index };
                    if object_index < 0
                        || function_index < 0
                        || access.object_at(object_index) != object
                        || access.object_at(function_index) != function.cast()
                    {
                        Err(RuntimeError::new("Stale resolved script scope record"))
                    } else {
                        SCRIPT_SCOPE_CALLBACK_ACTIVE.with(|active| {
                            active.set(true);
                            let _guard = ScriptScopeActiveGuard;
                            unsafe { selector(access, object, function) }
                        })
                    }
                }
            }
        };
        let result = match selected {
            Ok(true) => {
                script_scope_callback(access, &item, object, function, params, size, ScriptScopePhase::Enter)
            }
            Ok(false) => continue,
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            let resolved = matches!(item.selection, ScriptScopeSelection::Resolved(_))
                || entered.iter().any(|scope| matches!(scope.selection, ScriptScopeSelection::Resolved(_)));
            let cleanup = script_scope_exit(access, &entered, object, function, params, size, false);
            return Err(match cleanup {
                Err(exit) if resolved => error.with_context(&format!("scope exit also failed: {exit}")),
                _ => error,
            });
        }
        entered.push(item);
    }
    Ok(entered)
}
pub(super) fn script_scope_exit(
    access: CoreAccess<'_>,
    entered: &[ScriptScopeObserver],
    object: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
    succeeded: bool,
) -> RuntimeResult<()> {
    let mut failure: Option<RuntimeError> = None;
    let resolved = entered.iter().any(|scope| matches!(scope.selection, ScriptScopeSelection::Resolved(_)));
    for item in entered.iter().rev() {
        if let Err(error) = script_scope_callback(
            access,
            item,
            object,
            function,
            params,
            size,
            ScriptScopePhase::Exit { succeeded },
        ) {
            failure = Some(match failure {
                None => error,
                Some(first) if resolved => {
                    first.with_context(&format!("additional scope exit failed: {error}"))
                }
                Some(first) => first,
            });
        }
    }
    if let Some(error) = failure { Err(error) } else { Ok(()) }
}

#[cfg(any(test, feature = "script-reference"))]
pub(super) fn script_body_binding(
    access: CoreAccess<'_>,
    function: *mut UFunction,
) -> RuntimeResult<Option<ScriptBodyCallback>> {
    SCRIPT_BODY_BINDINGS.with(|slot| {
        for binding in slot.borrow().iter() {
            if let Some((_, index)) = binding.functions.iter().find(|(candidate, _)| *candidate == function) {
                if access.object_at(*index) != function.cast() {
                    return Err(RuntimeError::new("Stale script body replacement"));
                }
                return Ok(Some(binding.callback));
            }
        }
        Ok(None)
    })
}

/// Applies UObject::ProcessEvent's source-ordered entry policy. VM function
/// calls use their separate FFrame dispatch path and must not pass through here.
pub(super) fn accept_vm_event(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    params: *mut c_void,
) -> RuntimeResult<bool> {
    crate::vm_dispatch::accept_event_with(|query| {
        use crate::vm_dispatch::EventEntryQuery::*;
        match query {
            Scriptable => Ok(access.is_scriptable()),
            Probing => unsafe {
                access.is_probing(object, i32::from_ne_bytes((*function.cast::<UObject>()).name))
            },
            PendingKill => unsafe { access.is_pending_kill(object) },
            IndexedNative => Ok(unsafe { (*function).i_native != 0 }),
            NativeFunction => {
                Ok(unsafe { (*function).function_flags } & crate::vm_dispatch::FUNC_NATIVE != 0)
            }
            RemoteConsumed => unsafe { access.process_remote_function(object, function, params) },
        }
    })
}
