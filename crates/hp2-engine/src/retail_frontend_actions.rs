//! Retail profile selection and the native game save/travel actions.

use std::{
    cell::Cell,
    fs,
    io::ErrorKind,
    ptr,
    time::{Duration, Instant},
};

use hp2_abi::engine::generated::{AActor, UClient, UConsole, UGameEngine, ULevel, UObject, UViewport};
use hp2_core::core_access::{CoreAccess, RuntimeError, RuntimeResult};

use crate::stock_graphics_menu::{self, Weak};
use crate::ui_vm::{self, V};

#[derive(Clone, Copy)]
enum Destination {
    New(u8),
    Slot(u8),
    Legacy,
}

#[derive(Clone, Copy)]
struct PendingTravel {
    owner: usize,
    engine: Weak,
    console: Weak,
    old_level: Weak,
    old_package: Weak,
    destination: Destination,
    deadline: Instant,
}

thread_local! { static PENDING: Cell<Option<PendingTravel>> = const { Cell::new(None) }; }

fn owner(a: CoreAccess<'_>) -> RuntimeResult<usize> {
    a.owner_context::<crate::core_owner::EngineState>()
        .map(|state| state as *const _ as usize)
        .ok_or_else(|| RuntimeError::new("Retail frontend engine owner is unavailable"))
}

fn validate_slot(slot: u8) -> RuntimeResult<()> {
    if slot >= 6 { Err(RuntimeError::new("Save slot is out of range")) } else { Ok(()) }
}

/// Reports profiles containing saved or other potentially user-owned data.
/// Even a corrupt/empty save needs overwrite confirmation.
pub(crate) fn occupied_slots(a: CoreAccess<'_>) -> RuntimeResult<[bool; 6]> {
    crate::game_save_owner::finish_pending_save(a)?;
    let root = crate::game_init_owner::system_path(a, false)?;
    let mut occupied = [false; 6];
    for (slot, present) in occupied.iter_mut().enumerate() {
        let path = root.join(format!("Slot{slot}"));
        let entries = match fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(RuntimeError::new("Unable to inspect save slot")
                    .with_context(&format!("{}: {error}", path.display())));
            }
        };
        for entry in entries {
            let entry = entry.map_err(|error| {
                RuntimeError::new("Unable to inspect save slot").with_context(&error.to_string())
            })?;
            if entry.file_name() == "cache"
                && entry
                    .file_type()
                    .map_err(|error| {
                        RuntimeError::new("Unable to inspect save cache").with_context(&error.to_string())
                    })?
                    .is_dir()
            {
                let mut cache = fs::read_dir(entry.path()).map_err(|error| {
                    RuntimeError::new("Unable to inspect save cache").with_context(&error.to_string())
                })?;
                if let Some(result) = cache.next() {
                    result.map_err(|error| {
                        RuntimeError::new("Unable to inspect save cache").with_context(&error.to_string())
                    })?;
                    *present = true;
                }
            } else {
                *present = true;
            }
            if *present {
                break;
            }
        }
    }
    Ok(occupied)
}

/// Whether the original unnumbered save contains a nonempty game.
pub(crate) fn has_legacy_save(a: CoreAccess<'_>) -> RuntimeResult<bool> {
    crate::game_save_owner::finish_pending_save(a)?;
    let path = crate::game_init_owner::system_path(a, false)?.join("Save0.usa");
    match fs::metadata(&path) {
        Ok(metadata) if metadata.is_file() => Ok(metadata.len() > 0),
        Ok(_) => {
            Err(RuntimeError::new("Legacy save is not a regular file")
                .with_context(&path.display().to_string()))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(RuntimeError::new("Unable to inspect legacy save")
            .with_context(&format!("{}: {error}", path.display()))),
    }
}

unsafe fn context(
    a: CoreAccess<'_>,
    console: *mut UObject,
) -> RuntimeResult<(*mut UGameEngine, *mut ULevel)> {
    if !unsafe { stock_graphics_menu::is_a(a, console, a.native_class("Engine.Console")?) } {
        return Err(RuntimeError::new("Retail frontend console is unavailable"));
    }
    let viewport = unsafe { (*console.cast::<UConsole>()).viewport.cast::<UViewport>() };
    if !unsafe { stock_graphics_menu::is_a(a, viewport.cast(), a.native_class("Engine.Viewport")?) } {
        return Err(RuntimeError::new("Retail frontend viewport is unavailable"));
    }
    let client = unsafe { (*viewport).outer.cast::<UClient>() };
    if !unsafe { stock_graphics_menu::is_a(a, client.cast(), a.native_class("Engine.Client")?) } {
        return Err(RuntimeError::new("Retail frontend client is unavailable"));
    }
    let engine = unsafe { (*client).engine.cast::<UGameEngine>() };
    if !unsafe { stock_graphics_menu::is_a(a, engine.cast(), a.native_class("Engine.GameEngine")?) } {
        return Err(RuntimeError::new("Retail frontend engine is unavailable"));
    }
    let level = unsafe { (*engine).g_level.cast::<ULevel>() };
    if !stock_graphics_menu::live(a, level.cast()) {
        return Err(RuntimeError::new("Retail frontend level is unavailable"));
    }
    let info = unsafe { crate::package_map_level_owner::level_info(level)? };
    if info.is_null() || unsafe { (*info).next_url.num } > 1 {
        return Err(RuntimeError::new("A level change is already in progress"));
    }
    let pending = PENDING.with(Cell::get);
    if let Some(pending) = pending {
        if pending.owner == owner(a)? && pending.engine.live(a) {
            return Err(RuntimeError::new("A game transition is already in progress"));
        }
        PENDING.with(|state| state.set(None));
    }
    Ok((engine, level))
}

unsafe fn pending(
    a: CoreAccess<'_>,
    console: *mut UObject,
    engine: *mut UGameEngine,
    level: *mut ULevel,
    destination: Destination,
) -> RuntimeResult<PendingTravel> {
    let package = unsafe { (*level.cast::<UObject>()).outer.cast::<UObject>() };
    if !stock_graphics_menu::live(a, package) {
        return Err(RuntimeError::new("Current level package is unavailable"));
    }
    Ok(PendingTravel {
        owner: owner(a)?,
        engine: unsafe { Weak::new(engine.cast()) },
        console: unsafe { Weak::new(console) },
        old_level: unsafe { Weak::new(level.cast()) },
        old_package: unsafe { Weak::new(package) },
        destination,
        deadline: Instant::now() + Duration::from_secs(120),
    })
}

/// Starts a fresh game in a slot whose overwrite was confirmed by the caller.
///
/// # Safety
/// `console` is the live console owned by `a` on the application thread.
pub(crate) unsafe fn new_game(a: CoreAccess<'_>, console: *mut UObject, slot: u8) -> RuntimeResult<()> {
    validate_slot(slot)?;
    let (engine, level) = unsafe { context(a, console)? };
    let pending = unsafe { pending(a, console, engine, level, Destination::New(slot))? };
    crate::game_save_owner::reset_retail_slot(a, slot)?;
    unsafe {
        hp2_core::native_runtime_init::select_save_slot(a, slot)?;
    }
    PENDING.with(|state| state.set(Some(pending)));
    // The former retail launcher started PrivetDr, not the Startup staging map.
    if let Err(error) = unsafe {
        ui_vm::invoke_virtual(
            a,
            console,
            "ChangeLevel",
            &[("lev", V::S("PrivetDr.unr")), ("flag", V::Bool(false))],
            &[],
            ptr::null_mut(),
        )
    } {
        PENDING.with(|state| state.set(None));
        return Err(error);
    }
    Ok(())
}

/// Loads the selected retail profile using the engine's normal LoadGame route.
///
/// # Safety
/// `console` is the live console owned by `a` on the application thread.
pub(crate) unsafe fn load_game(a: CoreAccess<'_>, console: *mut UObject, slot: u8) -> RuntimeResult<()> {
    validate_slot(slot)?;
    let (engine, level) = unsafe { context(a, console)? };
    crate::game_save_owner::finish_pending_save(a)?;
    let path = crate::game_init_owner::system_path(a, false)?.join(format!("Slot{slot}")).join("Save0.usa");
    let metadata = fs::metadata(&path).map_err(|error| {
        RuntimeError::new("Unable to inspect selected save")
            .with_context(&format!("{}: {error}", path.display()))
    })?;
    // The custom wasm64 Emscripten target's Rust stat layout does not match
    // the SDK's file-size field. Read the length through the open file instead.
    #[cfg(target_os = "emscripten")]
    let length = {
        use std::io::{Seek, SeekFrom};
        fs::File::open(&path).and_then(|mut file| file.seek(SeekFrom::End(0))).map_err(|error| {
            RuntimeError::new("Unable to measure selected save")
                .with_context(&format!("{}: {error}", path.display()))
        })?
    };
    #[cfg(not(target_os = "emscripten"))]
    let length = metadata.len();
    if !metadata.is_file() || length == 0 {
        return Err(RuntimeError::new("Selected save slot has no loadable save"));
    }
    unsafe {
        hp2_core::native_runtime_init::select_save_slot(a, slot)?;
    }
    let pending = unsafe { pending(a, console, engine, level, Destination::Slot(slot))? };
    unsafe { issue_load(a, console, pending) }
}

/// Loads the original unnumbered profile without moving or copying its files.
///
/// # Safety
/// `console` is the live console owned by `a` on the application thread.
pub(crate) unsafe fn load_legacy(a: CoreAccess<'_>, console: *mut UObject) -> RuntimeResult<()> {
    let (engine, level) = unsafe { context(a, console)? };
    if !has_legacy_save(a)? {
        return Err(RuntimeError::new("Legacy save is empty"));
    }
    unsafe {
        hp2_core::native_runtime_init::select_legacy_save_context(a)?;
    }
    let pending = unsafe { pending(a, console, engine, level, Destination::Legacy)? };
    unsafe { issue_load(a, console, pending) }
}

unsafe fn issue_load(a: CoreAccess<'_>, console: *mut UObject, pending: PendingTravel) -> RuntimeResult<()> {
    PENDING.with(|state| state.set(Some(pending)));
    let handled = unsafe {
        crate::console_owner::exec_command(a, console.cast(), hp2_core::lit!("LoadGame 0").as_ptr())
    };
    let handled = match handled {
        Ok(value) => value,
        Err(error) => {
            PENDING.with(|state| state.set(None));
            return Err(error);
        }
    };
    if !handled {
        PENDING.with(|state| state.set(None));
        return Err(RuntimeError::new("LoadGame command was not handled"));
    }
    Ok(())
}

/// Finishes the covered transition after the destination player is live.
///
/// # Safety
/// `engine` is the live canonical game engine on its application thread.
pub(crate) unsafe fn tick(a: CoreAccess<'_>, engine: *mut UGameEngine) -> RuntimeResult<()> {
    let Some(pending) = PENDING.with(Cell::get) else {
        return Ok(());
    };
    if pending.owner != owner(a)?
        || !pending.engine.live(a)
        || pending.engine.p != engine.cast()
        || !pending.console.live(a)
    {
        PENDING.with(|state| state.set(None));
        return Err(RuntimeError::new("Game transition owner was replaced during travel"));
    }
    if Instant::now() >= pending.deadline {
        PENDING.with(|state| state.set(None));
        return Err(RuntimeError::new("Game transition timed out"));
    }
    let level = unsafe { (*engine).g_level.cast::<ULevel>() };
    if !stock_graphics_menu::live(a, level.cast()) {
        return Ok(());
    }
    let info = unsafe { crate::package_map_level_owner::level_info(level)? };
    if info.is_null() {
        return Ok(());
    }
    let package = unsafe { (*level.cast::<UObject>()).outer.cast::<UObject>() };
    let old_world = pending.old_level.live(a)
        && pending.old_level.p == level.cast()
        && pending.old_package.live(a)
        && pending.old_package.p == package;
    if old_world {
        if unsafe { (*info).next_url.num } > 1 {
            return Ok(());
        }
        PENDING.with(|state| state.set(None));
        return Err(RuntimeError::new("Game travel did not start"));
    }
    if matches!(pending.destination, Destination::New(_)) {
        let name = unsafe { a.object_path_text(level.cast())? };
        let name: String = name.into_iter().take_while(|&ch| ch != 0).filter_map(char::from_u32).collect();
        if !name.eq_ignore_ascii_case("PrivetDr.MyLevel") {
            PENDING.with(|state| state.set(None));
            return Err(RuntimeError::new("New game reached an unexpected level").with_context(&name));
        }
    }
    if !unsafe { (*info).b_begun_play() } {
        return Ok(());
    }
    let client = unsafe { (*engine).client.cast::<UClient>() };
    if client.is_null() {
        return Ok(());
    }
    let viewports = unsafe { (*client).viewports };
    if viewports.num <= 0 {
        return Ok(());
    }
    if viewports.max < viewports.num || viewports.data.is_null() {
        PENDING.with(|state| state.set(None));
        return Err(RuntimeError::new("Invalid new game viewport array"));
    }
    let viewport = unsafe { viewports.data.cast::<*mut UViewport>().read_unaligned() };
    if viewport.is_null() {
        return Ok(());
    }
    let pawn = unsafe { (*viewport).actor.cast::<AActor>() };
    if !unsafe { stock_graphics_menu::is_a(a, pawn.cast(), a.native_class("Engine.PlayerPawn")?) }
        || unsafe { (*pawn).x_level } != level.cast()
    {
        return Ok(());
    }
    let selected = crate::game_init_owner::system_path(a, true)?;
    let root = crate::game_init_owner::system_path(a, false)?;
    let expected = match pending.destination {
        Destination::New(slot) | Destination::Slot(slot) => root.join(format!("Slot{slot}")),
        Destination::Legacy => root,
    };
    if selected != expected {
        PENDING.with(|state| state.set(None));
        return Err(RuntimeError::new("Save slot changed during travel"));
    }
    let book = unsafe { stock_graphics_menu::object(a, pending.console.p, "menuBook")? };
    if !stock_graphics_menu::live(a, book) {
        PENDING.with(|state| state.set(None));
        return Err(RuntimeError::new("Game transition book is unavailable"));
    }
    PENDING.with(|state| state.set(None));
    if matches!(pending.destination, Destination::New(_)) {
        unsafe {
            crate::game_tick::set_player_queued_save(pawn.cast(), 1);
        }
    }
    unsafe {
        stock_graphics_menu::boolean(a, book, "bGamePlaying", true)?;
        ui_vm::invoke(a, book, "CloseBook", &[], &[], ptr::null_mut())?;
    }
    Ok(())
}

/// Discards pending state when the game engine shuts down.
pub(crate) fn clear_pending() {
    PENDING.with(|state| state.set(None));
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp2_core::core_access::{CoreOptions, CoreOwner};

    #[test]
    fn profile_discovery_and_confirmed_reset_preserve_other_slots() {
        let root =
            std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"))
                .join(format!("retail-profile-{}", std::process::id()));
        fs::create_dir_all(root.join("System")).unwrap();
        fs::write(root.join("System/Default.ini"), "[Core.System]\nPaths=../System/*.u\nPaths=../Maps/*.unr\nPaths=../Textures/*.utx\nPaths=../Sounds/*.uax\nPaths=../Music/*.umx\nPaths=../Save/*.usa\n").unwrap();
        fs::write(root.join("System/DefUser.ini"), "").unwrap();
        let saves = root.join("Save");
        fs::create_dir_all(saves.join("Slot0/cache")).unwrap();
        fs::create_dir_all(saves.join("Slot1/cache")).unwrap();
        fs::create_dir_all(saves.join("Slot2/cache")).unwrap();
        fs::write(saves.join("Save0.usa"), b"legacy").unwrap();
        fs::write(saves.join("Entry_pa.usa"), b"legacy actors").unwrap();
        fs::write(saves.join("Slot1/notes.txt"), b"keep this").unwrap();
        fs::write(saves.join("Slot1/Save0.usa"), b"slot one").unwrap();
        fs::write(saves.join("Slot1/Save0.usa.bak"), b"backup").unwrap();
        fs::write(saves.join("Slot1/cache/state_pa.usa"), b"persistent").unwrap();
        fs::write(saves.join("Slot2/Save0.usa"), b"").unwrap();
        let core = CoreOwner::new(CoreOptions {
            content_profile: None,
            data_root: root.clone(),
            system_ini: root.join("System/Default.ini"),
            user_ini: root.join("System/DefUser.ini"),
            command_line: Vec::new(),
            output: |_, _, _| Ok(()),
            log_file: None,
        })
        .unwrap();
        let a = core.access();
        let system = a.system().unwrap();
        let units: Vec<u32> = saves.to_str().unwrap().chars().map(u32::from).chain([0]).collect();
        unsafe {
            a.assign_fstring(ptr::addr_of_mut!((*system).save_path), &units).unwrap();
        }
        unsafe {
            a.assign_fstring(ptr::addr_of_mut!((*system).save_slot_path), &units).unwrap();
        }
        let paths = unsafe { ptr::addr_of!((*system).paths).read_unaligned() };
        assert!(paths.num >= 6 && !paths.data.is_null());
        let entries = paths.data.cast::<hp2_abi::engine::generated::TArrayRaw>();
        let glob: Vec<u32> =
            saves.join("*.usa").to_str().unwrap().chars().map(u32::from).chain([0]).collect();
        unsafe {
            a.assign_fstring(entries.add(5), &glob).unwrap();
        }
        let before: Vec<Vec<u32>> = (0..5)
            .map(|index| {
                let value = unsafe { entries.add(index).read_unaligned() };
                unsafe { std::slice::from_raw_parts(value.data.cast::<u32>(), value.num as usize) }.to_vec()
            })
            .collect();
        unsafe {
            hp2_core::native_runtime_init::select_save_slot(a, 2).unwrap();
        }
        assert_eq!(crate::game_init_owner::system_path(a, true).unwrap(), saves.join("Slot2"));
        unsafe {
            hp2_core::native_runtime_init::select_legacy_save_context(a).unwrap();
        }
        assert_eq!(crate::game_init_owner::system_path(a, true).unwrap(), saves);
        for (index, expected) in before.iter().enumerate() {
            let value = unsafe { entries.add(index).read_unaligned() };
            assert_eq!(
                unsafe { std::slice::from_raw_parts(value.data.cast::<u32>(), value.num as usize) },
                expected
            );
        }
        assert!(has_legacy_save(a).unwrap());
        assert_eq!(occupied_slots(a).unwrap(), [false, true, true, false, false, false]);
        assert!(validate_slot(6).is_err());
        assert!(crate::game_save_owner::reset_retail_slot(a, 6).is_err());
        crate::game_save_owner::reset_retail_slot(a, 1).unwrap();
        assert_eq!(occupied_slots(a).unwrap(), [false, true, true, false, false, false]);
        assert_eq!(fs::read(saves.join("Slot1/notes.txt")).unwrap(), b"keep this");
        assert!(!saves.join("Slot1/Save0.usa").exists());
        assert!(!saves.join("Slot1/Save0.usa.bak").exists());
        assert!(!saves.join("Slot1/cache/state_pa.usa").exists());
        assert_eq!(fs::read(saves.join("Slot2/Save0.usa")).unwrap(), b"");
        assert_eq!(fs::read(saves.join("Save0.usa")).unwrap(), b"legacy");
        assert_eq!(fs::read(saves.join("Entry_pa.usa")).unwrap(), b"legacy actors");
        assert!(has_legacy_save(a).unwrap());
        assert!(saves.join("Slot0/cache").is_dir());
        {
            #[cfg(unix)]
            use std::os::unix::fs::symlink as symlink_dir;
            #[cfg(windows)]
            use std::os::windows::fs::symlink_dir;
            symlink_dir(saves.join("Slot2"), saves.join("Slot3")).unwrap();
            assert!(crate::game_save_owner::reset_retail_slot(a, 3).is_err());
            assert_eq!(fs::read(saves.join("Slot2/Save0.usa")).unwrap(), b"");
        }
        core.shutdown().unwrap();
    }
}
