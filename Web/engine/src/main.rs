use hp2_core::core_access::{CoreAccess, CoreOptions, CoreProcessMode, RuntimeResult};
use hp2_engine::EngineOwner;
use std::path::{Path, PathBuf};
use std::cell::RefCell;
use hp2_abi::engine::generated::{AActor, UGameEngine, UViewport};

mod retail_verify;

struct Session { owner: EngineOwner, engine: *mut UGameEngine }
thread_local! { static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) }; }
const AUDIO_FRAMES: usize = 1024;
thread_local! {
    static PCM: RefCell<[f32; AUDIO_FRAMES * 2]> = const { RefCell::new([0.0; AUDIO_FRAMES * 2]) };
}

struct BrowserLog;
impl log::Log for BrowserLog {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool { true }
    fn log(&self, record: &log::Record<'_>) {
        if record.level() <= log::Level::Warn {
            eprintln!("{} {}: {}", record.level(), record.target(), record.args());
        }
    }
    fn flush(&self) {}
}

fn output(_: CoreAccess<'_>, _: i32, text: &[u32]) -> RuntimeResult<()> {
    let text: String = text.iter().filter_map(|&unit| char::from_u32(unit)).collect();
    println!("{text}");
    Ok(())
}

fn boot() -> RuntimeResult<()> {
    use hp2_core::{lit, unix_identity, unix_text};
    unsafe extern "C" fn allocate(_: *mut std::ffi::c_void, size: usize, out: *mut *mut std::ffi::c_void) -> i32 {
        // SAFETY: the text service provides a writable allocation result slot.
        unsafe { out.write(hp2_core::unix_alloc::system_malloc(size)); }
        0
    }
    unsafe extern "C" fn fatal(_: *mut std::ffi::c_void, _: unix_text::Hp2UnixTextFailure) -> i32 { 1 }
    let services = unix_text::Hp2UnixTextServices { opaque: std::ptr::null_mut(), allocate, fatal };
    // SAFETY: the host created both directories before entering the engine.
    unsafe {
        unix_identity::set_base_dir(&services, lit!("/retail/System").as_ptr().cast())
            .map_err(|_| hp2_core::core_access::RuntimeError::new("Could not publish browser System directory"))?;
        unix_identity::set_user_dir(&services, lit!("/hp2-user").as_ptr().cast())
            .map_err(|_| hp2_core::core_access::RuntimeError::new("Could not publish browser save directory"))?;
    }
    let options = CoreOptions {
        data_root: PathBuf::from("/retail"),
        content_profile: None,
        system_ini: PathBuf::from("/hp2-user/HP.ini"),
        user_ini: PathBuf::from("/hp2-user/User.ini"),
        command_line: vec![0],
        output,
        log_file: None,
    };
    #[cfg(feature = "script-interpreter")]
    let (owner, backend) = (EngineOwner::new_retail_bytecode(options)?, "retail-bytecode");
    #[cfg(not(feature = "script-interpreter"))]
    let (owner, backend) = (EngineOwner::new(options)?, "compiled-rust");
    println!("<HP2_SCRIPT_BACKEND> {backend}");
    let access = owner.access();
    access.initialize_application_system()?;
    if let Some(language) = access.config_get_units(
        &"Engine.Engine".chars().map(u32::from).collect::<Vec<_>>(),
        &"Language".chars().map(u32::from).collect::<Vec<_>>(),
    )? {
        access.set_language(&language)?;
    }
    access.set_process_mode(CoreProcessMode { is_client: true, is_server: true, is_scriptable: true, ..Default::default() });
    let level = unsafe { access.load_package(Path::new("/retail/Maps/startup.unr"), 0)? };
    if level.is_null() {
        return Err(hp2_core::core_access::RuntimeError::new("Startup package did not load"));
    }
    println!("HP2_ENGINE_STARTUP_PACKAGE_LOADED");
    let class = access.native_class("Engine.GameEngine")?;
    // SAFETY: class and transient package belong to the live owner.
    let engine = unsafe {
        access.construct_object(class, access.transient_package(), 0, 0, std::ptr::null_mut())?
    }.cast();
    // SAFETY: this is the live GameEngine owned by `access`.
    unsafe { hp2_engine::game_engine_owner::init(access, engine)?; }
    access.set_running(true);
    // SAFETY: the initialized world and viewport remain owned by this session.
    for _ in 0..4 {
        unsafe { hp2_engine::game_engine_owner::tick(access, engine, 1.0 / 60.0)?; }
    }
    SESSION.with_borrow_mut(|session| *session = Some(Session { owner, engine }));
    println!("HP2_ENGINE_GAME_INITIALIZED");
    Ok(())
}

fn with_session(operation: impl FnOnce(&Session) -> RuntimeResult<()>) -> i32 {
    SESSION.with_borrow(|session| match session.as_ref().map(operation) {
        Some(Ok(())) => 1,
        Some(Err(error)) => { eprintln!("HP2_BROWSER_RUNTIME_FAILED: {error}"); 0 }
        None => 0,
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn hp2_web_frame(delta: f32) -> i32 {
    with_session(|session| {
        // SAFETY: both records are held by this single browser thread.
        unsafe { hp2_engine::game_engine_owner::tick(session.owner.access(), session.engine, delta.clamp(0.0, 0.05)) }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn hp2_web_pointer(x: f32, y: f32) -> i32 {
    with_session(|session| {
        // SAFETY: the published viewport is owned by the live engine session.
        unsafe {
            if let Some(viewport) = (*session.engine).g_viewport.cast::<UViewport>().as_mut() {
                viewport.windows_mouse_x = x;
                viewport.windows_mouse_y = y;
                viewport.set_b_windows_mouse_available(true);
            }
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn hp2_web_key(key: i32, action: i32, delta: f32) -> i32 {
    with_session(|session| {
        // SAFETY: input dispatch stays on the engine thread with a live viewport.
        unsafe {
            let viewport = (*session.engine).g_viewport.cast::<UViewport>();
            hp2_engine::platform_owner::browser_input(session.owner.access(), viewport, key, action, delta)?;
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn hp2_web_audio() -> usize {
    PCM.with_borrow_mut(|pcm| {
        hp2_audio::output::render_browser_pcm(pcm);
        pcm.as_ptr() as usize
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn hp2_web_menu_pointer() -> i32 {
    SESSION.with_borrow(|session| {
        session.as_ref().map_or(1, |session| {
            // SAFETY: the canonical viewport is owned by the session.
            let viewport = unsafe { (*session.engine).g_viewport.cast::<UViewport>().as_ref() };
            i32::from(viewport.is_none_or(|viewport| viewport.b_show_windows_mouse()))
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn hp2_web_player_position() {
    SESSION.with_borrow(|session| {
        if let Some(session) = session.as_ref() {
            // SAFETY: the viewport and its actor are live in this engine session.
            unsafe {
                if let Some(viewport) = (*session.engine).g_viewport.cast::<UViewport>().as_ref()
                    && let Some(actor) = viewport.actor.cast::<AActor>().as_ref()
                {
                    let position = std::ptr::addr_of!(actor.location).read_unaligned();
                    println!("HP2_TEST_POSITION {} {} {}", position.x, position.y, position.z);
                }
            }
        }
    });
}

fn main() {
    // SAFETY: the browser engine is single-threaded and has not started yet.
    unsafe {
        std::env::set_var("HP2_SYNC_SAVE", "1");
    }
    if log::set_logger(&BrowserLog).is_ok() {
        log::set_max_level(log::LevelFilter::Debug);
    }
    if let Err(error) = boot() {
        eprintln!("HP2_BROWSER_BOOT_FAILED: {error}");
        std::process::exit(1);
    }
}
