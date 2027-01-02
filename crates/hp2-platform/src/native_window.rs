//! Main-thread winit event loop and independent, reentrant window registry.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{CString, c_void};
use std::sync::Arc;
#[cfg(not(target_os = "ios"))]
use std::time::Duration;
pub use winit::event::Event as NativeEvent;
use winit::event::{Event, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::monitor::MonitorHandle;
#[cfg(not(target_os = "ios"))]
use winit::platform::pump_events::EventLoopExtPumpEvents;
use winit::window::{Window, WindowAttributes, WindowId};

// winit has no `pump_events` on iOS: `run_app` drives the game instead. See the module.
#[cfg(target_os = "ios")]
#[path = "mobile/ios_event_loop.rs"]
mod ios_event_loop;
#[cfg(target_os = "ios")]
pub use ios_event_loop::{AppLifecycle, StepOutcome, pump_events, run_app};

#[cfg(target_os = "android")]
pub use winit::platform::android::activity::AndroidApp;
#[cfg(target_os = "android")]
thread_local! {
    /// The activity `android_main` received; the event loop must be built with it.
    static ANDROID_APP: RefCell<Option<AndroidApp>> = const { RefCell::new(None) };
}

/// Records the `AndroidApp` passed to `android_main` so `initialize` can build the
/// event loop for it. Call once on the thread that runs the game, before boot.
#[cfg(target_os = "android")]
pub fn set_android_app(app: AndroidApp) {
    ANDROID_APP.with(|slot| *slot.borrow_mut() = Some(app));
}

/// Ends an Android game process: finishes the activity (so the system does not restart
/// it as a crashed top activity), lets the logcat forwarders drain, then `_exit`s.
/// `std::process::exit` would run the framework's C++ static destructors while its own
/// threads (HWUI's RenderThread) still use them, which aborts the process.
#[cfg(target_os = "android")]
pub fn exit_process(code: i32) -> ! {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    if let Some(app) = ANDROID_APP.with(|slot| slot.borrow().clone())
        && !finish_activity(&app)
    {
        eprintln!("hp2: could not finish the activity");
    }
    std::thread::sleep(Duration::from_millis(250));
    // SAFETY: _exit ends the process without running any further user code.
    unsafe { libc::_exit(code) }
}

/// Calls `Activity.finish()` on `app`'s activity (Java posts it to the UI thread).
/// `android_main`'s thread is attached to the JVM by the activity glue.
#[cfg(target_os = "android")]
fn finish_activity(app: &AndroidApp) -> bool {
    use jni_sys::{JNI_OK, JNI_VERSION_1_6, JNIEnv, JavaVM};
    let vm = app.vm_as_ptr().cast::<JavaVM>();
    let activity = app.activity_as_ptr() as jni_sys::jobject;
    if vm.is_null() || activity.is_null() {
        return false;
    }
    let mut env: *mut c_void = std::ptr::null_mut();
    // SAFETY: `vm` is the process's JavaVM (valid for the process lifetime) and `activity`
    // a global reference `app` keeps alive; each JNI function comes from the VM's own
    // tables and receives the env of this attached thread.
    unsafe {
        if ((**vm).v1_2.GetEnv)(vm, &mut env, JNI_VERSION_1_6) != JNI_OK || env.is_null() {
            return false;
        }
        let env = env.cast::<JNIEnv>();
        let class = ((**env).v1_1.GetObjectClass)(env, activity);
        if class.is_null() {
            return false;
        }
        let method = ((**env).v1_1.GetMethodID)(env, class, c"finish".as_ptr(), c"()V".as_ptr());
        ((**env).v1_1.DeleteLocalRef)(env, class);
        if method.is_null() {
            ((**env).v1_1.ExceptionClear)(env);
            return false;
        }
        ((**env).v1_1.CallVoidMethodA)(env, activity, method, std::ptr::null());
        if ((**env).v1_2.ExceptionCheck)(env) {
            ((**env).v1_1.ExceptionClear)(env);
            return false;
        }
    }
    true
}

pub type EventCallback = unsafe fn(*mut c_void, &NativeEvent<()>) -> i32;
struct Entry {
    window: Arc<Window>,
    flags: u32,
    occluded: bool,
}
thread_local! {
    static LOOP: RefCell<Option<EventLoop<()>>> = const { RefCell::new(None) };
    static ACTIVE: Cell<*const ActiveEventLoop> = const { Cell::new(std::ptr::null()) };
    static PUMPING: Cell<bool> = const { Cell::new(false) };
    static MONITORS: RefCell<Vec<MonitorHandle>> = const { RefCell::new(Vec::new()) };
    static WINDOWS: RefCell<HashMap<usize, Entry>> = RefCell::new(HashMap::new());
    static NEXT: Cell<usize> = const { Cell::new(1) };
    static REDRAW: Cell<Option<fn(WindowId)>> = const { Cell::new(None) };
    static EVENT: Cell<Option<(EventCallback, *mut c_void)>> = const { Cell::new(None) };
    static EVENT_ERROR: Cell<Option<i32>> = const { Cell::new(None) };
    static FRAME: Cell<Option<fn()>> = const { Cell::new(None) };
    static FRAME_WINDOW: Cell<usize> = const { Cell::new(0) };
    static IN_FRAME: Cell<bool> = const { Cell::new(false) };
    static ERROR: RefCell<CString> = RefCell::new(CString::default());
}

#[cfg(not(target_os = "ios"))]
pub fn is_initialized() -> bool {
    LOOP.with(|s| s.borrow().is_some()) || PUMPING.with(Cell::get)
}
#[cfg(target_os = "ios")]
pub use ios_event_loop::{initialize, is_initialized};

#[cfg(not(target_os = "ios"))]
pub fn initialize() -> Result<(), String> {
    if is_initialized() {
        return Ok(());
    }
    let mut builder = EventLoop::builder();
    #[cfg(target_os = "android")]
    {
        use winit::platform::android::EventLoopBuilderExtAndroid;
        let app = ANDROID_APP
            .with(|slot| slot.borrow().clone())
            .ok_or_else(|| "Android event loop needs the AndroidApp from android_main".to_owned())?;
        builder.with_android_app(app);
    }
    #[cfg(target_os = "macos")]
    if crate::background_mode() {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        builder.with_activation_policy(ActivationPolicy::Accessory).with_activate_ignoring_other_apps(false);
    }
    let event_loop = builder.build().map_err(|e| e.to_string())?;
    LOOP.with(|slot| *slot.borrow_mut() = Some(event_loop));
    pump_events();
    #[cfg(target_os = "android")]
    wait_for_android_window();
    Ok(())
}

/// An Android window has a native surface only between winit's `Resumed` and `Suspended`
/// (the activity's `InitWindow`/`TermWindow`); before that its handle is unavailable and
/// every renderer surface fails. The activity usually delivers it within a few frames of
/// start, so the event loop is pumped (through winit, which tracks the resumed state)
/// until it exists.
// MOBILE: a later `Suspended` (app switch, screen off) still removes the surface under
// the running renderer; a shipping build must drop and recreate it on Suspended/Resumed.
#[cfg(target_os = "android")]
fn wait_for_android_window() {
    const LIMIT: Duration = Duration::from_secs(30);
    let Some(app) = ANDROID_APP.with(|slot| slot.borrow().clone()) else { return };
    let start = std::time::Instant::now();
    while app.native_window().is_none() {
        if start.elapsed() > LIMIT {
            eprintln!("hp2: the activity has no native window after {LIMIT:?}; rendering will fail");
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
        pump_events();
    }
}

pub fn set_redraw_callback(callback: Option<fn(WindowId)>) {
    REDRAW.with(|slot| slot.set(callback));
}
pub fn event_error() -> Option<i32> {
    EVENT_ERROR.with(Cell::get)
}
/// Installs an invocation-local event bridge without borrowing its owner across callbacks.
///
/// # Safety
/// `context` must stay valid for every `callback(context, event)` invocation made
/// while `body` runs (events pumped inside `body`), and no Rust borrow of it may be
/// live across those pumps. `callback` must contain native exceptions and report
/// failure through its return value rather than unwinding.
pub unsafe fn with_event_callback<R>(
    context: *mut c_void,
    callback: EventCallback,
    body: impl FnOnce() -> R,
) -> (R, Option<i32>) {
    // SAFETY: the caller's contract covers every pump made while the scope is live.
    let restore = unsafe { EventCallbackScope::enter(context, callback) };
    let result = body();
    let error = restore.error();
    drop(restore);
    (result, error)
}

/// `with_event_callback` as a guard, for hosts whose pumps happen in separate
/// callbacks (the iOS `run_app` driver). Entering installs the bridge and clears the
/// event error; dropping restores the previous bridge and error. Guards must be
/// dropped in reverse order of entry, like the nested closures they replace.
pub struct EventCallbackScope(Option<(EventCallback, *mut c_void)>, Option<i32>);

impl EventCallbackScope {
    /// # Safety
    /// As `with_event_callback`, for every pump made until this guard is dropped.
    pub unsafe fn enter(context: *mut c_void, callback: EventCallback) -> Self {
        let previous = EVENT.with(|slot| slot.replace(Some((callback, context))));
        let previous_error = EVENT_ERROR.with(|slot| slot.replace(None));
        Self(previous, previous_error)
    }

    /// The first failure a callback reported since this scope was entered.
    pub fn error(&self) -> Option<i32> {
        EVENT_ERROR.with(Cell::get)
    }
}

impl Drop for EventCallbackScope {
    fn drop(&mut self) {
        EVENT.with(|slot| slot.set(self.0));
        EVENT_ERROR.with(|slot| slot.set(self.1));
    }
}
pub fn set_frame_callback(callback: Option<fn()>) {
    FRAME.with(|slot| slot.set(callback));
}
pub fn set_frame_window(handle: *mut c_void) {
    FRAME_WINDOW.with(|slot| slot.set(handle as usize));
}

fn frame() {
    if IN_FRAME.with(Cell::get) {
        return;
    }
    if let Some(callback) = FRAME.with(Cell::get) {
        IN_FRAME.with(|guard| guard.set(true));
        callback();
        IN_FRAME.with(|guard| guard.set(false));
    }
}

pub fn request_frame() {
    let handle = FRAME_WINDOW.with(Cell::get) as *mut c_void;
    if is_frame_visible(handle)
        && let Some(window) = window(handle)
    {
        window.request_redraw();
    }
    pump_events();
}

/// Dispatches each native event synchronously. Nested calls do not pump winit again.
#[cfg(not(target_os = "ios"))]
pub fn pump_events() {
    if PUMPING.with(Cell::get) {
        return;
    }
    let Some(mut event_loop) = LOOP.with(|slot| slot.borrow_mut().take()) else { return };
    PUMPING.with(|p| p.set(true));
    #[allow(deprecated)]
    event_loop.pump_events(Some(Duration::ZERO), deliver);
    PUMPING.with(|p| p.set(false));
    LOOP.with(|slot| *slot.borrow_mut() = Some(event_loop));
}

/// One native event through the registry, the event bridge and the frame callback.
/// The desktop pump calls it from winit's callback; the iOS driver calls it while
/// replaying the events `run_app` queued.
fn deliver(event: Event<()>, active: &ActiveEventLoop) {
    if matches!(event, Event::NewEvents(_)) {
        let mut current: Vec<_> = active.available_monitors().collect();
        if let Some(primary) = active.primary_monitor()
            && let Some(index) = current.iter().position(|monitor| *monitor == primary)
        {
            current.swap(0, index);
        }
        MONITORS.with(|monitors| *monitors.borrow_mut() = current);
    }
    ACTIVE.with(|a| a.set(active));
    if let Event::WindowEvent { window_id, event: WindowEvent::Occluded(occluded) } = &event {
        let handle = handle_for_id(*window_id);
        WINDOWS.with(|windows| {
            if let Some(entry) = windows.borrow_mut().get_mut(&(handle as usize)) {
                entry.occluded = *occluded;
            }
        });
    }
    if EVENT_ERROR.with(Cell::get).is_some() {
        ACTIVE.with(|a| a.set(std::ptr::null()));
        return;
    }
    crate::mouse_state::note_event(&event);
    if let Some((callback, context)) = EVENT.with(Cell::get) {
        // SAFETY: with_event_callback keeps the context valid until the pump returns.
        let status = unsafe { callback(context, &event) };
        if status != 0 {
            EVENT_ERROR.with(|slot| slot.set(Some(status)));
            ACTIVE.with(|a| a.set(std::ptr::null()));
            return;
        }
    }
    if let Event::WindowEvent { window_id, event: WindowEvent::RedrawRequested } = &event {
        if let Some(callback) = REDRAW.with(Cell::get) {
            callback(*window_id);
        }
        let handle = handle_for_id(*window_id);
        if !handle.is_null() && handle as usize == FRAME_WINDOW.with(Cell::get) {
            frame();
        }
    }
    if matches!(event, Event::AboutToWait) {
        let handle = FRAME_WINDOW.with(Cell::get) as *mut c_void;
        if !is_frame_visible(handle) {
            frame();
        }
    }
    ACTIVE.with(|a| a.set(std::ptr::null()));
}

/// Releases windows; the event loop remains alive because winit permits only one per process.
pub fn shutdown() {
    crate::mouse_state::window_removed(std::ptr::null_mut());
    let windows = WINDOWS.with(|windows| std::mem::take(&mut *windows.borrow_mut()));
    drop(windows);
}

pub(crate) fn set_error(error: &str) {
    let clean = error.replace('\0', " ");
    ERROR.with(|slot| *slot.borrow_mut() = CString::new(clean).expect("NUL removed from error"));
}
pub fn last_error() -> *const std::ffi::c_char {
    ERROR.with(|slot| slot.borrow().as_ptr())
}

pub(crate) fn create(attributes: WindowAttributes, flags: u32) -> Result<*mut c_void, String> {
    initialize()?;
    #[cfg(windows)]
    let attributes = with_executable_icon(attributes);
    let active = ACTIVE.with(Cell::get);
    // iOS has no owned loop to fall back on: use the running `run_app` callback's.
    #[cfg(target_os = "ios")]
    let active = if active.is_null() { ios_event_loop::handler_active() } else { active };
    let window = if !active.is_null() {
        // SAFETY: active is installed only for the duration of the winit callback.
        unsafe { (&*active).create_window(attributes) }
    } else {
        LOOP.with(|slot| {
            #[allow(deprecated)]
            slot.borrow().as_ref().expect("event loop initialized").create_window(attributes)
        })
    }
    .map_err(|e| e.to_string())?;
    let token = NEXT.with(|next| {
        let id = next.get();
        next.set(id.checked_add(1).expect("window token exhausted"));
        id
    });
    WINDOWS.with(|windows| {
        windows.borrow_mut().insert(token, Entry { window: Arc::new(window), flags, occluded: false });
    });
    Ok(token as *mut c_void)
}

/// Uses the executable's own icon for the title bar and taskbar. `hp2-game`'s build script
/// embeds it as icon group 1; executables without one (tools, tests) keep the system default.
#[cfg(windows)]
fn with_executable_icon(attributes: WindowAttributes) -> WindowAttributes {
    use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
    const ICON_GROUP_ID: u16 = 1;
    if attributes.window_icon.is_some() {
        return attributes;
    }
    match winit::window::Icon::from_resource(ICON_GROUP_ID, None) {
        Ok(icon) => attributes.with_window_icon(Some(icon.clone())).with_taskbar_icon(Some(icon)),
        Err(_) => attributes,
    }
}

pub fn window(handle: *mut c_void) -> Option<Arc<Window>> {
    WINDOWS.with(|windows| windows.borrow().get(&(handle as usize)).map(|entry| Arc::clone(&entry.window)))
}

fn is_frame_visible(handle: *mut c_void) -> bool {
    let entry = WINDOWS.with(|windows| {
        windows
            .borrow()
            .get(&(handle as usize))
            .map(|entry| (Arc::clone(&entry.window), entry.flags, entry.occluded))
    });
    entry
        .is_some_and(|(window, flags, occluded)| !occluded && window.is_visible().unwrap_or(flags & 0x8 == 0))
}
pub fn handle_for_id(id: WindowId) -> *mut c_void {
    WINDOWS.with(|windows| {
        windows
            .borrow()
            .iter()
            .find_map(|(token, entry)| (entry.window.id() == id).then_some(*token as *mut c_void))
            .unwrap_or(std::ptr::null_mut())
    })
}
pub(crate) fn remove(handle: *mut c_void) {
    crate::mouse_state::window_removed(handle);
    let entry = WINDOWS.with(|windows| windows.borrow_mut().remove(&(handle as usize)));
    drop(entry);
}
pub(crate) fn stored_flags(handle: *mut c_void) -> u32 {
    WINDOWS.with(|windows| windows.borrow().get(&(handle as usize)).map_or(0, |entry| entry.flags))
}
pub(crate) fn update_flags(handle: *mut c_void, clear: u32, set: u32) {
    WINDOWS.with(|windows| {
        if let Some(entry) = windows.borrow_mut().get_mut(&(handle as usize)) {
            entry.flags = (entry.flags & !clear) | set;
        }
    });
}
pub fn windows() -> Vec<Arc<Window>> {
    WINDOWS.with(|windows| windows.borrow().values().map(|entry| Arc::clone(&entry.window)).collect())
}

pub fn monitors() -> Vec<MonitorHandle> {
    MONITORS.with(|monitors| monitors.borrow().clone())
}

#[cfg(target_os = "macos")]
pub fn native_view(handle: *mut c_void) -> Option<std::ptr::NonNull<c_void>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let window = window(handle)?;
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::AppKit(handle) => Some(handle.ns_view),
        _ => None,
    }
}
