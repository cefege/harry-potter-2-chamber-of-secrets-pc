//! Typed Core operations for the shared `UGameEngine::SaveGame` policy.

use crate::game_save::SaveGameOps;

use hp2_abi::FVector;
use hp2_abi::engine::generated::{
    AActor, ALevelInfo, AMover, TArrayRaw, UGameEngine, ULevel, UObject, UProperty,
};
use hp2_core::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use hp2_core::name_owner::FindName;
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    fs,
    path::{Path, PathBuf},
    ptr,
};

struct CoreSaveGameOps<'a> {
    access: CoreAccess<'a>,
    slow_task: RefCell<Option<hp2_core::runtime_globals::SlowTaskScope>>,
    /// A forked save child must not touch the GPU or the shared UI task state, so it skips
    /// the "Saving" progress screen and the slow-task scope.
    quiet: bool,
    package_saved: Cell<bool>,
    /// Threaded save (see `threaded`): the slot position whose package is serialized to
    /// memory; its publication, hub-file step and persistent cache copy are deferred.
    buffered: Option<i32>,
    job: RefCell<Option<threaded::WriterJob>>,
}

impl<'a> CoreSaveGameOps<'a> {
    fn new(access: CoreAccess<'a>) -> Self {
        Self {
            access,
            slow_task: RefCell::new(None),
            quiet: false,
            package_saved: Cell::new(false),
            buffered: None,
            job: RefCell::new(None),
        }
    }

    #[cfg(unix)]
    fn quiet(access: CoreAccess<'a>) -> Self {
        Self { quiet: true, ..Self::new(access) }
    }

    /// Like a forked child's operations (no progress screen or slow task, as the fork
    /// parent shows neither) but on the live game: only the file publication moves.
    fn buffered(access: CoreAccess<'a>, position: i32) -> Self {
        Self { quiet: true, buffered: Some(position), ..Self::new(access) }
    }

    fn level(&self, engine: *mut c_void) -> RuntimeResult<*mut ULevel> {
        if engine.is_null() {
            return Err(RuntimeError::new("Null canonical UGameEngine"));
        }
        let level = unsafe { (*engine.cast::<UGameEngine>()).g_level.cast::<ULevel>() };
        if level.is_null() {
            return Err(RuntimeError::new("SaveGame requires a canonical ULevel"));
        }
        Ok(level)
    }

    fn level_info(&self, engine: *mut c_void) -> RuntimeResult<*mut ALevelInfo> {
        let level = self.level(engine)?;
        let info = unsafe { crate::package_map_level_owner::level_info(level)? };
        if info.is_null() {
            return Err(RuntimeError::new("SaveGame level has no canonical ALevelInfo"));
        }
        Ok(info)
    }

    fn field(&self, object: *mut UObject, field: &str) -> RuntimeResult<*mut u8> {
        if object.is_null() {
            return Err(RuntimeError::new("Null canonical object for SaveGame field"));
        }
        let name = self.access.intern_str(field, FindName::Find)?;
        let property_class = self.access.native_class("Property")?;
        let class = unsafe { ptr::addr_of!((*object).class).read_unaligned().cast() };
        let property = unsafe { self.access.find_field(class, name, property_class) }.cast::<UProperty>();
        if property.is_null() {
            return Err(RuntimeError::new("SaveGame reflected field is missing").with_context(field));
        }
        let offset = unsafe { ptr::addr_of!((*property).offset).read_unaligned() };
        let offset = usize::try_from(offset)
            .map_err(|_| RuntimeError::new("Invalid SaveGame reflected field offset").with_context(field))?;
        Ok(unsafe { object.cast::<u8>().add(offset) })
    }

    fn slot_path(&self) -> RuntimeResult<PathBuf> {
        crate::game_init_owner::system_path(self.access, true)
    }

    fn output_path(&self, out: *mut u32, filename: &str) -> RuntimeResult<()> {
        let path = self.slot_path()?.join(filename);
        // SaveGame's source-local TCHAR filename buffers are 256 units.
        unsafe { write_wide_path(out, &path) }
    }

    fn create_save_directory(&self, slot: bool) -> RuntimeResult<()> {
        let path = crate::game_init_owner::system_path(self.access, slot)?;
        // GFileManager::MakeDirectory(path, 0) reports failure as a boolean; the
        // source ignores that result and lets the subsequent save operation fail.
        let _ = fs::create_dir(path);
        Ok(())
    }

    fn log(&self, message: &str) -> RuntimeResult<()> {
        let category = self.access.intern_str("Log", FindName::Add)?;
        let units = message.chars().map(u32::from).collect::<Vec<_>>();
        self.access.emit_log(category, &units)
    }
}

unsafe fn write_wide_path(out: *mut u32, path: &Path) -> RuntimeResult<()> {
    if out.is_null() {
        return Err(RuntimeError::new("Null SaveGame filename buffer"));
    }
    let text = path.to_string_lossy();
    let mut length = 0;
    for character in text.chars() {
        if length + 1 >= crate::game_save::PATH_CAPACITY {
            return Err(RuntimeError::new("SaveGame filename exceeds TCHAR buffer capacity"));
        }
        unsafe {
            out.add(length).write_unaligned(u32::from(character));
        }
        length += 1;
    }
    unsafe {
        out.add(length).write_unaligned(0);
    }
    Ok(())
}

pub(crate) unsafe fn path_from_wide(text: *const u32) -> RuntimeResult<PathBuf> {
    if text.is_null() {
        return Err(RuntimeError::new("Null SaveGame path"));
    }
    let mut path = String::new();
    for index in 0..crate::game_save::PATH_CAPACITY {
        let unit = unsafe { text.add(index).read_unaligned() };
        if unit == 0 {
            return Ok(PathBuf::from(path));
        }
        path.push(char::from_u32(unit).ok_or_else(|| RuntimeError::new("Invalid UTF-32 SaveGame path"))?);
    }
    Err(RuntimeError::new("Unterminated SaveGame path"))
}

impl crate::game_save::SaveGameOps for CoreSaveGameOps<'_> {
    type Error = RuntimeError;

    unsafe fn make_dir_save_path(&self) -> RuntimeResult<()> {
        self.create_save_directory(false)
    }
    unsafe fn make_dir_save_slot_path(&self) -> RuntimeResult<()> {
        self.create_save_directory(true)
    }

    unsafe fn format_slot_file(&self, out: *mut u32, position: i32) -> RuntimeResult<()> {
        self.output_path(out, &format!("Save{position}.usa"))
    }

    unsafe fn debugf_saving(&self, filename: *const u32) -> RuntimeResult<()> {
        let path = unsafe { path_from_wide(filename)? };
        self.log(&format!("Saving game... filename: {}", path.display()))
    }

    unsafe fn level_info_set_action(&self, engine: *mut c_void, action: i32) -> RuntimeResult<()> {
        let info = self.level_info(engine)?;
        unsafe {
            ptr::addr_of_mut!((*info).level_action).write_unaligned(action as u8);
        }
        Ok(())
    }

    unsafe fn paint_progress(&self, engine: *mut c_void) -> RuntimeResult<()> {
        if self.quiet {
            return Ok(());
        }
        unsafe { crate::game_engine_owner::paint_progress(self.access, engine.cast()) }
    }

    unsafe fn begin_slow_task_saving(&self) -> RuntimeResult<()> {
        if self.quiet {
            return Ok(());
        }
        let mut task = self
            .slow_task
            .try_borrow_mut()
            .map_err(|_| RuntimeError::new("SaveGame slow-task state reentered"))?;
        if task.is_some() {
            return Err(RuntimeError::new("SaveGame slow task is already active"));
        }
        // SAFETY: canonical Exec and package operations run on the application thread.
        *task = Some(unsafe { hp2_core::runtime_globals::slow_task_scope() });
        Ok(())
    }

    unsafe fn level_has_brush_tracker(&self, engine: *mut c_void) -> RuntimeResult<i32> {
        let level = self.level(engine)?;
        Ok(i32::from(!unsafe { ptr::addr_of!((*level).brush_tracker).read_unaligned() }.is_null()))
    }

    unsafe fn level_delete_brush_tracker(&self, engine: *mut c_void) -> RuntimeResult<()> {
        unsafe { crate::dynbsp_owner::destroy(self.access, self.level(engine)?) }
    }

    unsafe fn level_cleanup_destroyed(&self, engine: *mut c_void) -> RuntimeResult<()> {
        unsafe { crate::level_lifecycle_owner::cleanup_destroyed(self.access, self.level(engine)?) }
    }

    unsafe fn level_save_package(&self, engine: *mut c_void, filename: *const u32) -> RuntimeResult<i32> {
        let level = self.level(engine)?;
        let path = unsafe { path_from_wide(filename)? };
        let outer = unsafe { ptr::addr_of!((*level).base.base.outer).read_unaligned().cast::<UObject>() };
        if let Some(position) = self.buffered {
            // Same serialization and live-state effects as below; the writer thread then
            // keeps the `.bak`, publishes the bytes and runs the hub-file step in that order.
            let bytes = unsafe { self.access.save_package_to_memory(outer, level.cast(), 0, &path, None)? };
            let hub_levels = unsafe { self.level_info_hub_stack_level(engine)? };
            *self.job.try_borrow_mut().map_err(|_| RuntimeError::new("SaveGame writer job reentered"))? =
                Some(threaded::WriterJob { bytes, path, slot_dir: self.slot_path()?, position, hub_levels });
            // Nothing is committed yet: skip the in-line hub-file step.
            return Ok(0);
        }
        // Keep the previous good save as `<slot>.bak` before this save replaces it.
        crate::save_slot_recovery::preserve_previous(&path);
        let saved = unsafe { self.access.save_package(outer, level.cast(), 0, &path, None)? };
        self.package_saved.set(saved);
        Ok(i32::from(saved))
    }

    unsafe fn level_info_hub_stack_level(&self, engine: *mut c_void) -> RuntimeResult<i32> {
        let info = self.level_info(engine)?;
        let field = self.field(info.cast(), "HubStackLevel")?;
        Ok(unsafe { field.cast::<i32>().read_unaligned() })
    }

    unsafe fn format_game_file(&self, out: *mut u32, index: i32) -> RuntimeResult<()> {
        self.output_path(out, &game_file_name(index))
    }

    unsafe fn format_save_hub_file(&self, out: *mut u32, position: i32, index: i32) -> RuntimeResult<()> {
        self.output_path(out, &save_hub_file_name(position, index))
    }

    unsafe fn file_copy(&self, first: *const u32, second: *const u32) -> RuntimeResult<()> {
        let first = unsafe { path_from_wide(first)? };
        let second = unsafe { path_from_wide(second)? };
        file_copy_paths(&first, &second);
        Ok(())
    }

    unsafe fn file_size(&self, filename: *const u32) -> RuntimeResult<i32> {
        let path = unsafe { path_from_wide(filename)? };
        Ok(file_size_path(&path))
    }

    unsafe fn file_delete(&self, filename: *const u32) -> RuntimeResult<()> {
        let path = unsafe { path_from_wide(filename)? };
        let _ = fs::remove_file(path);
        Ok(())
    }

    unsafe fn level_actor_count(&self, engine: *mut c_void) -> RuntimeResult<i32> {
        unsafe { crate::level_owner::actor_count(self.level(engine)?) }
    }

    unsafe fn level_actor(&self, engine: *mut c_void, index: i32) -> RuntimeResult<*mut c_void> {
        let level = self.level(engine)?;
        let count = unsafe { crate::level_owner::actor_count(level)? };
        if index < 0 || index >= count {
            return Err(RuntimeError::new("SaveGame actor index is out of range"));
        }
        Ok(unsafe { crate::level_owner::actor_at(level, index) }.cast())
    }

    unsafe fn actor_is_mover(&self, actor: *mut c_void) -> RuntimeResult<i32> {
        if actor.is_null() {
            return Ok(0);
        }
        let class = self.access.native_class("Engine.Mover")?;
        Ok(i32::from(unsafe { hp2_core::object_model::is_a(actor, class.cast()) }))
    }

    unsafe fn mover_reset_saved_pos(&self, actor: *mut c_void) -> RuntimeResult<()> {
        if actor.is_null() {
            return Err(RuntimeError::new("Null mover in SaveGame"));
        }
        unsafe {
            ptr::addr_of_mut!((*actor.cast::<AMover>()).saved_pos).write_unaligned(FVector {
                x: -1.0,
                y: -1.0,
                z: -1.0,
            });
        }
        Ok(())
    }

    unsafe fn level_new_brush_tracker(&self, engine: *mut c_void) -> RuntimeResult<()> {
        unsafe { crate::dynbsp_owner::initialize(self.access, self.level(engine)?) }
    }

    unsafe fn end_slow_task(&self) -> RuntimeResult<()> {
        if self.quiet {
            return Ok(());
        }
        let mut task = self
            .slow_task
            .try_borrow_mut()
            .map_err(|_| RuntimeError::new("SaveGame slow-task state reentered"))?;
        let scope = task.take().ok_or_else(|| RuntimeError::new("SaveGame slow task is not active"))?;
        drop(scope);
        Ok(())
    }

    unsafe fn gcache_flush(&self) -> RuntimeResult<()> {
        crate::render_owner::flush_cache(self.access)
    }

    unsafe fn save_persistent_actor_cache(&self) -> RuntimeResult<()> {
        // A threaded save copies the cache when its writer is reaped, after the slot commit,
        // as the blocking save does. Everything that changes the cache reaps first.
        if self.buffered.is_some() {
            return Ok(());
        }
        hp2_core::native_runtime_init::save_persistent_cache(self.access)
    }
}

fn game_file_name(index: i32) -> String {
    format!("Game{index}.usa")
}

fn save_hub_file_name(position: i32, index: i32) -> String {
    format!("Save{position}{index}.usa")
}

/// The native callback passes (Src, Dest) directly to GFileManager::Copy, whose API is
/// (Dest, Src); preserve that source argument ordering: `second` is copied over `first`.
fn file_copy_paths(first: &Path, second: &Path) {
    let _ = fs::copy(second, first);
}

fn file_size_path(path: &Path) -> i32 {
    fs::metadata(path).map(|metadata| i32::try_from(metadata.len()).unwrap_or(-1)).unwrap_or(-1)
}

/// Creates the two source SaveGame directories, ignoring ordinary filesystem
/// failure just as `GFileManager::MakeDirectory` returns an unchecked boolean.
pub(crate) fn make_save_directories(access: CoreAccess<'_>) -> RuntimeResult<()> {
    let ops = CoreSaveGameOps::new(access);
    ops.create_save_directory(false)?;
    ops.create_save_directory(true)
}

/// Returns `SaveSlotPath/Save<position>.usa` in NUL-terminated UTF-32.
pub(crate) fn slot_filename(access: CoreAccess<'_>, position: i32) -> RuntimeResult<Vec<u32>> {
    let ops = CoreSaveGameOps::new(access);
    let mut buffer = [0u32; crate::game_save::PATH_CAPACITY];
    unsafe {
        ops.format_slot_file(buffer.as_mut_ptr(), position)?;
    }
    let length = buffer
        .iter()
        .position(|unit| *unit == 0)
        .ok_or_else(|| RuntimeError::new("Unterminated SaveGame filename"))?;
    Ok(buffer[..=length].to_vec())
}

/// Parses an Exec slot with the Core `wcstol` implementation used by `appAtoi`.
///
/// # Safety
/// `text` is NUL-terminated canonical UTF-32 command-tail storage.
pub(crate) unsafe fn app_atoi(text: *const u32) -> RuntimeResult<i32> {
    if text.is_null() {
        return Err(RuntimeError::new("Null appAtoi input"));
    }
    unsafe { hp2_core::ansi::atoi_checked(text.cast()) }
        .map_err(|value| RuntimeError::new("Save slot exceeds INT range").with_context(&value.to_string()))
}

/// Returns the canonical `ALevelInfo::LevelEnterText` FString for persistent actor saving.
///
/// # Safety
/// `info` is a live canonical LevelInfo record with initialized reflected properties.
pub(crate) unsafe fn level_enter_text(
    access: CoreAccess<'_>,
    info: *mut ALevelInfo,
) -> RuntimeResult<*const u32> {
    static EMPTY: [u32; 1] = [0];
    let ops = CoreSaveGameOps::new(access);
    let field = ops.field(info.cast(), "LevelEnterText")?;
    let text = unsafe { field.cast::<TArrayRaw>().read_unaligned() };
    if text.num < 0 || text.max < text.num || (text.num > 0 && text.data.is_null()) {
        return Err(RuntimeError::new("Invalid canonical LevelEnterText FString"));
    }
    if text.num == 0 {
        return Ok(EMPTY.as_ptr());
    }
    let units = unsafe { std::slice::from_raw_parts(text.data.cast::<u32>(), text.num as usize) };
    if units.last() != Some(&0) {
        return Err(RuntimeError::new("Canonical LevelEnterText FString is not NUL-terminated"));
    }
    Ok(text.data.cast())
}

/// Converts a checked UTF-32 filename to the human-readable form used by Exec logs.
pub(crate) fn filename_text(filename: &[u32]) -> RuntimeResult<String> {
    let mut text = String::with_capacity(filename.len().saturating_sub(1));
    for &unit in filename.iter().take_while(|&&unit| unit != 0) {
        text.push(char::from_u32(unit).ok_or_else(|| RuntimeError::new("Invalid UTF-32 SaveGame filename"))?);
    }
    Ok(text)
}

/// Resolves a script file beneath Engine's configured SaveSlotPath using the
/// same System-relative base as the canonical save-game path operations.
pub(crate) fn save_slot_file_path(access: CoreAccess<'_>, leaf: &Path) -> RuntimeResult<PathBuf> {
    let system = access.system()?;
    let raw = unsafe { ptr::addr_of!((*system).save_slot_path).read_unaligned() };
    if raw.num < 0 || raw.max < raw.num || (raw.num > 0 && raw.data.is_null()) {
        return Err(RuntimeError::new("Invalid canonical SaveSlotPath FString"));
    }
    let mut path = if raw.num == 0 { PathBuf::new() } else { unsafe { path_from_wide(raw.data.cast())? } };
    // FString's path operator appends the right operand verbatim; unlike
    // PathBuf::push, an absolute-looking leaf never replaces a nonempty base.
    if !path.as_os_str().is_empty() && !path.as_os_str().as_encoded_bytes().ends_with(b"/") {
        path.as_mut_os_string().push("/");
    }
    path.as_mut_os_string().push(leaf.as_os_str());
    Ok(if path.is_absolute() { path } else { access.data_root().join("System").join(path) })
}

/// Runs the complete shared save policy with canonical Core-owned operations.
///
/// # Safety
/// `engine` is a live canonical `UGameEngine` record.
pub(crate) unsafe fn save_game(
    access: CoreAccess<'_>,
    engine: *mut UGameEngine,
    position: i32,
) -> RuntimeResult<()> {
    if engine.is_null() {
        return Err(RuntimeError::new("Null canonical UGameEngine"));
    }
    let mut timing = save_perf::Timing::start(position);
    finish_pending_save(access)?;
    timing.mark(save_perf::Phase::WaitPrevious);
    let mode = select_save_mode(
        std::env::var_os("HP2_SYNC_SAVE").is_some(),
        std::env::var_os("HP2_SAVE_MODE").as_deref(),
        FORK_AVAILABLE,
        THREAD_AVAILABLE,
    );
    unsafe {
        save_with_events(access, engine, &mut timing, |timing| match mode {
            #[cfg(unix)]
            SaveMode::Fork => {
                timing.set_mode("fork");
                forked::save_game(access, engine, position)
            }
            SaveMode::Thread => {
                timing.set_mode("thread");
                threaded::save_game(access, engine, position)
            }
            _ => save_game_sync(access, engine, position),
        })
    }
}

/// How `SAVEGAME` writes the slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveMode {
    /// The blocking save.
    Sync,
    /// A forked copy-on-write child writes it (`forked`).
    Fork,
    /// Serialized to memory on the game thread, written by a thread (`threaded`).
    Thread,
}

/// macOS and Linux fork; iOS and Android may not (the browser's fork fails at run time and
/// falls back to the blocking save, as before).
const FORK_AVAILABLE: bool = cfg!(unix) && hp2_platform::background_save_fork_allowed();
/// Platforms that cannot fork write on a thread, except the browser (no threads there).
const THREAD_AVAILABLE: bool = !cfg!(target_family = "wasm");
// macOS/Linux keep the fork default; Windows, iOS and Android get the writer thread.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const _: () = assert!(FORK_AVAILABLE && THREAD_AVAILABLE);
#[cfg(any(windows, target_os = "ios", target_os = "android"))]
const _: () = assert!(!FORK_AVAILABLE && THREAD_AVAILABLE);

/// `HP2_SYNC_SAVE` (any value) forces the blocking save. `HP2_SAVE_MODE=thread` selects the
/// threaded save where forking is the default (a test and diagnosis switch); other values
/// are ignored. Otherwise: fork where available, else the threaded save, else blocking.
fn select_save_mode(sync: bool, requested: Option<&std::ffi::OsStr>, fork: bool, thread: bool) -> SaveMode {
    if sync {
        return SaveMode::Sync;
    }
    if requested == Some(std::ffi::OsStr::new("thread")) {
        return SaveMode::Thread;
    }
    if fork {
        SaveMode::Fork
    } else if thread {
        SaveMode::Thread
    } else {
        SaveMode::Sync
    }
}

/// Script state must enter the snapshot before `fork`, not just the child's copy.
/// PostSaveGame returns the parent to gameplay; the separate commit/reap path owns
/// the success notification and must never report an uncommitted background save.
unsafe fn save_with_events(
    access: CoreAccess<'_>,
    engine: *mut UGameEngine,
    timing: &mut save_perf::Timing,
    save: impl FnOnce(&mut save_perf::Timing) -> RuntimeResult<bool>,
) -> RuntimeResult<()> {
    unsafe {
        save_actor_event(access, engine, "PreSaveGame")?;
    }
    timing.mark(save_perf::Phase::PreEvents);
    let committed = save(timing)?;
    timing.mark(save_perf::Phase::Serialize);
    unsafe {
        save_actor_event(access, engine, "PostSaveGame")?;
    }
    timing.mark(save_perf::Phase::PostEvents);
    if committed {
        crate::save_notification::notify(access);
    }
    timing.report(access, committed);
    Ok(())
}

/// `HP2_FRAME_TIMING=1` save timing: one `<HP2_PERF> save_game` engine-log line per save with
/// the phases the game stalls for, like `load_map`'s profile. `mode` is `sync` (the browser
/// always, or `HP2_SYNC_SAVE=1`), `fork` (macOS/Linux background save: `serialize` is the fork
/// plus the parent's state updates), `thread` (Windows, iOS, Android or `HP2_SAVE_MODE=thread`:
/// `serialize` is the in-memory serialization) or `retry` (the foreground save after a failed
/// background save). Each reaped background child or writer thread is also reported
/// (`<HP2_PERF> save_background`). Timing only observes: it changes no save step, order or result.
mod save_perf {
    use hp2_core::core_access::CoreAccess;
    use std::sync::LazyLock;
    use std::time::{Duration, Instant};

    static ENABLED: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("HP2_FRAME_TIMING").as_deref() == Some(std::ffi::OsStr::new("1")));

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum Phase {
        WaitPrevious,
        PreEvents,
        Serialize,
        PostEvents,
    }

    impl Phase {
        fn key(self) -> &'static str {
            match self {
                Phase::WaitPrevious => "wait_previous_ms",
                Phase::PreEvents => "pre_events_ms",
                Phase::Serialize => "serialize_ms",
                Phase::PostEvents => "post_events_ms",
            }
        }
    }

    /// Phase clock for one save; inert unless `HP2_FRAME_TIMING=1`.
    pub(super) struct Timing {
        clock: Option<(Instant, Instant)>,
        mode: &'static str,
        slot: i32,
        phases: Vec<(Phase, Duration)>,
    }

    impl Timing {
        pub(super) fn start(slot: i32) -> Self {
            Self::with_mode(slot, "sync")
        }

        pub(super) fn with_mode(slot: i32, mode: &'static str) -> Self {
            let now = Instant::now();
            Self { clock: ENABLED.then_some((now, now)), mode, slot, phases: Vec::new() }
        }

        pub(super) fn set_mode(&mut self, mode: &'static str) {
            self.mode = mode;
        }

        /// Ends `phase` now.
        pub(super) fn mark(&mut self, phase: Phase) {
            if let Some((_, last)) = &mut self.clock {
                let now = Instant::now();
                self.phases.push((phase, now - *last));
                *last = now;
            }
        }

        pub(super) fn report(&self, access: CoreAccess<'_>, committed: bool) {
            if let Some((started, _)) = self.clock {
                emit(access, &save_line(self.mode, self.slot, &self.phases, started.elapsed(), committed));
            }
        }
    }

    fn ms(duration: Duration) -> f64 {
        duration.as_secs_f64() * 1000.0
    }

    pub(super) fn save_line(
        mode: &str,
        slot: i32,
        phases: &[(Phase, Duration)],
        total: Duration,
        committed: bool,
    ) -> String {
        let mut line = format!("<HP2_PERF> save_game mode={mode} slot={slot}");
        for (phase, spent) in phases {
            line.push_str(&format!(" {}={:.1}", phase.key(), ms(*spent)));
        }
        line.push_str(&format!(" total_ms={:.1} committed={}", ms(total), u8::from(committed)));
        line
    }

    /// A reaped background save child or writer thread: how long it ran and how it ended.
    pub(super) fn report_background(access: CoreAccess<'_>, slot: i32, ran: Duration, outcome: &str) {
        if *ENABLED {
            emit(
                access,
                &format!("<HP2_PERF> save_background slot={slot} child_ms={:.1} outcome={outcome}", ms(ran)),
            );
        }
    }

    fn emit(access: CoreAccess<'_>, line: &str) {
        let Ok(category) = access.intern_str("Log", hp2_core::name_owner::FindName::Add) else {
            return;
        };
        let _ = access.emit_log(category, &line.chars().map(u32::from).collect::<Vec<_>>());
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn save_lines_list_each_phase_then_the_total() {
            let phases = [
                (Phase::WaitPrevious, Duration::from_micros(0)),
                (Phase::PreEvents, Duration::from_micros(1_260)),
                (Phase::Serialize, Duration::from_micros(842_060)),
                (Phase::PostEvents, Duration::from_micros(400)),
            ];
            assert_eq!(
                save_line("sync", 9, &phases, Duration::from_micros(843_800), true),
                "<HP2_PERF> save_game mode=sync slot=9 wait_previous_ms=0.0 pre_events_ms=1.3 \
                 serialize_ms=842.1 post_events_ms=0.4 total_ms=843.8 committed=1"
            );
        }
    }
}

unsafe fn save_actor_event(
    access: CoreAccess<'_>,
    engine: *mut UGameEngine,
    event: &str,
) -> RuntimeResult<()> {
    let level = CoreSaveGameOps::new(access).level(engine.cast())?;
    let name = access.intern_str(event, FindName::Find)?;
    let mut index = 0;
    while index < unsafe { crate::level_owner::actor_count(level)? } {
        let actor = unsafe { crate::level_owner::actor_at(level, index) }.cast::<AActor>();
        if !actor.is_null() && !unsafe { (*actor).b_delete_me() } {
            let function = unsafe { access.find_object_function_by_name(actor.cast(), name, false)? };
            if function.is_null() {
                return Err(RuntimeError::new("SaveGame actor event is missing").with_context(event));
            }
            // No actor-array or metadata borrow may span synchronous script reentry.
            unsafe {
                crate::actor_owner::process_event(access, actor, function, ptr::null_mut(), ptr::null_mut())?;
            }
        }
        index += 1;
    }
    Ok(())
}

/// Serializes the already-prepared snapshot and reports whether its primary
/// package committed. Script callbacks belong to the parent, never the fork child.
///
/// # Safety
/// `engine` is a live canonical `UGameEngine` record.
unsafe fn save_game_sync(
    access: CoreAccess<'_>,
    engine: *mut UGameEngine,
    position: i32,
) -> RuntimeResult<bool> {
    let ops = CoreSaveGameOps::new(access);
    unsafe {
        crate::game_save::save_game_with(&ops, engine.cast(), position)?;
    }
    Ok(ops.package_saved.get())
}

#[cfg(any(unix, test))]
fn completed_save<E>(result: &std::result::Result<(), E>, package_saved: bool) -> bool {
    result.is_ok() && package_saved
}

/// Waits for a background save (see `forked` and `threaded`) before something reads or
/// replaces its files.
pub(crate) fn finish_pending_save(access: CoreAccess<'_>) -> RuntimeResult<()> {
    #[cfg(unix)]
    forked::finish(access, true)?;
    threaded::finish(access, true)
}

/// Clears only engine-owned artifacts from a confirmed retail profile.
pub(crate) fn reset_retail_slot(access: CoreAccess<'_>, slot: u8) -> RuntimeResult<()> {
    if slot >= 6 {
        return Err(RuntimeError::new("Save slot is out of range"));
    }
    finish_pending_save(access)?;
    let path = crate::game_init_owner::system_path(access, false)?.join(format!("Slot{slot}"));
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => {
            return Err(
                RuntimeError::new("Save slot is not a directory").with_context(&path.display().to_string())
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(RuntimeError::new("Unable to inspect save slot")
                .with_context(&format!("{}: {error}", path.display())));
        }
    }
    clear_retail_artifacts(&path, false)?;
    let cache = path.join("cache");
    match fs::symlink_metadata(&cache) {
        Ok(metadata) if metadata.file_type().is_dir() => clear_retail_artifacts(&cache, true),
        Ok(_) => {
            Err(RuntimeError::new("Save cache is not a directory").with_context(&cache.display().to_string()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(RuntimeError::new("Unable to inspect save cache")
            .with_context(&format!("{}: {error}", cache.display()))),
    }
}

fn clear_retail_artifacts(path: &Path, cache: bool) -> RuntimeResult<()> {
    let entries = fs::read_dir(path).map_err(|error| {
        RuntimeError::new("Unable to enumerate save artifacts")
            .with_context(&format!("{}: {error}", path.display()))
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            RuntimeError::new("Unable to enumerate save artifacts").with_context(&error.to_string())
        })?;
        let Some(name) = entry.file_name().to_str().map(str::to_ascii_lowercase) else {
            continue;
        };
        let persistent = name.ends_with("_pa.usa");
        let numbered = |prefix: &str| {
            name.strip_prefix(prefix)
                .and_then(|tail| {
                    let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
                    (digits > 0).then_some(&tail[digits..])
                })
                .is_some_and(|suffix| matches!(suffix, ".usa" | ".usa.bak" | ".usa.corrupt" | ".usa.tmp"))
        };
        if !(persistent || (!cache && (numbered("save") || numbered("game")))) {
            continue;
        }
        let kind = entry.file_type().map_err(|error| {
            RuntimeError::new("Unable to inspect save artifact").with_context(&error.to_string())
        })?;
        if !kind.is_file() {
            return Err(RuntimeError::new("Save artifact is not a regular file")
                .with_context(&entry.path().display().to_string()));
        }
        fs::remove_file(entry.path()).map_err(|error| {
            RuntimeError::new("Unable to remove save artifact").with_context(&error.to_string())
        })?;
    }
    Ok(())
}

/// Non-blocking check for a finished background save; call once per tick.
pub(crate) fn poll_pending_save(access: CoreAccess<'_>) -> RuntimeResult<()> {
    #[cfg(unix)]
    forked::finish(access, false)?;
    threaded::finish(access, false)
}

/// Background save by `fork`: the child is a copy-on-write snapshot of the whole process, so it
/// can run the unchanged blocking save on a frozen world while the game keeps running.
///
/// The child runs the exact original `save_game_with` sequence (so the files are byte-identical
/// to a blocking save) with the progress screen and slow-task scope disabled, logging detached,
/// crash handlers reset and no GPU access, then `_exit`s. The parent applies only the state
/// changes the original made to the live game (brush tracker rebuild, dead-reference cleanup,
/// mover saved positions, cache flush) and returns at once. Anything that reads or replaces the
/// slot files first waits for the child: the next save, map load, and shutdown. A child that
/// fails or hangs (30 s) is replaced by a blocking save of the then-current world.
#[cfg(unix)]
mod forked {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::time::{Duration, Instant};

    #[derive(Clone, Copy)]
    struct Pending {
        pid: libc::pid_t,
        started: Instant,
        engine: usize,
        position: i32,
    }

    static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
    /// Pid of the running child, 0 when none: lets the per-tick poll skip the mutex.
    static PENDING_PID: AtomicI32 = AtomicI32::new(0);
    const CHILD_TIMEOUT: Duration = Duration::from_secs(30);

    pub(super) unsafe fn save_game(
        access: CoreAccess<'_>,
        engine: *mut UGameEngine,
        position: i32,
    ) -> RuntimeResult<bool> {
        let ops = CoreSaveGameOps::new(access);
        // SAFETY: the original save also formats and logs the slot name first.
        unsafe {
            ops.make_dir_save_path()?;
            ops.make_dir_save_slot_path()?;
            let mut filename = [0u32; crate::game_save::PATH_CAPACITY];
            ops.format_slot_file(filename.as_mut_ptr(), position)?;
            ops.debugf_saving(filename.as_ptr())?;
        }
        // SAFETY: fork has no preconditions here; the child only runs `child` below.
        match unsafe { libc::fork() } {
            -1 => unsafe { save_game_sync(access, engine, position) },
            0 => unsafe { child(access, engine, position) },
            pid => {
                *PENDING.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Pending { pid, started: Instant::now(), engine: engine as usize, position });
                PENDING_PID.store(pid, Ordering::Release);
                unsafe {
                    parent_state_updates(&ops, engine)?;
                }
                Ok(false)
            }
        }
    }

    unsafe fn child(access: CoreAccess<'_>, engine: *mut UGameEngine, position: i32) -> ! {
        // Default crash behavior (the parent's reporter writes into the shared working directory),
        // and no inherited buffered log bytes may be flushed from this copy.
        for signal in [
            libc::SIGSEGV,
            libc::SIGBUS,
            libc::SIGILL,
            libc::SIGABRT,
            libc::SIGFPE,
            libc::SIGTRAP,
            libc::SIGTERM,
        ] {
            unsafe { libc::signal(signal, libc::SIG_DFL) };
        }
        // Nothing the child prints may interleave with the parent's console output.
        unsafe {
            let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
            if null >= 0 {
                libc::dup2(null, 1);
                libc::dup2(null, 2);
            }
        }
        access.detach_logging_after_fork();
        let ops = CoreSaveGameOps::quiet(access);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            crate::game_save::save_game_with(&ops, engine.cast(), position)
        }));
        // Exit 2 preserves the old successful-return/no-retry behavior when SavePackage
        // returns false, while distinguishing it from a committed package.
        let code = match result {
            Ok(result) if completed_save(&result, ops.package_saved.get()) => 0,
            Ok(Ok(())) => 2,
            Ok(Err(_)) => 3,
            Err(_) => 4,
        };
        unsafe { libc::_exit(code) }
    }

    /// What the blocking save leaves behind in the live game, minus the serialization itself, in
    /// the original order.
    unsafe fn parent_state_updates(ops: &CoreSaveGameOps<'_>, engine: *mut UGameEngine) -> RuntimeResult<()> {
        let engine = engine.cast::<c_void>();
        unsafe {
            if ops.level_has_brush_tracker(engine)? != 0 {
                ops.level_delete_brush_tracker(engine)?;
            }
            ops.level_cleanup_destroyed(engine)?;
            let mut i = 0;
            while i < ops.level_actor_count(engine)? {
                let actor = ops.level_actor(engine, i)?;
                if ops.actor_is_mover(actor)? != 0 {
                    ops.mover_reset_saved_pos(actor)?;
                }
                i += 1;
            }
            ops.level_new_brush_tracker(engine)?;
            ops.level_info_set_action(engine, crate::game_save::LEVACT_NONE)?;
            ops.gcache_flush()
        }
    }

    /// Reaps the background child. With `block`, waits for it (30 s at most); otherwise only
    /// checks. A failed child triggers the blocking save the child was meant to do.
    pub(super) fn finish(access: CoreAccess<'_>, block: bool) -> RuntimeResult<()> {
        if PENDING_PID.load(Ordering::Acquire) == 0 {
            return Ok(());
        }
        let Some(pending) = *PENDING.lock().unwrap_or_else(|e| e.into_inner()) else { return Ok(()) };
        let mut status = 0;
        let outcome = loop {
            // SAFETY: plain waitpid on our own child.
            let reaped = unsafe { libc::waitpid(pending.pid, &mut status, libc::WNOHANG) };
            if reaped == pending.pid {
                break child_outcome(libc::WIFEXITED(status).then(|| libc::WEXITSTATUS(status)));
            }
            if reaped < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                break ChildOutcome::Failed; // child vanished: do not trust the file
            }
            if pending.started.elapsed() > CHILD_TIMEOUT {
                unsafe {
                    libc::kill(pending.pid, libc::SIGKILL);
                    libc::waitpid(pending.pid, &mut status, 0);
                }
                break ChildOutcome::Failed;
            }
            if !block {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = None;
        PENDING_PID.store(0, Ordering::Release);
        save_perf::report_background(
            access,
            pending.position,
            pending.started.elapsed(),
            match outcome {
                ChildOutcome::Saved => "saved",
                ChildOutcome::Uncommitted => "uncommitted",
                ChildOutcome::Failed => "failed",
            },
        );
        match outcome {
            ChildOutcome::Saved => {
                crate::save_notification::notify(access);
                return Ok(());
            }
            ChildOutcome::Uncommitted => return Ok(()),
            ChildOutcome::Failed => {}
        }
        let ops = CoreSaveGameOps::new(access);
        let _ = ops.log(&format!(
            "Warning: background save of slot {} failed (status {status}); saving again in the foreground",
            pending.position
        ));
        // SAFETY: the engine pointer was live when the save started and the owner outlives it.
        unsafe {
            let engine = pending.engine as *mut UGameEngine;
            let mut timing = save_perf::Timing::with_mode(pending.position, "retry");
            save_with_events(access, engine, &mut timing, |_| {
                save_game_sync(access, engine, pending.position)
            })
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum ChildOutcome {
        Saved,
        Uncommitted,
        Failed,
    }

    fn child_outcome(exit_code: Option<i32>) -> ChildOutcome {
        match exit_code {
            Some(0) => ChildOutcome::Saved,
            Some(2) => ChildOutcome::Uncommitted,
            _ => ChildOutcome::Failed,
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn child_exit_distinguishes_committed_uncommitted_and_failure() {
            assert_eq!(child_outcome(Some(0)), ChildOutcome::Saved);
            assert_eq!(child_outcome(Some(2)), ChildOutcome::Uncommitted);
            assert_eq!(child_outcome(Some(3)), ChildOutcome::Failed);
            assert_eq!(child_outcome(Some(4)), ChildOutcome::Failed);
            assert_eq!(child_outcome(None), ChildOutcome::Failed);
        }
    }
}

/// Background save by a writer thread, for platforms that cannot fork (Windows, iOS, Android)
/// or with `HP2_SAVE_MODE=thread`.
///
/// The game thread runs the unchanged `save_game_with` sequence (so every object, name, flag,
/// GUID and log effect on the live game is the blocking save's), except that the package is
/// serialized into memory (`save_package_to_memory`) and three file steps are deferred. The
/// writer thread owns only the bytes and paths: it keeps the `.bak`, writes `Save.tmp`, fsyncs
/// and renames it exactly as the blocking save does, then runs the hub-file step that follows a
/// committed package. When the writer is reaped, the game thread copies the persistent actor
/// cache (the blocking save's last step) and, only for a committed slot, shows "Game Saved".
/// As with a forked child, the next save, loads, travel and shutdown wait for the writer, and a
/// failed writer is replaced by a blocking save of the then-current world. A writer cannot be
/// killed, so waiting has no timeout.
mod threaded {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::Instant;

    /// Everything the writer needs, owned: no engine pointer crosses to the thread.
    #[derive(Debug)]
    pub(crate) struct WriterJob {
        pub(crate) bytes: Vec<u8>,
        pub(crate) path: PathBuf,
        pub(crate) slot_dir: PathBuf,
        pub(crate) position: i32,
        /// `LevelInfo.HubStackLevel` read on the game thread when the package was serialized.
        pub(crate) hub_levels: i32,
    }

    #[derive(Debug, PartialEq, Eq)]
    pub(crate) enum WriterOutcome {
        /// The slot was committed (the blocking save's `SavePackage` returned true).
        Saved,
        /// The temporary file was complete but could not be renamed over the slot.
        Uncommitted,
        /// Writing failed; the slot must be saved again in the foreground.
        Failed(String),
    }

    impl WriterJob {
        /// The blocking save's file effects after serialization, in its order.
        pub(crate) fn run(self) -> WriterOutcome {
            // Keep the previous good save as `<slot>.bak` before this save replaces it.
            crate::save_slot_recovery::preserve_previous(&self.path);
            match hp2_core::commit_package_bytes(&self.bytes, &self.path) {
                Ok(true) => {
                    self.hub_files();
                    WriterOutcome::Saved
                }
                Ok(false) => WriterOutcome::Uncommitted,
                Err(error) => WriterOutcome::Failed(error.to_string()),
            }
        }

        /// `save_game_with`'s hub-file step for a committed package, on the same names.
        fn hub_files(&self) {
            let mut i = 0;
            while i < self.hub_levels {
                file_copy_paths(
                    &self.slot_dir.join(game_file_name(i)),
                    &self.slot_dir.join(save_hub_file_name(self.position, i)),
                );
                i += 1;
            }
            loop {
                let path = self.slot_dir.join(save_hub_file_name(self.position, i));
                if file_size_path(&path) <= 0 {
                    break;
                }
                let _ = fs::remove_file(path);
                i += 1;
            }
        }
    }

    struct Pending {
        writer: JoinHandle<WriterOutcome>,
        started: Instant,
        engine: usize,
        position: i32,
    }

    static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
    /// Set while a writer is pending: lets the per-tick poll skip the mutex.
    static HAS_PENDING: AtomicBool = AtomicBool::new(false);

    /// Starts the writer thread; if the thread cannot start, hands the job back.
    pub(crate) fn spawn_writer(job: WriterJob) -> Result<JoinHandle<WriterOutcome>, WriterJob> {
        let slot = Arc::new(Mutex::new(Some(job)));
        let theirs = Arc::clone(&slot);
        let spawned = std::thread::Builder::new().name("hp2-save-writer".into()).spawn(move || {
            let job = theirs.lock().unwrap_or_else(|e| e.into_inner()).take();
            job.map_or_else(|| WriterOutcome::Failed("save writer has no job".into()), WriterJob::run)
        });
        // A closure that never ran left the job in the slot.
        spawned.map_err(|_| {
            slot.lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
                .expect("an unstarted save writer leaves its job")
        })
    }

    pub(super) unsafe fn save_game(
        access: CoreAccess<'_>,
        engine: *mut UGameEngine,
        position: i32,
    ) -> RuntimeResult<bool> {
        let ops = CoreSaveGameOps::buffered(access, position);
        // SAFETY: the caller's engine is live; the sequence is the blocking save's.
        unsafe {
            crate::game_save::save_game_with(&ops, engine.cast(), position)?;
        }
        let job =
            ops.job.into_inner().ok_or_else(|| RuntimeError::new("Threaded SaveGame produced no package"))?;
        let started = Instant::now();
        match spawn_writer(job) {
            Ok(writer) => {
                *PENDING.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Pending { writer, started, engine: engine as usize, position });
                HAS_PENDING.store(true, Ordering::Release);
            }
            // Like a failed fork: write on this thread, then complete as a reap would.
            Err(job) => complete(access, engine as usize, position, started, job.run())?,
        }
        // PostSaveGame follows; "Game Saved" waits for the writer.
        Ok(false)
    }

    /// Reaps the writer. With `block`, waits for it; otherwise only checks. A failed writer
    /// triggers the blocking save it was meant to finish.
    pub(super) fn finish(access: CoreAccess<'_>, block: bool) -> RuntimeResult<()> {
        if !HAS_PENDING.load(Ordering::Acquire) {
            return Ok(());
        }
        let pending = {
            let mut guard = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            match guard.as_ref() {
                None => return Ok(()),
                Some(pending) if !block && !pending.writer.is_finished() => return Ok(()),
                Some(_) => {}
            }
            HAS_PENDING.store(false, Ordering::Release);
            guard.take()
        };
        let Some(pending) = pending else { return Ok(()) };
        let outcome =
            pending.writer.join().unwrap_or_else(|_| WriterOutcome::Failed("save writer panicked".into()));
        complete(access, pending.engine, pending.position, pending.started, outcome)
    }

    fn complete(
        access: CoreAccess<'_>,
        engine: usize,
        position: i32,
        started: Instant,
        outcome: WriterOutcome,
    ) -> RuntimeResult<()> {
        save_perf::report_background(
            access,
            position,
            started.elapsed(),
            match outcome {
                WriterOutcome::Saved => "saved",
                WriterOutcome::Uncommitted => "uncommitted",
                WriterOutcome::Failed(_) => "failed",
            },
        );
        match outcome {
            WriterOutcome::Saved => {
                // The blocking save's last step; an error there also withholds "Game Saved".
                hp2_core::native_runtime_init::save_persistent_cache(access)?;
                crate::save_notification::notify(access);
                Ok(())
            }
            WriterOutcome::Uncommitted => hp2_core::native_runtime_init::save_persistent_cache(access),
            WriterOutcome::Failed(reason) => {
                let ops = CoreSaveGameOps::new(access);
                let _ = ops.log(&format!("Warning: background save of slot {position} failed ({reason}); saving again in the foreground"));
                // SAFETY: the engine pointer was live when the save started and the owner outlives it.
                unsafe {
                    let engine = engine as *mut UGameEngine;
                    let mut timing = save_perf::Timing::with_mode(position, "retry");
                    save_with_events(access, engine, &mut timing, |_| {
                        save_game_sync(access, engine, position)
                    })
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "game_save_owner_lifecycle_tests.rs"]
mod lifecycle_tests;

#[cfg(test)]
mod tests {
    use super::*;

    struct SaveFixture {
        package_result: Result<bool, ()>,
        saved: Cell<bool>,
        fail_after_package: bool,
    }

    macro_rules! ok_ops {
        ($($name:ident($($arg:ident: $ty:ty),*)),* $(,)?) => {$(
            unsafe fn $name(&self, $($arg: $ty),*) -> Result<(), ()> {
                $(let _ = $arg;)*
                Ok(())
            }
        )*};
    }

    impl SaveGameOps for SaveFixture {
        type Error = ();
        ok_ops!(
            make_dir_save_path(),
            make_dir_save_slot_path(),
            format_slot_file(out: *mut u32, position: i32),
            debugf_saving(filename: *const u32),
            level_info_set_action(engine: *mut c_void, action: i32),
            paint_progress(engine: *mut c_void),
            begin_slow_task_saving(),
            level_delete_brush_tracker(engine: *mut c_void),
            level_cleanup_destroyed(engine: *mut c_void),
            format_game_file(out: *mut u32, index: i32),
            format_save_hub_file(out: *mut u32, position: i32, index: i32),
            file_copy(first: *const u32, second: *const u32),
            file_delete(filename: *const u32),
            mover_reset_saved_pos(actor: *mut c_void),
            level_new_brush_tracker(engine: *mut c_void),
            end_slow_task(),
        );
        unsafe fn level_has_brush_tracker(&self, _: *mut c_void) -> Result<i32, ()> {
            Ok(0)
        }
        unsafe fn level_save_package(&self, _: *mut c_void, _: *const u32) -> Result<i32, ()> {
            let saved = self.package_result?;
            self.saved.set(saved);
            Ok(i32::from(saved))
        }
        unsafe fn level_info_hub_stack_level(&self, _: *mut c_void) -> Result<i32, ()> {
            Ok(0)
        }
        unsafe fn file_size(&self, _: *const u32) -> Result<i32, ()> {
            Ok(0)
        }
        unsafe fn level_actor_count(&self, _: *mut c_void) -> Result<i32, ()> {
            Ok(0)
        }
        unsafe fn level_actor(&self, _: *mut c_void, _: i32) -> Result<*mut c_void, ()> {
            Ok(ptr::null_mut())
        }
        unsafe fn actor_is_mover(&self, _: *mut c_void) -> Result<i32, ()> {
            Ok(0)
        }
        unsafe fn gcache_flush(&self) -> Result<(), ()> {
            if self.fail_after_package { Err(()) } else { Ok(()) }
        }
        unsafe fn save_persistent_actor_cache(&self) -> Result<(), ()> {
            Ok(())
        }
    }

    #[test]
    fn save_mode_keeps_fork_default_and_sync_override() {
        use std::ffi::OsStr;
        let thread = Some(OsStr::new("thread"));
        // macOS/Linux: fork unless asked otherwise; HP2_SYNC_SAVE wins over HP2_SAVE_MODE.
        assert_eq!(select_save_mode(false, None, true, true), SaveMode::Fork);
        assert_eq!(select_save_mode(false, Some(OsStr::new("other")), true, true), SaveMode::Fork);
        assert_eq!(select_save_mode(false, thread, true, true), SaveMode::Thread);
        assert_eq!(select_save_mode(true, thread, true, true), SaveMode::Sync);
        // Windows, iOS, Android: the writer thread; HP2_SYNC_SAVE still blocks.
        assert_eq!(select_save_mode(false, None, false, true), SaveMode::Thread);
        assert_eq!(select_save_mode(true, None, false, true), SaveMode::Sync);
        // No threads (browser): blocking unless explicitly requested.
        assert_eq!(select_save_mode(false, None, false, false), SaveMode::Sync);
        // The per-platform defaults are compile-time assertions beside `FORK_AVAILABLE`.
    }

    #[test]
    fn notification_requires_completed_save_and_primary_package_commit() {
        for (package_result, fail_after_package, expected) in [
            (Ok(true), false, true),
            (Ok(false), false, false),
            (Err(()), false, false),
            (Ok(true), true, false),
        ] {
            let ops = SaveFixture { package_result, saved: Cell::new(false), fail_after_package };
            // The fixture performs no raw-pointer accesses; only the save policy is exercised.
            let result = unsafe { crate::game_save::save_game_with(&ops, ptr::null_mut(), 0) };
            assert_eq!(
                completed_save(&result, ops.saved.get()),
                expected,
                "package={package_result:?}, later failure={fail_after_package}"
            );
        }
    }
}
