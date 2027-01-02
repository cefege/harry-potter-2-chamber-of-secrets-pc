//! Connect stock script scopes to the SDL resolution preview transaction.
use hp2_abi::engine::generated::{
    TArrayRaw, UBoolProperty, UClass, UConsole, UFunction, UObject, UProperty, UViewport,
};
use hp2_core::{
    ScriptScopePhase,
    core_access::{CoreAccess, RuntimeError, RuntimeResult},
    name_owner::FindName,
};
use std::cell::RefCell;

use crate::camera_owner::sdl_display_exec as backend;
use crate::stock_resolution_lifecycle::{self, Event};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Yes,
    No,
    Timeout,
}
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Confirm,
    FinishRollback,
    Rollback,
}
fn answer(result: &[u32], yes: &[u32], timeout: bool) -> Answer {
    if timeout {
        Answer::Timeout
    } else if !result.is_empty() && !yes.is_empty() && result == yes {
        Answer::Yes
    } else {
        Answer::No
    }
}
fn finish(answer: Answer, succeeded: bool) -> Outcome {
    match answer {
        Answer::Yes if succeeded => Outcome::Confirm,
        Answer::No => Outcome::FinishRollback,
        _ => Outcome::Rollback,
    }
}
fn complete(
    action: Outcome,
    confirm: impl FnOnce() -> RuntimeResult<()>,
    finish_rollback: impl FnOnce() -> RuntimeResult<()>,
    rollback: impl FnOnce() -> RuntimeResult<()>,
) -> RuntimeResult<()> {
    match action {
        Outcome::Confirm => confirm(),
        Outcome::FinishRollback => finish_rollback(),
        Outcome::Rollback => rollback(),
    }
}
fn parse_setres(text: &str) -> RuntimeResult<Option<(i32, i32)>> {
    let (verb, args) = text.trim().split_once(char::is_whitespace).unwrap_or((text.trim(), ""));
    if !verb.eq_ignore_ascii_case("SetRes") {
        return Ok(None);
    }
    let parts: Vec<_> = args.trim().split(['x', 'X']).collect();
    let (width, height, depth) = if parts.len() == 3 {
        (parts[0].parse::<i32>().ok(), parts[1].parse::<i32>().ok(), parts[2].parse::<i32>().ok())
    } else {
        (None, None, None)
    };
    let (Some(width), Some(height), Some(depth)) = (width, height, depth) else {
        return Err(RuntimeError::new("Invalid stock SetRes"));
    };
    if width <= 0 || height <= 0 || depth <= 0 {
        return Err(RuntimeError::new("Invalid stock SetRes dimensions"));
    }
    Ok(Some((width, height)))
}
enum Frame {
    Ignore,
    Settings {
        viewport: *mut UViewport,
        viewport_index: i32,
        begun: bool,
    },
    Done {
        viewport: *mut UViewport,
        viewport_index: i32,
        answer: Answer,
        console: *mut UObject,
        console_index: i32,
        timeout_before: Vec<u32>,
        old_settings: Vec<u32>,
    },
}
thread_local! {
    static FRAMES: RefCell<Vec<Frame>> = const { RefCell::new(Vec::new()) };
    static TIMEOUTS: RefCell<Vec<(*mut UViewport, i32, usize)>> = const { RefCell::new(Vec::new()) };
}
fn live(a: CoreAccess<'_>, object: *mut UObject) -> bool {
    !object.is_null() && a.contains_object(object)
}
unsafe fn property(
    a: CoreAccess<'_>,
    object: *mut UObject,
    name: &str,
    kind: &str,
    width: usize,
) -> RuntimeResult<(*mut UProperty, *mut u8)> {
    if !live(a, object) {
        return Err(RuntimeError::new("Resolution transaction object is not live"));
    }
    let class = unsafe { (*object).class.cast::<UClass>() };
    let p = unsafe { a.find_field(class.cast(), a.intern_str(name, FindName::Find)?, a.native_class(kind)?) }
        .cast::<UProperty>();
    if p.is_null() {
        return Err(RuntimeError::new("Resolution transaction property missing"));
    }
    let offset = usize::try_from(unsafe { (*p).offset })
        .map_err(|_| RuntimeError::new("Resolution transaction property offset"))?;
    if unsafe { (*p).array_dim != 1 || (*p).element_size as usize != width }
        || offset.checked_add(width).is_none_or(|n| n > unsafe { (*class).properties_size.max(0) as usize })
    {
        return Err(RuntimeError::new("Resolution transaction property layout"));
    }
    Ok((p, unsafe { a.property_address(object, p)? }.cast()))
}
unsafe fn object(a: CoreAccess<'_>, owner: *mut UObject, name: &str) -> RuntimeResult<*mut UObject> {
    let (_, p) =
        unsafe { property(a, owner, name, "Core.ObjectProperty", std::mem::size_of::<*mut UObject>())? };
    Ok(unsafe { p.cast::<*mut UObject>().read_unaligned() })
}
unsafe fn string(a: CoreAccess<'_>, owner: *mut UObject, name: &str) -> RuntimeResult<Vec<u32>> {
    let (_, p) = unsafe { property(a, owner, name, "Core.StrProperty", std::mem::size_of::<TArrayRaw>())? };
    let v = unsafe { p.cast::<TArrayRaw>().read_unaligned() };
    if v.num < 0 || v.max < v.num || v.num > 4096 || (v.num > 0 && v.data.is_null()) {
        return Err(RuntimeError::new("Invalid resolution transaction string"));
    }
    if v.num == 0 {
        return Ok(Vec::new());
    }
    let units = unsafe { std::slice::from_raw_parts(v.data.cast::<u32>(), v.num as usize) };
    if units.last() != Some(&0) || units[..units.len() - 1].contains(&0) {
        return Err(RuntimeError::new("Invalid resolution transaction string terminator"));
    }
    Ok(units[..units.len() - 1].to_vec())
}
unsafe fn boolean(a: CoreAccess<'_>, owner: *mut UObject, name: &str) -> RuntimeResult<bool> {
    let (p, data) = unsafe { property(a, owner, name, "Core.BoolProperty", 4)? };
    let mask = unsafe { (*p.cast::<UBoolProperty>()).bit_mask };
    if mask.count_ones() != 1 {
        return Err(RuntimeError::new("Invalid resolution transaction boolean"));
    }
    Ok(unsafe { data.cast::<u32>().read_unaligned() } & mask != 0)
}
unsafe fn page_viewport(
    a: CoreAccess<'_>,
    page: *mut UObject,
) -> RuntimeResult<(*mut UViewport, *mut UObject)> {
    let root = unsafe { object(a, page, "Root")? };
    let console = unsafe { object(a, root, "Console")? };
    if !live(a, console)
        || !unsafe { hp2_core::object_model::is_a(console.cast(), a.native_class("Engine.Console")?.cast()) }
    {
        return Err(RuntimeError::new("Resolution page console unavailable"));
    }
    let viewport = unsafe { (*console.cast::<UConsole>()).viewport.cast::<UViewport>() };
    if !live(a, viewport.cast())
        || unsafe { (*viewport).console.cast::<UObject>() } != console
        || !unsafe {
            hp2_core::object_model::is_a(viewport.cast(), a.native_class("SDLDrv.SDLViewport")?.cast())
        }
    {
        return Err(RuntimeError::new("Resolution page viewport unavailable"));
    }
    Ok((viewport, console))
}
fn owner_id(a: CoreAccess<'_>) -> RuntimeResult<usize> {
    a.owner_context::<crate::core_owner::EngineState>()
        .map(|owner| owner as *const _ as usize)
        .ok_or_else(|| RuntimeError::new("Resolution engine owner unavailable"))
}
fn viewport_live(a: CoreAccess<'_>, viewport: *mut UViewport, index: i32) -> bool {
    index >= 0 && a.object_at(index) == viewport.cast()
}
fn warn(a: CoreAccess<'_>, text: &str) {
    if let Ok(name) = a.intern_str("Warning", FindName::Add) {
        let _ = a.emit_log(
            name,
            &format!("Resolution transaction: {text}").chars().map(u32::from).collect::<Vec<_>>(),
        );
    }
}

/// Called immediately before viewport command dispatch. Only a SetRes issued
/// inside this exact page's SettingsChanged scope can begin a transaction.
pub(crate) unsafe fn before_command(
    a: CoreAccess<'_>,
    viewport: *mut UViewport,
    command: *const u32,
) -> RuntimeResult<()> {
    let eligible = FRAMES.with(|frames| matches!(frames.borrow().last(), Some(Frame::Settings { viewport: p, viewport_index: i, begun: false }) if *p == viewport && viewport_live(a, *p, *i)));
    if !eligible {
        return Ok(());
    }
    let mut units = Vec::new();
    for i in 0..4096 {
        let c = unsafe { command.add(i).read() };
        if c == 0 {
            break;
        }
        units.push(c);
    }
    let Some(text) = units.iter().copied().map(char::from_u32).collect::<Option<String>>() else {
        return Err(RuntimeError::new("Invalid stock resolution command"));
    };
    let Some((width, height)) = parse_setres(&text)? else {
        return Ok(());
    };
    unsafe {
        backend::begin_preview(a, viewport, width, height)?;
    }
    FRAMES.with(|frames| {
        if let Some(Frame::Settings { begun, .. }) = frames.borrow_mut().last_mut() {
            *begun = true;
        }
    });
    Ok(())
}

pub(crate) unsafe fn callback(
    a: CoreAccess<'_>,
    page: *mut UObject,
    f: *mut UFunction,
    params: *const u8,
    size: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    match phase {
        ScriptScopePhase::Enter => {
            let event = unsafe { stock_resolution_lifecycle::classify(a, page, f, params, size)? };
            let frame = match event {
                Some(Event::SettingsChanged) => {
                    if !unsafe { boolean(a, page, "bInitialized")? } {
                        Frame::Ignore
                    } else {
                        let (viewport, _) = unsafe { page_viewport(a, page)? };
                        Frame::Settings {
                            viewport,
                            viewport_index: unsafe { (*viewport.cast::<UObject>()).index },
                            begun: false,
                        }
                    }
                }
                Some(Event::WindowDone { window }) => {
                    let confirm = unsafe { object(a, page, "ConfirmSettings")? };
                    if window.is_null() || window != confirm || !live(a, window) {
                        Frame::Ignore
                    } else {
                        let (viewport, console) = unsafe { page_viewport(a, page)? };
                        if !backend::preview_pending(viewport) {
                            Frame::Ignore
                        } else {
                            let result = unsafe { string(a, window, "Result")? };
                            let timeout = unsafe { boolean(a, window, "bClosedFromTick")? };
                            let button1 = unsafe { object(a, window, "button1")? };
                            let yes = if live(a, button1) {
                                unsafe { string(a, button1, "Text")? }
                            } else {
                                Vec::new()
                            };
                            let answer = answer(&result, &yes, timeout);
                            let timeout_before = unsafe { string(a, console, "ResTimeOutSettings")? };
                            let old_settings = unsafe { string(a, page, "OldSettings")? };
                            if matches!(answer, Answer::No) {
                                unsafe {
                                    backend::arm_rollback(a, viewport)?;
                                }
                            }
                            Frame::Done {
                                viewport,
                                viewport_index: unsafe { (*viewport.cast::<UObject>()).index },
                                answer,
                                console,
                                console_index: unsafe { (*console).index },
                                timeout_before,
                                old_settings,
                            }
                        }
                    }
                }
                None => Frame::Ignore,
            };
            FRAMES.with(|frames| frames.borrow_mut().push(frame));
            Ok(())
        }
        ScriptScopePhase::Exit { succeeded } => {
            let frame = FRAMES
                .with(|frames| frames.borrow_mut().pop())
                .ok_or_else(|| RuntimeError::new("Unbalanced resolution lifecycle scope"))?;
            match frame {
                Frame::Settings { viewport, viewport_index, begun: true }
                    if !succeeded
                        && viewport_live(a, viewport, viewport_index)
                        && backend::preview_pending(viewport) =>
                {
                    if let Err(e) = unsafe { backend::rollback_preview(a, viewport) } {
                        warn(a, &format!("preview cleanup: {e}"));
                    }
                }
                Frame::Done {
                    viewport,
                    viewport_index,
                    answer,
                    console,
                    console_index,
                    timeout_before,
                    old_settings,
                } if viewport_live(a, viewport, viewport_index) => {
                    if matches!(answer, Answer::Timeout)
                        && console_index >= 0
                        && a.object_at(console_index) == console.cast()
                    {
                        // The stock timeout path writes a deferred SetRes. Our
                        // backend owns the restore and any retry; preserve any
                        // unrelated earlier deferred request.
                        if unsafe { string(a, console, "ResTimeOutSettings")? } == old_settings {
                            let (_, p) = unsafe {
                                property(
                                    a,
                                    console,
                                    "ResTimeOutSettings",
                                    "Core.StrProperty",
                                    std::mem::size_of::<TArrayRaw>(),
                                )?
                            };
                            let mut value = unsafe { p.cast::<TArrayRaw>().read_unaligned() };
                            let units: Vec<crate::params::TChar> =
                                timeout_before.iter().map(|&unit| unit as crate::params::TChar).collect();
                            let result = unsafe { a.write_vm_fstring_result(&mut value, &units) };
                            unsafe {
                                p.cast::<TArrayRaw>().write_unaligned(value);
                            }
                            result?;
                        }
                    }
                    // Timeout originates inside AfterPaint. Defer the actual
                    // resize to the next post-tick safe point, like stock.
                    if matches!(answer, Answer::Timeout) {
                        let key = (viewport, viewport_index, owner_id(a)?);
                        TIMEOUTS.with(|pending| {
                            let mut pending = pending.borrow_mut();
                            if !pending.contains(&key) {
                                pending.push(key);
                            }
                        });
                    } else {
                        let result = complete(
                            finish(answer, succeeded),
                            || unsafe { backend::confirm_preview(a, viewport) },
                            || unsafe { backend::finish_rollback(a, viewport) },
                            || unsafe { backend::rollback_preview(a, viewport) },
                        );
                        // The backend already attempted rollback and owns its
                        // retry queue when confirmation fails. Do not retry it
                        // synchronously or disturb that pending state here.
                        if let Err(e) = result {
                            warn(a, &format!("completion: {e}"));
                        }
                    }
                }
                _ => {}
            }
            Ok(())
        }
    }
}

/// Drain timeout restores only after the game tick, never from Paint.
pub(crate) unsafe fn process_timeouts(a: CoreAccess<'_>) {
    let Ok(owner) = owner_id(a) else {
        return;
    };
    let pending = TIMEOUTS.with(|slot| {
        let mut slot = slot.borrow_mut();
        let mut pending = Vec::new();
        slot.retain(|&(viewport, index, entry_owner)| {
            if entry_owner == owner {
                pending.push((viewport, index));
                false
            } else {
                true
            }
        });
        pending
    });
    for (viewport, index) in pending {
        if viewport_live(a, viewport, index)
            && backend::preview_pending(viewport)
            && let Err(error) = unsafe { backend::rollback_preview(a, viewport) }
        {
            warn(a, &format!("timeout rollback: {error}"));
        }
    }
}

#[cfg(any(test, feature = "native-window-test-support"))]
pub mod tests {
    #[cfg(any(test, feature = "compiled-script-catalog"))]
    use super::*;
    #[cfg(all(feature = "native-window-test-support", feature = "compiled-script-catalog"))]
    use std::ptr;
    #[test]
    fn command_parser_only_begins_on_valid_setres() {
        assert_eq!(parse_setres("GetCurrentRes").unwrap(), None);
        assert_eq!(parse_setres("SetRes 1920x1080x32").unwrap(), Some((1920, 1080)));
        assert!(parse_setres("SetRes 0x720x32").is_err());
        assert!(parse_setres("SetRes 1280x720").is_err());
    }
    #[test]
    fn failed_confirmation_keeps_backend_retry_queued_without_second_rollback() {
        use std::cell::Cell;
        let confirms = Cell::new(0);
        let rollbacks = Cell::new(0);
        let queued = Cell::new(false);
        let result = complete(
            Outcome::Confirm,
            || {
                confirms.set(confirms.get() + 1);
                queued.set(true);
                Err(RuntimeError::new("injected save and rollback failure"))
            },
            || {
                rollbacks.set(rollbacks.get() + 1);
                Ok(())
            },
            || {
                rollbacks.set(rollbacks.get() + 1);
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(confirms.get(), 1);
        assert_eq!(rollbacks.get(), 0);
        assert!(queued.get(), "backend retry remains queued");
    }
    #[test]
    fn stock_outcomes_have_one_backend_finish_path() {
        let yes = [89, 101, 115];
        let no = [78, 111];
        assert_eq!(answer(&yes, &yes, false), Answer::Yes);
        assert_eq!(answer(&no, &yes, false), Answer::No);
        assert_eq!(answer(&[], &yes, true), Answer::Timeout);
        assert_eq!(answer(&[63], &yes, false), Answer::No);
        assert_eq!(finish(Answer::Yes, true), Outcome::Confirm);
        assert_eq!(finish(Answer::Yes, false), Outcome::Rollback);
        assert_eq!(finish(Answer::No, true), Outcome::FinishRollback);
        assert_eq!(finish(Answer::No, false), Outcome::FinishRollback);
        assert_eq!(finish(Answer::Timeout, true), Outcome::Rollback);
    }
    #[cfg(all(feature = "native-window-test-support", feature = "compiled-script-catalog"))]
    pub fn retail_timeout_scope_restores_deferred_request_after_script_error() {
        use hp2_abi::engine::generated::{UClient, USDLViewport};
        use hp2_core::core_access::{CoreOptions, CoreProcessMode};
        use std::{
            cell::Cell,
            fs,
            path::{Path, PathBuf},
        };
        thread_local! {
            static FAIL_FUNCTION: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
        }
        fn fail_settings_load(
            _: CoreAccess<'_>,
            observation: hp2_core::core_access::VmObservation,
        ) -> RuntimeResult<()> {
            let function = match observation {
                hp2_core::core_access::VmObservation::FunctionEnter { function, .. }
                | hp2_core::core_access::VmObservation::CompiledCall {
                    phase: hp2_core::core_access::CompiledCallPhase::FunctionEnter,
                    function,
                    ..
                } => function,
                _ => return Ok(()),
            };
            if FAIL_FUNCTION.with(Cell::get) == function {
                return Err(RuntimeError::new("retail resolution nested load failure"));
            }
            Ok(())
        }
        fn copy_tree(source: &Path, destination: &Path) {
            fs::create_dir_all(destination).unwrap();
            for entry in fs::read_dir(source).unwrap() {
                let entry = entry.unwrap();
                let target = destination.join(entry.file_name());
                if entry.file_type().unwrap().is_dir() {
                    copy_tree(&entry.path(), &target);
                } else {
                    fs::copy(entry.path(), target).unwrap();
                }
            }
        }
        let source = PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("retail root"));
        let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact root"))
            .join(format!("resolution-callback-{}", std::process::id()));
        assert!(!root.exists());
        copy_tree(&source.join("System"), &root.join("System"));
        for dir in ["Maps", "Textures", "Sounds", "Music"] {
            let path = source.join(dir);
            if path.is_dir() {
                crate::fixture_assets::stage(fs::canonicalize(path).unwrap(), root.join(dir)).unwrap();
            }
        }
        let ini = root.join("System/Default.ini");
        let owner = crate::EngineOwner::new(CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: ini.clone(),
            user_ini: root.join("System/DefUser.ini"),
            command_line: vec![],
            output: |_, _, _| Ok(()),
            log_file: None,
        })
        .unwrap();
        let a = owner.access();
        a.set_process_mode(CoreProcessMode {
            is_client: true,
            is_server: true,
            is_editor: true,
            is_scriptable: true,
            lazy_load: false,
        });
        unsafe {
            for package in ["Engine.u", "HGame.u"] {
                a.load_package(&root.join("System").join(package), 1).unwrap();
            }
            let make = |name: &str| {
                let path: Vec<u32> = name.chars().map(u32::from).chain([0]).collect();
                let class = a
                    .static_load_class(a.native_class("Core.Object").unwrap(), ptr::null_mut(), &path, 2)
                    .unwrap();
                assert!(!class.is_null(), "missing retail class {name}");
                a.construct_object(class, a.transient_package(), 0, 0, ptr::null_mut()).unwrap()
            };
            hp2_platform::native_window::initialize().expect("native event loop");
            let window = hp2_platform::window_lifecycle::create_window(777, 555, 0x8);
            assert!(!window.is_null(), "native test window");
            let client = make("SDLDrv.SDLClient").cast::<UClient>();
            (*client).windowed_viewport_x = 1024;
            (*client).windowed_viewport_y = 768;
            let viewport = a
                .construct_object(
                    a.native_class("SDLDrv.SDLViewport").unwrap(),
                    client.cast(),
                    0,
                    0,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<USDLViewport>();
            (*viewport).sdl_window = window.cast();
            let console = make("HGame.HPConsole").cast::<UConsole>();
            (*console).viewport = viewport.cast();
            (*viewport).base.console = console.cast();
            let page = make("HGame.FESoundVideoPage");
            let root_window = make("UWindow.UWindowRootWindow");
            let confirmation = make("HGame.HPMessageBox");
            let unrelated = make("HGame.HPMessageBox");
            let set_object = |object, name, value| {
                let (_, field) =
                    property(a, object, name, "Core.ObjectProperty", std::mem::size_of::<*mut UObject>())
                        .unwrap();
                field.cast::<*mut UObject>().write_unaligned(value);
            };
            let set_text = |object, name, value: &str| {
                let (_, field) =
                    property(a, object, name, "Core.StrProperty", std::mem::size_of::<TArrayRaw>()).unwrap();
                let units: Vec<u32> = value.chars().map(u32::from).chain([0]).collect();
                a.assign_fstring(field.cast(), &units).unwrap();
            };
            set_object(page, "Root", root_window);
            set_object(root_window, "Console", console.cast());
            set_object(page, "ConfirmSettings", confirmation);
            set_text(page, "OldSettings", "777x555x32");
            set_text(console.cast(), "ResTimeOutSettings", "earlier-unrelated-request");
            set_text(confirmation, "Result", "");
            let (p, field) = property(a, confirmation, "bClosedFromTick", "Core.BoolProperty", 4).unwrap();
            let bits = field.cast::<u32>();
            bits.write_unaligned(bits.read_unaligned() | (*p.cast::<UBoolProperty>()).bit_mask);
            let load = a
                .find_object_function_by_name(
                    page,
                    a.intern_str("LoadAvailableSettings", FindName::Find).unwrap(),
                    false,
                )
                .unwrap();
            let done = a
                .find_object_function_by_name(
                    page,
                    a.intern_str("WindowDone", FindName::Find).unwrap(),
                    false,
                )
                .unwrap();
            assert!(!load.is_null() && !done.is_null());
            let argument = a
                .find_field(
                    done.cast(),
                    a.intern_str("W", FindName::Find).unwrap(),
                    a.native_class("Core.ObjectProperty").unwrap(),
                )
                .cast::<UProperty>();
            assert!(!argument.is_null());
            let invoke = |sender: *mut UObject| {
                let n = usize::from((*done).parms_size);
                let mut params = vec![0u64; n.div_ceil(8)];
                params
                    .as_mut_ptr()
                    .cast::<u8>()
                    .add((*argument).offset as usize)
                    .cast::<*mut UObject>()
                    .write_unaligned(sender);
                a.execute_event(page, done, params.as_mut_ptr().cast(), ptr::null_mut())
            };
            let before = fs::read(&ini).unwrap();
            backend::begin_preview(a, viewport.cast(), 800, 600).unwrap();
            let guard =
                stock_resolution_lifecycle::install(a, callback).unwrap().expect("real transaction scope");
            invoke(unrelated).unwrap();
            assert_eq!(
                string(a, console.cast(), "ResTimeOutSettings").unwrap(),
                "earlier-unrelated-request".chars().map(u32::from).collect::<Vec<_>>()
            );
            FAIL_FUNCTION.with(|slot| slot.set(load));
            a.set_vm_observer(Some(fail_settings_load));
            let error = invoke(confirmation).unwrap_err().to_string();
            a.set_vm_observer(None);
            FAIL_FUNCTION.with(|slot| slot.set(ptr::null_mut()));
            assert!(error.contains("retail resolution nested load failure"), "{error}");
            // Stock wrote OldSettings before its failing nested load. The real
            // scope must restore the earlier deferred request even on failure.
            assert_eq!(
                string(a, console.cast(), "ResTimeOutSettings").unwrap(),
                "earlier-unrelated-request".chars().map(u32::from).collect::<Vec<_>>()
            );
            assert_eq!(object(a, page, "ConfirmSettings").unwrap(), confirmation);
            assert_eq!(fs::read(&ini).unwrap(), before);
            assert_eq!(((*client).windowed_viewport_x, (*client).windowed_viewport_y), (1024, 768));
            let key =
                (viewport.cast::<UViewport>(), (*viewport.cast::<UObject>()).index, owner_id(a).unwrap());
            TIMEOUTS.with(|pending| assert_eq!(pending.borrow().as_slice(), &[key]));
            assert!(
                backend::preview_pending(viewport.cast()),
                "rollback must wait for the post-tick safe point"
            );
            // Removing the actual scope leaves the stock partial effect intact.
            drop(guard);
            a.set_vm_observer(Some(fail_settings_load));
            FAIL_FUNCTION.with(|slot| slot.set(load));
            let error = invoke(confirmation).unwrap_err().to_string();
            a.set_vm_observer(None);
            FAIL_FUNCTION.with(|slot| slot.set(ptr::null_mut()));
            assert!(error.contains("retail resolution nested load failure"), "{error}");
            assert_eq!(
                string(a, console.cast(), "ResTimeOutSettings").unwrap(),
                "777x555x32".chars().map(u32::from).collect::<Vec<_>>()
            );
            (*console).viewport = ptr::null_mut();
            (*viewport).base.console = ptr::null_mut();
            (*viewport).sdl_window = ptr::null_mut();
            hp2_platform::window_lifecycle::destroy_window(window);
        }
        owner.shutdown().unwrap();
        hp2_platform::native_window::shutdown();
    }
}
