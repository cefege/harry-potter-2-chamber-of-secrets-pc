//! Process retail's deferred timeout restore without synthetic input.
//! A failed restore remains pending even if HPConsole later consumes its field.
use hp2_abi::engine::generated::{
    TArrayRaw, UClass, UClient, UConsole, UGameEngine, UObject, UProperty, UViewport,
};
use hp2_core::{
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    name_owner::FindName,
};
use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};

#[derive(Clone)]
struct Pending {
    viewport: usize,
    viewport_index: i32,
    console: usize,
    console_index: i32,
    units: Vec<u32>,
    next_attempt: Instant,
    warned: bool,
    in_flight: bool,
    completed: bool,
}
thread_local! {
    static PENDING: RefCell<Vec<Pending>> = const { RefCell::new(Vec::new()) };
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
}
struct ActiveGuard;
impl Drop for ActiveGuard {
    fn drop(&mut self) {
        ACTIVE.with(|v| v.set(false));
    }
}

type Key = (usize, i32, usize, i32);
fn matches(p: &Pending, key: Key) -> bool {
    (p.viewport, p.viewport_index, p.console, p.console_index) == key
}
fn remember_failure(entries: &mut Vec<Pending>, key: Key, units: Vec<u32>, now: Instant) -> bool {
    if let Some(p) = entries.iter_mut().find(|p| matches(p, key)) {
        p.next_attempt = now + Duration::from_secs(1);
        if p.warned {
            false
        } else {
            p.warned = true;
            true
        }
    } else {
        entries.push(Pending {
            viewport: key.0,
            viewport_index: key.1,
            console: key.2,
            console_index: key.3,
            units,
            next_attempt: now + Duration::from_secs(1),
            warned: true,
            in_flight: false,
            completed: false,
        });
        true
    }
}

/// Resolve an asynchronous window-manager acknowledgement. The next engine
/// tick clears only the matching live console field after a successful restore.
#[cfg(any(test, feature = "native-window"))]
pub(crate) fn complete_resize(viewport: *mut UViewport, success: bool) {
    PENDING.with(|entries| {
        for entry in entries
            .borrow_mut()
            .iter_mut()
            .filter(|entry| entry.viewport == viewport as usize && entry.in_flight)
        {
            entry.in_flight = false;
            entry.completed = success;
            if !success {
                entry.next_attempt = Instant::now() + Duration::from_secs(1);
            }
        }
    });
}

#[cfg(feature = "native-window")]
pub(crate) fn resize_in_flight(viewport: *mut UViewport) -> bool {
    PENDING.with(|entries| {
        entries.borrow().iter().any(|entry| entry.viewport == viewport as usize && entry.in_flight)
    })
}

#[cfg(feature = "native-window")]
pub(crate) fn retry_active() -> bool {
    ACTIVE.with(Cell::get)
}

fn text(value: &TArrayRaw) -> RuntimeResult<Vec<u32>> {
    if value.num < 0 || value.max < value.num || (value.num > 0 && value.data.is_null()) {
        return Err(RuntimeError::new("Invalid deferred resolution string"));
    }
    if value.num <= 1 {
        return Ok(Vec::new());
    }
    let units = unsafe { std::slice::from_raw_parts(value.data.cast::<u32>(), value.num as usize) };
    if units.last() != Some(&0) || units[..units.len() - 1].contains(&0) {
        return Err(RuntimeError::new("Invalid deferred resolution string terminator"));
    }
    Ok(units[..units.len() - 1].to_vec())
}

#[cfg(feature = "native-window-test-support")]
thread_local! {
    static CAPTURED_WARNINGS: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

/// Observe expected rollback warnings without opening a blocking native dialog.
#[cfg(all(feature = "native-window-test-support", feature = "compiled-script-catalog"))]
pub(crate) fn capture_warnings(action: impl FnOnce()) -> Vec<String> {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            CAPTURED_WARNINGS.with(|warnings| *warnings.borrow_mut() = None);
        }
    }
    CAPTURED_WARNINGS.with(|warnings| {
        assert!(warnings.borrow().is_none(), "nested warning capture");
        *warnings.borrow_mut() = Some(Vec::new());
    });
    let _reset = Reset;
    action();
    CAPTURED_WARNINGS.with(|warnings| warnings.borrow_mut().take().unwrap())
}

fn warn(access: CoreAccess<'_>, message: &str) {
    let warning = format!(
        "The previous resolution could not be restored: {message}. The game will retry. Do not exit until the previous resolution is restored."
    );
    if let Ok(category) = access.intern_str("Warning", FindName::Add) {
        let _ = access.emit_log(category, &warning.chars().map(u32::from).collect::<Vec<_>>());
    }
    #[cfg(feature = "native-window-test-support")]
    if CAPTURED_WARNINGS.with(|warnings| {
        if let Some(messages) = warnings.borrow_mut().as_mut() {
            messages.push(warning.clone());
            true
        } else {
            false
        }
    }) {
        return;
    }
    #[cfg(feature = "native-window")]
    {
        let clean = warning.replace('\0', " ");
        if !hp2_platform::message_box::show_error(b"Display settings could not be restored", clean.as_bytes())
            && let Ok(category) = access.intern_str("Warning", FindName::Add)
        {
            let _ = access.emit_log(
                category,
                &"Could not show the display-restore warning".chars().map(u32::from).collect::<Vec<_>>(),
            );
        }
    }
}

/// Retain a failed direct stock rollback, whose script path does not populate
/// `ResTimeOutSettings`. The SDL adapter must call this only for a rollback,
/// not for an ordinary failed SetRes or preview.
#[cfg(feature = "native-window")]
pub(crate) unsafe fn queue_failed_rollback(
    access: CoreAccess<'_>,
    viewport: *mut UViewport,
    settings: &str,
    reason: &str,
) -> RuntimeResult<()> {
    if viewport.is_null() || settings.is_empty() || settings.contains('\0') {
        return Err(RuntimeError::new("Invalid failed resolution rollback"));
    }
    let index = unsafe { (*viewport.cast::<UObject>()).index };
    let console = unsafe { (*viewport).console.cast::<UConsole>() };
    if index < 0 || access.object_at(index) != viewport.cast() || console.is_null() {
        return Err(RuntimeError::new("Failed resolution rollback viewport unavailable"));
    }
    let console_index = unsafe { (*console.cast::<UObject>()).index };
    if console_index < 0
        || access.object_at(console_index) != console.cast()
        || unsafe { (*console).viewport } != viewport.cast()
    {
        return Err(RuntimeError::new("Failed resolution rollback console unavailable"));
    }
    let key = (viewport as usize, index, console as usize, console_index);
    let units = settings.chars().map(u32::from).collect();
    if PENDING.with(|entries| remember_failure(&mut entries.borrow_mut(), key, units, Instant::now())) {
        warn(access, reason);
    }
    Ok(())
}

/// The engine and its client are live for this call. Pending pointers are weak
/// identities and are revalidated against the object table before every use.
pub(crate) unsafe fn process(access: CoreAccess<'_>, engine: *mut UGameEngine) -> RuntimeResult<()> {
    if ACTIVE.with(|v| v.replace(true)) {
        return Ok(());
    }
    let _guard = ActiveGuard;
    let client = unsafe { (*engine).client.cast::<UClient>() };
    if client.is_null() {
        return Ok(());
    }
    let list = unsafe { (*client).viewports };
    if list.num < 0 || list.max < list.num || (list.num > 0 && list.data.is_null()) {
        return Err(RuntimeError::new("Invalid viewport array during deferred resolution"));
    }
    let name: Vec<u32> = "HGame.HPConsole".chars().map(u32::from).collect();
    let Some(class) = (unsafe { access.find_object_by_name(access.native_class("Core.Class")?, &name)? })
    else {
        return Ok(());
    };
    let prop_name = access.intern_str("ResTimeOutSettings", FindName::Find)?;
    let property =
        unsafe { access.find_field(class.cast(), prop_name, access.native_class("Core.StrProperty")?) }
            .cast::<UProperty>();
    if property.is_null() {
        return Ok(());
    }
    let size = std::mem::size_of::<TArrayRaw>();
    let offset = usize::try_from(unsafe { (*property).offset })
        .map_err(|_| RuntimeError::new("Invalid timeout property offset"))?;
    if unsafe { (*property).array_dim } != 1
        || usize::try_from(unsafe { (*property).element_size }).ok() != Some(size)
        || offset
            .checked_add(size)
            .is_none_or(|end| end > unsafe { (*class.cast::<UClass>()).properties_size.max(0) as usize })
    {
        return Err(RuntimeError::new("Invalid timeout property layout"));
    }
    let mut viewports = Vec::new();
    for index in 0..list.num as usize {
        let viewport = unsafe { list.data.cast::<*mut UViewport>().add(index).read() };
        if !viewport.is_null() {
            viewports.push((viewport, unsafe { (*viewport.cast::<UObject>()).index }));
        }
    }
    PENDING.with(|pending| {
        pending.borrow_mut().retain(|p| {
            p.viewport_index >= 0
                && p.console_index >= 0
                && access.object_at(p.viewport_index) as usize == p.viewport
                && access.object_at(p.console_index) as usize == p.console
        })
    });
    for (viewport, index) in viewports {
        if index < 0 || access.object_at(index) != viewport.cast() {
            continue;
        }
        let console = unsafe { (*viewport).console.cast::<UConsole>() };
        if console.is_null()
            || unsafe { (*console).viewport } != viewport.cast()
            || unsafe { (*viewport).actor.is_null() }
            || !unsafe { hp2_core::object_model::is_a(console.cast(), class.cast()) }
        {
            continue;
        }
        let console_index = unsafe { (*console.cast::<UObject>()).index };
        if console_index < 0 || access.object_at(console_index) != console.cast() {
            continue;
        }
        let field = unsafe { access.property_address(console.cast(), property)? }.cast::<TArrayRaw>();
        let value = unsafe { field.read_unaligned() };
        let current = text(&value)?;
        let key = (viewport as usize, index, console as usize, console_index);
        let pending = PENDING.with(|entries| entries.borrow().iter().find(|p| matches(p, key)).cloned());
        let now = Instant::now();
        if pending.as_ref().is_some_and(|pending| pending.in_flight) {
            continue;
        }
        let units = if let Some(pending) = &pending {
            if !pending.completed && now < pending.next_attempt {
                continue;
            }
            pending.units.clone()
        } else {
            if current.is_empty() {
                continue;
            }
            current
        };
        let failure = if pending.as_ref().is_some_and(|pending| pending.completed) {
            None
        } else {
            let mut command: Vec<u32> = "SetRes ".chars().map(u32::from).collect();
            command.extend_from_slice(&units);
            command.push(0);
            let mut reply = Vec::new();
            let result = unsafe {
                crate::camera_owner::exec(access, viewport, command.as_ptr(), &mut |t| {
                    reply.extend_from_slice(t);
                    Ok(())
                })
            };
            let message: String =
                reply.iter().map(|&u| char::from_u32(u).unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
            if matches!(result, Ok(true)) && message == "SetRes pending" {
                PENDING.with(|entries| {
                    let mut entries = entries.borrow_mut();
                    if let Some(entry) = entries.iter_mut().find(|entry| matches(entry, key)) {
                        entry.in_flight = true;
                        entry.completed = false;
                    } else {
                        entries.push(Pending {
                            viewport: key.0,
                            viewport_index: key.1,
                            console: key.2,
                            console_index: key.3,
                            units: units.clone(),
                            next_attempt: now,
                            warned: false,
                            in_flight: true,
                            completed: false,
                        });
                    }
                });
                continue;
            }
            match result {
                Ok(true) if reply.is_empty() => None,
                Ok(true) => Some(message),
                Ok(false) => Some("SetRes was not handled".into()),
                Err(error) => Some(format!("{error}")),
            }
        };
        if let Some(message) = failure {
            let should_warn =
                PENDING.with(|entries| remember_failure(&mut entries.borrow_mut(), key, units, now));
            if should_warn {
                warn(access, &message);
            }
            continue;
        }
        // Dispatch can re-enter code and replace the field or destroy objects.
        // Clear only the exact restore we successfully applied.
        if access.object_at(index) != viewport.cast() || access.object_at(console_index) != console.cast() {
            continue;
        }
        let field = unsafe { access.property_address(console.cast(), property)? }.cast::<TArrayRaw>();
        let mut value = unsafe { field.read_unaligned() };
        if text(&value)? == units {
            let cleared = unsafe { access.write_vm_fstring_result(&mut value, &[]) };
            unsafe {
                field.write_unaligned(value);
            }
            cleared?;
        }
        PENDING.with(|entries| entries.borrow_mut().retain(|p| !matches(p, key)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failure_injection_retains_original_request_throttles_and_warns_once() {
        let key = (10, 1, 20, 2);
        let old: Vec<u32> = "800x600x32".chars().map(u32::from).collect();
        let now = Instant::now();
        let mut entries = Vec::new();
        // The adapter first rejects the restore. A second failure must not
        // replace the original request even if the script field was cleared.
        assert!(remember_failure(&mut entries, key, old.clone(), now));
        assert_eq!(entries[0].units, old);
        assert!(entries[0].next_attempt > now);
        assert!(!remember_failure(&mut entries, key, Vec::new(), now + Duration::from_secs(1)));
        assert_eq!(entries[0].units, old);
        assert_eq!(entries.len(), 1);
        // A confirmed successful dispatch removes the retry, not a failure.
        entries.retain(|p| !matches(p, key));
        assert!(entries.is_empty());
    }
    #[test]
    fn asynchronous_restore_waits_for_acknowledgement() {
        let viewport = 0x1234usize as *mut UViewport;
        PENDING.with(|entries| {
            entries.borrow_mut().push(Pending {
                viewport: viewport as usize,
                viewport_index: 1,
                console: 2,
                console_index: 3,
                units: vec![u32::from('8')],
                next_attempt: Instant::now(),
                warned: false,
                in_flight: true,
                completed: false,
            });
        });
        let before = Instant::now();
        complete_resize(viewport, false);
        PENDING.with(|entries| {
            let entries = entries.borrow();
            assert!(!entries[0].in_flight && !entries[0].completed);
            assert!(entries[0].next_attempt > before);
        });
        PENDING.with(|entries| entries.borrow_mut()[0].in_flight = true);
        complete_resize(viewport, true);
        PENDING.with(|entries| {
            let mut entries = entries.borrow_mut();
            assert!(!entries[0].in_flight && entries[0].completed);
            entries.clear();
        });
    }
}
