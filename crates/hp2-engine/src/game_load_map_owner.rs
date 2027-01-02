//! Core-owned adapter for the shared GameEngine LoadMap policy.
use hp2_abi::FPlane;

use crate::game_load_map::{self, LoadMapOps, Op};
use hp2_abi::engine::generated::{
    AActor, ALevelInfo, FURL, TArrayRaw, TMapStringString, UGameEngine, ULevel, UObject, UPendingLevel,
    UViewport,
};
use hp2_core::core_access::{CoreAccess, RuntimeError, RuntimeResult};
use hp2_core::name_owner::FindName;
use std::{
    cell::{Cell, RefCell},
    io::Write,
    path::PathBuf,
    ptr,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

struct GameStateTraceSession {
    file: std::fs::File,
    records: u64,
    hash: u64,
    failed: bool,
}
static GAME_STATE_TRACE_ENABLED: AtomicBool = AtomicBool::new(false);
static GAME_STATE_TRACE_SESSION: Mutex<Option<GameStateTraceSession>> = Mutex::new(None);

fn trace_hash(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
    }
    hash
}
fn trace_failure(error: &impl std::fmt::Display) {
    let _ = writeln!(std::io::stderr().lock(), "HP2_GAME_STATE_TRACE incomplete: {error}");
}

// Called once per reporter lifetime. Never append to a previous session.
pub(crate) fn game_state_trace_start() -> bool {
    let Some(path) = std::env::var_os("HP2_GAME_STATE_TRACE").filter(|value| !value.is_empty()) else {
        return false;
    };
    let id = match std::env::var("HP2_GAME_STATE_TRACE_ID") {
        Ok(id) if id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) => {
            id
        }
        _ => {
            trace_failure(&"a fresh 32-digit lowercase hex HP2_GAME_STATE_TRACE_ID is required");
            return false;
        }
    };
    let Ok(mut slot) = GAME_STATE_TRACE_SESSION.lock() else {
        trace_failure(&"session lock poisoned");
        return false;
    };
    if slot.is_some() {
        trace_failure(&"session already active");
        return false;
    }
    let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(file) => file,
        Err(error) => {
            trace_failure(&error);
            return false;
        }
    };
    let header = format!("event=trace_start version=1 session={id} capture_selection=blocked\n");
    if let Err(error) = file.write_all(header.as_bytes()) {
        trace_failure(&error);
        return false;
    }
    *slot = Some(GameStateTraceSession {
        file,
        records: 0,
        hash: trace_hash(0xcbf29ce484222325, header.as_bytes()),
        failed: false,
    });
    GAME_STATE_TRACE_ENABLED.store(true, Ordering::Release);
    true
}

// The footer certifies only the screening trace transport, not game success or
// cutscene capture coverage. Its absence means the consumer must reject it.
pub(crate) fn game_state_trace_finish(complete: bool) {
    GAME_STATE_TRACE_ENABLED.store(false, Ordering::Release);
    let Ok(mut slot) = GAME_STATE_TRACE_SESSION.lock() else {
        trace_failure(&"session lock poisoned");
        return;
    };
    let Some(mut session) = slot.take() else { return };
    if !complete || session.failed {
        trace_failure(&"session did not complete");
        return;
    }
    if let Err(error) = session.file.sync_data() {
        trace_failure(&error);
        return;
    }
    let footer = format!(
        "event=trace_end records={} hash={:016x} capture_selection=blocked\n",
        session.records, session.hash
    );
    if let Err(error) = session.file.write_all(footer.as_bytes()) {
        trace_failure(&error);
    }
}

// Trace failures do not change LoadMap results. Disabled calls do not read the
// environment, format details, allocate, or acquire a lock.
pub(crate) fn game_state_trace(event: &str, details: impl FnOnce() -> String) {
    if !GAME_STATE_TRACE_ENABLED.load(Ordering::Acquire) {
        return;
    }
    let details = details();
    let Ok(mut slot) = GAME_STATE_TRACE_SESSION.lock() else {
        trace_failure(&"session lock poisoned");
        return;
    };
    let Some(session) = slot.as_mut() else { return };
    if session.failed {
        return;
    }
    let line = format!("record={} event={event} {details}\n", session.records);
    match session.file.write_all(line.as_bytes()) {
        Ok(()) => {
            session.hash = trace_hash(session.hash, line.as_bytes());
            session.records += 1;
        }
        Err(error) => {
            session.failed = true;
            trace_failure(&error);
        }
    }
}

// Infer the probed fixed-array extent without borrowing an unaligned field.
const fn array_extent<T, const N: usize>(_: *const [T; N]) -> usize {
    N
}

struct ObjectIterator {
    class: *mut hp2_abi::engine::generated::UClass,
    index: i32,
}
impl ObjectIterator {
    fn new(access: CoreAccess<'_>, class_name: &str) -> RuntimeResult<Self> {
        let mut iterator = Self { class: access.native_class(class_name)?, index: -1 };
        iterator.advance(access)?;
        Ok(iterator)
    }
    fn advance(&mut self, access: CoreAccess<'_>) -> RuntimeResult<()> {
        unsafe { access.next_object_index(&mut self.index, self.class) }
    }
}

struct LoadMapContext {
    engine: *mut UGameEngine,
    url: *const FURL,
    pending: Cell<*mut UPendingLevel>,
    travel_info: *const TMapStringString,
    error: *mut TArrayRaw,
    package_map: Cell<*mut hp2_abi::engine::generated::UPackageMap>,
    map_parent: Cell<*mut UObject>,
    info: Cell<*mut ALevelInfo>,
    saved_hub: Cell<i32>,
    previous_tick: Cell<Option<i64>>,
    load_started: Cell<i64>,
    load_process_start: Cell<i64>,
    options: Cell<*mut Vec<u32>>,
    game_class_name: Cell<*mut Vec<u32>>,
    init_error: Cell<*mut Vec<u32>>,
    listen_error: Cell<*mut Vec<u32>>,
    reordered_actors: Cell<*mut Vec<*mut AActor>>,
    actor_iterator: Cell<*mut ObjectIterator>,
    function_iterator: Cell<*mut ObjectIterator>,
    demo_file: Cell<*mut Vec<u32>>,
    demo_size: Cell<i32>,
    catch_error: Cell<*mut Vec<u32>>,
    filename: Cell<*mut Vec<u32>>,
}

#[repr(C)]
struct InitGameParams {
    options: TArrayRaw,
    error: TArrayRaw,
}

struct CoreOps<'a> {
    access: CoreAccess<'a>,
    context: LoadMapContext,
}

impl CoreOps<'_> {
    fn engine(&self) -> &UGameEngine {
        // SAFETY: the public entrypoint requires a live canonical GameEngine for the synchronous run.
        unsafe { &*self.context.engine }
    }

    fn level(&self) -> *mut ULevel {
        self.engine().g_level.cast()
    }

    fn output(&self, value: usize) -> RuntimeResult<usize> {
        Ok(value)
    }

    fn text(&self, destination: *mut TArrayRaw, text: &[u32]) -> RuntimeResult<()> {
        // SAFETY: the destination is an initialized FString owned by the LoadMap call or record.
        unsafe { self.access.assign_fstring(destination, text) }
    }

    fn url_map(&self) -> RuntimeResult<Vec<u32>> {
        let map = unsafe { ptr::addr_of!((*self.context.url).map) };
        let raw = unsafe { map.read_unaligned() };
        if raw.num < 0 || (raw.num > 0 && raw.data.is_null()) {
            return Err(RuntimeError::new("Invalid LoadMap URL map storage"));
        }
        Ok(if raw.num == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(raw.data.cast::<u32>(), raw.num as usize) }.to_vec()
        })
    }

    fn set_empty_error(&self) -> RuntimeResult<()> {
        self.text(self.context.error, &[0])
    }

    fn reflected_field(&self, object: *mut UObject, field: &str) -> RuntimeResult<*mut u8> {
        if object.is_null() {
            return Err(RuntimeError::new("Null LoadMap reflected object"));
        }
        let name = self.access.intern_str(field, FindName::Find)?;
        let property_class = self.access.native_class("Property")?;
        let property = unsafe { self.access.find_field((*object).class.cast(), name, property_class) };
        if property.is_null() {
            return Err(RuntimeError::new("LoadMap reflected property is missing").with_context(field));
        }
        let offset = unsafe { (*property.cast::<hp2_abi::engine::generated::UProperty>()).offset };
        if offset < 0 {
            return Err(RuntimeError::new("Negative LoadMap reflected property offset").with_context(field));
        }
        Ok(unsafe { object.cast::<u8>().add(offset as usize) })
    }
    fn reflected_function(
        &self,
        object: *mut UObject,
        name: &str,
    ) -> RuntimeResult<*mut hp2_abi::engine::generated::UFunction> {
        if object.is_null() {
            return Err(RuntimeError::new("Null LoadMap event target"));
        }
        let name = self.access.intern_str(name, FindName::Find)?;
        let function = unsafe { self.access.find_object_function_by_name(object, name, false)? };
        if function.is_null() {
            return Err(RuntimeError::new("LoadMap reflected event is missing"));
        }
        Ok(function)
    }

    fn log_format(&self, message: &str) -> RuntimeResult<()> {
        let category = self.access.intern_str("Log", FindName::Add)?;
        let text: Vec<u32> = message.chars().map(u32::from).collect();
        self.access.emit_log(category, &text)
    }

    fn object_is_class(&self, object: *mut UObject, class_name: &str) -> RuntimeResult<bool> {
        if object.is_null() {
            return Ok(false);
        }
        let target = self.access.native_class(class_name)?;
        let mut class = unsafe { (*object).class.cast::<hp2_abi::engine::generated::UClass>() };
        while !class.is_null() {
            if class == target {
                return Ok(true);
            }
            class = unsafe { (*class).super_field.cast() };
        }
        Ok(false)
    }

    fn option_units(&self) -> Vec<u32> {
        let options = self.context.options.get();
        if options.is_null() { Vec::new() } else { unsafe { (*options).clone() } }
    }
    fn url_option(&self, index: usize) -> RuntimeResult<Vec<u32>> {
        let options = unsafe { ptr::addr_of!((*self.context.url).op).read_unaligned() };
        if options.num < 0 || index >= options.num as usize || options.data.is_null() {
            return Err(RuntimeError::new("LoadMap URL option index is out of range"));
        }
        let option = unsafe { options.data.cast::<TArrayRaw>().add(index).read_unaligned() };
        let mut units = string_units(&option);
        if units.last() == Some(&0) {
            units.pop();
        }
        Ok(units)
    }

    fn write_reflected_bool(&self, object: *mut UObject, field: &str, value: bool) -> RuntimeResult<()> {
        let name = self.access.intern_str(field, FindName::Find)?;
        let bool_class = self.access.native_class("BoolProperty")?;
        let property = unsafe { self.access.find_field((*object).class.cast(), name, bool_class) };
        if property.is_null() {
            return Err(RuntimeError::new("LoadMap reflected boolean is missing").with_context(field));
        }
        let address = unsafe { self.access.property_address(object.cast(), property.cast())? }.cast::<u32>();
        let mask = unsafe { (*property.cast::<hp2_abi::engine::generated::UBoolProperty>()).bit_mask };
        let old = unsafe { address.read_unaligned() };
        unsafe {
            address.write_unaligned(if value { old | mask } else { old & !mask });
        }
        Ok(())
    }

    unsafe fn read_reflected<T: Copy>(&self, object: *mut UObject, field: &str) -> RuntimeResult<T> {
        let address = self.reflected_field(object, field)?;
        Ok(unsafe { address.cast::<T>().read_unaligned() })
    }

    unsafe fn write_reflected<T: Copy>(
        &self,
        object: *mut UObject,
        field: &str,
        value: &T,
    ) -> RuntimeResult<()> {
        let address = self.reflected_field(object, field)?;
        unsafe {
            address.cast::<T>().write_unaligned(*value);
        }
        Ok(())
    }
}

struct CoreScreenActorsOps<'a> {
    access: CoreAccess<'a>,
    level: *mut ULevel,
    group_storage: RefCell<Vec<Vec<u32>>>,
}

mod load_map_ops;
mod screen_actors;

struct CoreOpsRef<'b, 'a>(&'b CoreOps<'a>);

impl LoadMapOps for CoreOpsRef<'_, '_> {
    type Error = RuntimeError;

    fn call(&self, op: Op, a: usize, b: usize) -> RuntimeResult<usize> {
        let _timer = load_profile::start(0, op as u32);
        self.0.call(op, a, b)
    }

    fn scope(&self, entry: u32, arg: usize) -> RuntimeResult<usize> {
        let _timer = load_profile::start(1, entry);
        self.0.scope(entry, arg)
    }

    fn invalid_entry(&self) -> RuntimeResult<usize> {
        self.0.invalid_entry()
    }
}

/// Executes the shared LoadMap policy against canonical Core-owned engine records.
///
/// # Errors
/// Returns the first checked Core owner or policy error.
///
/// # Safety
/// `engine`, `url`, optional `pending`/`travel_info`, and `error` must be live canonical
/// records for this Core owner. Their storage remains valid for the synchronous operation.
pub unsafe fn load_map(
    access: CoreAccess<'_>,
    engine: *mut UGameEngine,
    url: *const FURL,
    pending: *mut UPendingLevel,
    travel_info: *const TMapStringString,
    error: *mut TArrayRaw,
) -> RuntimeResult<*mut ULevel> {
    if engine.is_null() || url.is_null() || error.is_null() {
        return Err(RuntimeError::new("Invalid canonical LoadMap arguments"));
    }
    // A background save may still be writing the slot files this load can read.
    crate::game_save_owner::finish_pending_save(access)?;
    let ops = CoreOps {
        access,
        context: LoadMapContext {
            engine,
            url,
            pending: Cell::new(pending),
            travel_info,
            error,
            package_map: Cell::new(ptr::null_mut()),
            map_parent: Cell::new(ptr::null_mut()),
            info: Cell::new(ptr::null_mut()),
            saved_hub: Cell::new(0),
            previous_tick: Cell::new(None),
            load_started: Cell::new(0),
            load_process_start: Cell::new(0),
            options: Cell::new(ptr::null_mut()),
            game_class_name: Cell::new(ptr::null_mut()),
            init_error: Cell::new(ptr::null_mut()),
            listen_error: Cell::new(ptr::null_mut()),
            reordered_actors: Cell::new(ptr::null_mut()),
            actor_iterator: Cell::new(ptr::null_mut()),
            function_iterator: Cell::new(ptr::null_mut()),
            demo_file: Cell::new(ptr::null_mut()),
            demo_size: Cell::new(0),
            catch_error: Cell::new(ptr::null_mut()),
            filename: Cell::new(ptr::null_mut()),
        },
    };
    let load_started = std::time::Instant::now();
    let loaded = game_load_map::run_with(ops, 0, 0);
    load_profile::report(access, load_started.elapsed());
    loaded?;
    // The source API returns GLevel after policy success, not the policy's auxiliary value.
    Ok(unsafe { (*engine).g_level.cast() })
}
fn utf32_to_string(text: &[u32]) -> RuntimeResult<String> {
    let mut result = String::with_capacity(text.len());
    for &unit in text.iter().take_while(|&&unit| unit != 0) {
        let ch = char::from_u32(unit).ok_or_else(|| RuntimeError::new("Invalid UTF-32 LoadMap text"))?;
        result.push(ch);
    }
    Ok(result)
}

unsafe extern "C" fn loadmap_text_allocate(
    _opaque: *mut std::ffi::c_void,
    size: usize,
    out: *mut *mut std::ffi::c_void,
) -> i32 {
    if out.is_null() {
        return 1;
    }
    let allocation = unsafe { libc::malloc(size.max(1)) };
    if allocation.is_null() {
        return 1;
    }
    unsafe {
        out.write(allocation);
    }
    0
}

unsafe extern "C" fn loadmap_text_fatal(
    _opaque: *mut std::ffi::c_void,
    _failure: hp2_core::unix_text::Hp2UnixTextFailure,
) -> i32 {
    1
}

fn string_units(raw: &TArrayRaw) -> Vec<u32> {
    if raw.num <= 0 || raw.data.is_null() {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(raw.data.cast::<u32>(), raw.num as usize) }.to_vec()
    }
}
fn read_units(pointer: *const u32) -> Vec<u32> {
    if pointer.is_null() {
        return Vec::new();
    }
    let mut units = Vec::new();
    for index in 0..4096 {
        let unit = unsafe { pointer.add(index).read_unaligned() };
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    units
}

fn uppercase_units(text: &[u32]) -> Vec<u32> {
    text.iter()
        .copied()
        .take_while(|unit| *unit != 0)
        .filter_map(char::from_u32)
        .flat_map(char::to_uppercase)
        .map(u32::from)
        .collect()
}

fn find_units(haystack: &[u32], needle: &[u32]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|window| window == needle)
}

fn contains_units(haystack: &[u32], needle: &[u32]) -> bool {
    find_units(haystack, needle).is_some()
}
/// Applies the Core cache policy that stages persistent actor files for LoadMap.
///
/// # Errors
/// Returns canonical Engine path or directory-enumeration errors.
pub fn load_persistent_actor_cache(access: CoreAccess<'_>) -> RuntimeResult<()> {
    use std::{fs, path::PathBuf};

    let system = access.system()?;
    let raw = unsafe { ptr::addr_of!((*system).save_slot_path).read_unaligned() };
    if raw.num <= 0 {
        return Ok(());
    }
    if raw.data.is_null() {
        return Err(RuntimeError::new("Invalid canonical SaveSlotPath"));
    }
    let text =
        utf32_to_string(unsafe { std::slice::from_raw_parts(raw.data.cast::<u32>(), raw.num as usize) })?;
    let configured = PathBuf::from(text);
    let slot = if configured.is_absolute() {
        configured
    } else {
        access.data_root().join("System").join(configured)
    };
    let cache = slot.join("cache");

    // LoadPersistentActorCache clears the cache directory, then copies the
    // saved slot files into it. The native policy ignores individual delete/copy
    // return values but retains the checked directory discovery operation.
    let cache_files = cache_directory_files(&cache)?;
    for (_, path, size) in cache_files {
        if hp2_core::runtime_init::cache_file_selected(size) {
            let _ = fs::remove_file(path);
        }
    }
    for (name, source, size) in cache_directory_files(&slot)? {
        if hp2_core::runtime_init::cache_file_selected(size) {
            let _ = fs::copy(source, cache.join(name));
        }
    }
    Ok(())
}

pub(crate) fn cache_directory_files(
    directory: &std::path::Path,
) -> RuntimeResult<Vec<(std::ffi::OsString, PathBuf, i64)>> {
    use std::fs;

    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(RuntimeError::new("Unable to enumerate persistent actor cache")
                .with_context(&error.to_string()));
        }
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            RuntimeError::new("Unable to enumerate persistent actor cache").with_context(&error.to_string())
        })?;
        if !entry
            .file_type()
            .map_err(|error| {
                RuntimeError::new("Unable to inspect persistent actor cache entry")
                    .with_context(&error.to_string())
            })?
            .is_file()
        {
            continue;
        }
        let size = fs::metadata(entry.path())
            .map(|metadata| i64::try_from(metadata.len()).unwrap_or(i64::MAX))
            .unwrap_or(-1);
        files.push((entry.file_name(), entry.path(), size));
    }
    Ok(files)
}

#[cfg(all(test, feature = "renderer-wgpu", feature = "compiled-script-catalog"))]
mod render_host_contracts;

#[cfg(all(test, feature = "renderer-wgpu", feature = "compiled-script-catalog"))]
mod progress_contracts;

#[cfg(all(test, feature = "renderer-wgpu", feature = "compiled-script-catalog"))]
mod game_options_contracts;

/// Opt-in (`HP2_FRAME_TIMING=1`) per-operation timing of one `LoadMap`: inclusive wall time and
/// call counts of every policy operation (kind 0, `Op` number) and scope (kind 1, entry number).
mod load_profile {
    use std::{
        cell::RefCell,
        collections::HashMap,
        time::{Duration, Instant},
    };

    thread_local! {
        static ENABLED: bool = std::env::var_os("HP2_FRAME_TIMING").as_deref() == Some(std::ffi::OsStr::new("1"));
        static TOTALS: RefCell<HashMap<(u32, u32), (u32, Duration)>> = RefCell::new(HashMap::new());
    }

    pub(super) struct Timer(Option<(u32, u32, Instant)>);

    pub(super) fn start(kind: u32, id: u32) -> Timer {
        Timer(ENABLED.with(|on| *on).then(|| (kind, id, Instant::now())))
    }

    impl Drop for Timer {
        fn drop(&mut self) {
            if let Some((kind, id, started)) = self.0.take() {
                TOTALS.with(|totals| {
                    let mut totals = totals.borrow_mut();
                    let entry = totals.entry((kind, id)).or_default();
                    entry.0 += 1;
                    entry.1 += started.elapsed();
                });
            }
        }
    }

    pub(super) fn report(access: hp2_core::core_access::CoreAccess<'_>, total: Duration) {
        if !ENABLED.with(|on| *on) {
            return;
        }
        let mut rows: Vec<_> = TOTALS.with(|totals| totals.borrow_mut().drain().collect());
        rows.sort_by_key(|row| std::cmp::Reverse(row.1.1));
        let Ok(category) = access.intern_str("Log", hp2_core::name_owner::FindName::Add) else { return };
        let mut lines = vec![format!("<HP2_PERF> load_map total_ms={:.1}", total.as_secs_f64() * 1000.0)];
        for ((kind, id), (calls, spent)) in rows.into_iter().take(14) {
            lines.push(format!(
                "<HP2_PERF> load_phase kind={kind} id={id} calls={calls} ms={:.1}",
                spent.as_secs_f64() * 1000.0
            ));
        }
        for line in lines {
            let _ = access.emit_log(category, &line.chars().map(u32::from).collect::<Vec<_>>());
        }
    }
}

/// Simulated seconds one drawn fade frame advances under deterministic verification.
const VERIFICATION_FADE_FRAME_SECONDS: f32 = 1.0 / 30.0;

/// The clock the level-replacing fade measures its progress against. Normal play uses the wall
/// clock (`appSeconds`), as the original does, so the number of fade frames -- and therefore the
/// rendering work and `appRand` calls in them -- depends on how fast the machine draws. Under
/// `HP2_DETERMINISTIC_VERIFICATION=1` every drawn fade frame instead advances the fade by a fixed
/// simulated step, so the same load always draws the same number of frames and consumes the same
/// random stream.
fn fade_clock(previous: i64) -> i64 {
    if hp2_audio::verification::enabled() {
        hp2_core::time::add(previous, VERIFICATION_FADE_FRAME_SECONDS)
    } else {
        hp2_core::unix_clock::seconds()
    }
}

/// The fade-out before a level is replaced is drawn frame by frame for `Console.FadeoutTime`
/// seconds of wall time (about half a second in retail), which was most of a saved-game load.
/// It now runs this fraction of that time. `HP2_LOAD_FADE_SCALE=1` restores the original
/// duration; `0.05` is almost a cut.
fn load_fade_scale() -> f32 {
    thread_local! {
        static SCALE: f32 = std::env::var("HP2_LOAD_FADE_SCALE").ok()
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|value| value.is_finite() && *value > 0.0)
            .unwrap_or(0.25);
    }
    SCALE.with(|scale| *scale)
}
