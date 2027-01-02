use crate::boot_services::BootHost;
use hp2_core::core_access::{RuntimeError, RuntimeResult};
use hp2_launcher::main_loop::{
    self, Hp2LauncherMainLoopField as Field, Hp2LauncherMainLoopLeaf as Leaf,
    Hp2LauncherMainLoopPhase as Phase, Hp2LauncherMainLoopReporter as Reporter,
    Hp2LauncherMainLoopReporterOperation as Operation, Hp2LauncherMainLoopScope as Scope,
    Hp2LauncherMainLoopServices, Hp2LauncherMainLoopValue,
};
use std::{cell::Cell, ffi::c_void, time::Instant};

#[derive(Default)]
struct State {
    actor_slot_dump_pending: i32,
    tick_count: i32,
    remaining_test_ticks: i32,
}
struct Context {
    boot: *mut BootHost,
    state: State,
    old_time: i64,
    second_start_time: i64,
    new_time: i64,
    trace_tick: u64,
    fixed_delta: f32,
    test_ticks: i32,
    event_failed: bool,
    timing: Option<FrameTiming>,
    pacing: Option<NativePacing>,
}

#[derive(Clone, Copy)]
struct PendingFrame {
    context: *mut Context,
    running: bool,
    result: Option<Result<(), i32>>,
    timing: bool,
    callback_start_ns: u64,
    tick_end_ns: u64,
    callback_end_ns: u64,
}

thread_local! {
    static PENDING_FRAME: Cell<Option<PendingFrame>> = const { Cell::new(None) };
}

#[derive(Default)]
struct NativePacing {
    samples: Vec<NativePacingSample>,
    sleep: Option<(u64, u64, f32, f32)>,
}

struct NativePacingSample {
    tick: u64,
    background: bool,
    scope_start_ns: u64,
    request_start_ns: u64,
    request_end_ns: u64,
    scope_end_ns: u64,
    callback_start_ns: u64,
    tick_end_ns: u64,
    callback_end_ns: u64,
    sleep: Option<(u64, u64, f32, f32)>,
}

#[cfg(not(windows))]
fn pacing_now_ns() -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: time points to writable storage and CLOCK_MONOTONIC is supported
    // on the native Unix platforms on which this game runs.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) } != 0 {
        return 0;
    }
    (time.tv_sec as u64) * 1_000_000_000 + time.tv_nsec as u64
}

#[cfg(windows)]
fn pacing_now_ns() -> u64 {
    use std::{sync::LazyLock, time::Instant};
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    u64::try_from(START.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

fn dispatch_frame() {
    PENDING_FRAME.with(|slot| {
        let Some(mut frame) = slot.get() else { return };
        if frame.running || frame.result.is_some() {
            return;
        }
        frame.running = true;
        slot.set(Some(frame));
        if frame.timing {
            frame.callback_start_ns = pacing_now_ns();
        }
        let services = services(frame.context);
        // The context remains owned by run() until request_frame returns.
        let mut running = 0;
        let mut exiting = 0;
        let status = unsafe { (services.read_integer)(services.context, Field::IsRunning, &mut running) };
        let status = if status == 0 && running != 0 {
            unsafe { (services.read_integer)(services.context, Field::IsRequestingExit, &mut exiting) }
        } else {
            status
        };
        let result = if status != 0 {
            Err(status)
        } else if running == 0 || exiting != 0 {
            Ok(())
        } else {
            let tick = unsafe { main_loop::run_phase(&services, Phase::Tick) };
            if frame.timing {
                frame.tick_end_ns = pacing_now_ns();
            }
            tick.and_then(|()| unsafe { main_loop::run_phase(&services, Phase::FrameCap) })
        };
        if frame.timing {
            frame.callback_end_ns = pacing_now_ns();
        }
        frame.running = false;
        frame.result = Some(result);
        slot.set(Some(frame));
    });
}

unsafe fn dispatch_event(raw: *mut c_void, event: &hp2_platform::native_window::NativeEvent<()>) -> i32 {
    let context = raw.cast::<Context>();
    // The boot host and its owner outlive the scoped event dispatcher.
    let boot = unsafe { (*context).boot };
    let result = match unsafe { (*boot).owner.as_ref() } {
        Some(owner) => unsafe { hp2_engine::platform_owner::dispatch_native_event(owner.access(), event) },
        None => Ok(()),
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            unsafe {
                (*context).event_failed = true;
                (&mut *boot).retain(error);
            }
            1
        }
    }
}

/// Opt-in (`HP2_FRAME_TIMING=1`) per-tick wall timing. Samples are buffered and
/// logged after the loop so measurement does not add log I/O to the frame.
#[derive(Default)]
struct FrameTiming {
    tick_ms: Vec<f32>,
    interval_ms: Vec<f32>,
    last_start: Option<Instant>,
    /// (wall seconds since the first tick, `ULevel::TimeSeconds`) after every tick.
    clock: Vec<(f64, f64)>,
    first_start: Option<Instant>,
}

fn percentile(sorted: &[f32], fraction: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    let index = ((sorted.len() - 1) as f32 * fraction).round() as usize;
    sorted[index.min(sorted.len() - 1)]
}

fn summary(label: &str, samples: &[f32]) -> String {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f32::total_cmp);
    let mean = if sorted.is_empty() { 0.0 } else { sorted.iter().sum::<f32>() / sorted.len() as f32 };
    format!(
        "<HP2_PERF> {label} n={} mean_ms={mean:.3} p50_ms={:.3} p95_ms={:.3} p99_ms={:.3} max_ms={:.3}",
        sorted.len(),
        percentile(&sorted, 0.5),
        percentile(&sorted, 0.95),
        percentile(&sorted, 0.99),
        sorted.last().copied().unwrap_or(0.0),
    )
}

/// Game seconds advanced per wall second over consecutive one-second wall windows, and
/// overall. 1.0 means the simulation runs in real time.
fn speed_summary(clock: &[(f64, f64)]) -> Vec<String> {
    let (Some(first), Some(last)) = (clock.first(), clock.last()) else { return Vec::new() };
    let mut windows = Vec::new();
    let mut start = *first;
    for &(wall, game) in clock {
        if wall - start.0 >= 1.0 {
            windows.push((game - start.1) / (wall - start.0));
            start = (wall, game);
        }
    }
    windows.sort_by(f64::total_cmp);
    let overall = if last.0 > first.0 { (last.1 - first.1) / (last.0 - first.0) } else { 0.0 };
    let pick = |fraction: f64| {
        windows.get(((windows.len().max(1) - 1) as f64 * fraction).round() as usize).copied().unwrap_or(0.0)
    };
    vec![format!(
        "<HP2_PERF> game_speed overall={overall:.3} windows={} min={:.3} p50={:.3} max={:.3} (game seconds per wall second)",
        windows.len(),
        windows.first().copied().unwrap_or(0.0),
        pick(0.5),
        windows.last().copied().unwrap_or(0.0),
    )]
}

fn new_context(boot: *mut BootHost, test_ticks: i32, fixed_delta: f32) -> Context {
    Context {
        boot,
        state: State::default(),
        old_time: 0,
        second_start_time: 0,
        new_time: 0,
        trace_tick: 0,
        fixed_delta,
        test_ticks,
        event_failed: false,
        timing: (std::env::var_os("HP2_FRAME_TIMING").as_deref() == Some(std::ffi::OsStr::new("1")))
            .then(FrameTiming::default),
        pacing: (std::env::var_os("HP2_NATIVE_PACING").as_deref() == Some(std::ffi::OsStr::new("1")))
            .then(NativePacing::default),
    }
}

pub(super) fn run(boot: *mut BootHost, test_ticks: i32, fixed_delta: f32) -> RuntimeResult<()> {
    let mut context = new_context(boot, test_ticks, fixed_delta);
    let services = services(&mut context);
    // SAFETY: context and the boot owner remain live until the scope returns;
    // native events are dispatched directly, never retained beyond the callback.
    let (result, event_error) = unsafe {
        hp2_platform::native_window::with_event_callback(
            (&mut context as *mut Context).cast(),
            dispatch_event,
            || main_loop::run_native(&services),
        )
    };
    finish_run(&mut context, result, event_error)
}

/// `run`'s work after the event bridge is restored: the result, then the buffered
/// timing and pacing records, in that order.
fn finish_run(context: &mut Context, result: Result<(), i32>, event_error: Option<i32>) -> RuntimeResult<()> {
    let result = result
        .and_then(|()| event_error.map_or(Ok(()), Err))
        .map_err(|_| RuntimeError::new("canonical main-loop service failed"));
    if let Some(timing) = context.timing.take() {
        // Best effort: a missing owner after a failed loop must not mask `result`.
        let boot = unsafe { &*context.boot };
        for sample in &timing.tick_ms {
            let _ = log_resolution_record(boot, format!("<HP2_RES> frame_ms={sample:.3}").as_bytes());
        }
        let _ = log_resolution_record(boot, summary("tick", &timing.tick_ms).as_bytes());
        let _ = log_resolution_record(boot, summary("interval", &timing.interval_ms).as_bytes());
        for line in speed_summary(&timing.clock) {
            let _ = log_resolution_record(boot, line.as_bytes());
        }
    }
    if let Some(pacing) = context.pacing.take() {
        let boot = unsafe { &*context.boot };
        for sample in pacing.samples {
            let (sleep_start, sleep_end, target, requested) = sample.sleep.unwrap_or((0, 0, 0.0, 0.0));
            let _ = log_resolution_record(boot, format!(
                "<HP2_NATIVE_PACING> tick={} background={} scope_start_ns={} request_start_ns={} callback_start_ns={} tick_end_ns={} callback_end_ns={} request_end_ns={} scope_end_ns={} sleep_start_ns={} sleep_end_ns={} target_fps={} requested_sleep_s={}",
                sample.tick, u8::from(sample.background), sample.scope_start_ns,
                sample.request_start_ns, sample.callback_start_ns, sample.tick_end_ns,
                sample.callback_end_ns, sample.request_end_ns, sample.scope_end_ns,
                sleep_start, sleep_end, target, requested
            ).as_bytes());
        }
    }
    hp2_wgpu::flush_native_pacing_records();
    result
}

/// `run` for a host that cannot block (the iOS `run_app` driver): the same context,
/// event bridge, NativeState scope and report, with the loop body split into
/// `begin`, one `step` per host callback, and `end`. `run` itself is unchanged.
///
/// Field order is drop order. `end` releases everything explicitly in `run`'s order
/// (End phase, scope exit, bridge restore, report, context). If a host callback
/// unwinds instead, the bridge is restored before the context it points at is
/// freed, matching `with_event_callback`'s guard inside `run`'s stack frame.
#[cfg(target_os = "ios")]
pub(crate) struct SteppedLoop {
    events: hp2_platform::native_window::EventCallbackScope,
    /// `None` once the NativeState body has ended, successfully or not.
    state: Option<main_loop::LoopState>,
    /// The NativeState scope's status, as `scope` maps it (any failure is 1).
    result: Result<(), i32>,
    context: OwnedContext,
}

/// Heap context with a stable address for the service table and event bridge,
/// which keep raw pointers to it across host callbacks.
#[cfg(target_os = "ios")]
struct OwnedContext(std::ptr::NonNull<Context>);

#[cfg(target_os = "ios")]
impl Drop for OwnedContext {
    fn drop(&mut self) {
        // SAFETY: created by Box::leak in `SteppedLoop::begin` and freed only here.
        drop(unsafe { Box::from_raw(self.0.as_ptr()) });
    }
}

#[cfg(target_os = "ios")]
impl SteppedLoop {
    /// `run` up to the loop: context, event bridge, then the NativeState scope's
    /// InitializeNativeState and Begin. A failure ends the scope here, as `scope`
    /// does when `run_phase` returns early; `end` still produces the result.
    pub(crate) fn begin(boot: *mut BootHost, test_ticks: i32, fixed_delta: f32) -> Self {
        let context = OwnedContext(std::ptr::NonNull::from(Box::leak(Box::new(new_context(
            boot,
            test_ticks,
            fixed_delta,
        )))));
        let raw = context.0.as_ptr();
        // SAFETY: the context lives until after this guard is dropped (field order
        // and `end`); events are dispatched directly, never retained.
        let events =
            unsafe { hp2_platform::native_window::EventCallbackScope::enter(raw.cast(), dispatch_event) };
        let services = services(raw);
        let (state, result) = match unsafe { main_loop::begin(&services) } {
            Ok(state) => (Some(state), Ok(())),
            Err(_) => {
                // Fidelity is a native-state lexical local, including on failure.
                unsafe { &mut *(*raw).boot }.end_loop_scope();
                (None, Err(1))
            }
        };
        Self { events, state, result, context }
    }

    /// One loop condition and frame. `false` means the loop is over: call `end`.
    pub(crate) fn step(&mut self) -> bool {
        let Some(state) = self.state.as_mut() else { return false };
        match unsafe { main_loop::step(state) } {
            Ok(main_loop::StepOutcome::Continue) => true,
            Ok(main_loop::StepOutcome::Exit) => false,
            Err(_) => {
                self.state = None;
                unsafe { &mut *(*self.context.0.as_ptr()).boot }.end_loop_scope();
                self.result = Err(1);
                false
            }
        }
    }

    /// The End phase (when the loop did not fail), the scope exit, the bridge
    /// restore and `run`'s report. Returns what `run` returns.
    pub(crate) fn end(self) -> RuntimeResult<()> {
        let Self { events, state, result, context } = self;
        let result = match state {
            Some(state) => {
                let ended = unsafe { main_loop::end(state) };
                unsafe { &mut *(*context.0.as_ptr()).boot }.end_loop_scope();
                ended.map_err(|_| 1)
            }
            None => result,
        };
        let event_error = events.error();
        drop(events);
        // SAFETY: the bridge that shared the pointer was restored above.
        let report = finish_run(unsafe { &mut *context.0.as_ptr() }, result, event_error);
        drop(context);
        report
    }
}

fn now() -> i64 {
    hp2_core::unix_clock::seconds()
}

fn services(context: *mut Context) -> Hp2LauncherMainLoopServices {
    Hp2LauncherMainLoopServices {
        context: context.cast(),
        call,
        read_integer,
        write_integer,
        reporter,
        scope,
    }
}
unsafe extern "C" fn call(
    raw: *mut c_void,
    leaf: Leaf,
    argument: f32,
    out: *mut Hp2LauncherMainLoopValue,
) -> i32 {
    let c = unsafe { &mut *raw.cast::<Context>() };
    let boot = unsafe { &mut *c.boot };
    let result = call_leaf(c, boot, leaf, argument, unsafe { &mut *out });
    match result {
        Ok(()) => 0,
        Err(error) => {
            boot.retain(error);
            1
        }
    }
}
unsafe extern "C" fn read_integer(raw: *mut c_void, field: Field, out: *mut i32) -> i32 {
    let c = unsafe { &mut *raw.cast::<Context>() };
    let boot = unsafe { &mut *c.boot };
    let value = match field {
        Field::IsRunning => {
            let Some(owner) = boot.owner.as_ref() else {
                boot.retain(RuntimeError::new("GIsRunning read requires the canonical Core owner"));
                return 1;
            };
            i32::from(owner.access().is_running())
        }
        Field::IsRequestingExit => i32::from(boot.exit_requested || hp2_core::unix_signal::exit_requested()),
        Field::ActorSlotDumpPending => c.state.actor_slot_dump_pending,
        Field::TestTicks => c.test_ticks,
        Field::TickCount => c.state.tick_count,
        Field::RemainingTestTicks => c.state.remaining_test_ticks,
    };
    unsafe {
        out.write(value);
    }
    0
}
unsafe extern "C" fn write_integer(raw: *mut c_void, field: Field, value: i32) -> i32 {
    let c = unsafe { &mut *raw.cast::<Context>() };
    let boot = unsafe { &mut *c.boot };
    match field {
        Field::IsRunning => {
            let Some(owner) = boot.owner.as_ref() else {
                boot.retain(RuntimeError::new("GIsRunning write requires the canonical Core owner"));
                return 1;
            };
            owner.access().set_running(value != 0);
        }
        Field::IsRequestingExit => {
            boot.exit_requested = value != 0;
            hp2_core::unix_signal::set_exit_requested(value != 0);
        }
        Field::ActorSlotDumpPending => c.state.actor_slot_dump_pending = value,
        Field::TestTicks => c.test_ticks = value,
        Field::TickCount => c.state.tick_count = value,
        Field::RemainingTestTicks => c.state.remaining_test_ticks = value,
    }
    0
}
unsafe extern "C" fn reporter(
    raw: *mut c_void,
    kind: Reporter,
    operation: Operation,
    argument: f32,
    out: *mut i32,
) -> i32 {
    let c = unsafe { &mut *raw.cast::<Context>() };
    let boot = unsafe { &mut *c.boot };
    let Some(reporters) = boot.reporters.as_mut() else {
        boot.retain(RuntimeError::new("RuntimeReporters is unavailable during the main loop"));
        return 1;
    };
    match reporters.reporter(kind, operation, argument, c.trace_tick, c.test_ticks, c.fixed_delta) {
        Ok(value) => {
            unsafe {
                out.write(value);
            }
            0
        }
        Err(error) => {
            boot.retain(error);
            1
        }
    }
}
unsafe extern "C" fn scope(raw: *mut c_void, which: Scope) -> i32 {
    let context = raw.cast::<Context>();
    let services = services(context);
    let result = match which {
        Scope::NativeState => {
            let result = unsafe { main_loop::run_phase(&services, Phase::NativeState) };
            // Fidelity is a native-state lexical local, including on failure.
            unsafe { &mut *(*context).boot }.end_loop_scope();
            result
        }
        Scope::TickTime => {
            unsafe { (*context).new_time = now() };
            unsafe { main_loop::run_phase(&services, Phase::TickTime) }
        }
        Scope::NativeFrame => PENDING_FRAME.with(|slot| {
            if slot.get().is_some() {
                return Err(1);
            }
            let timing = unsafe { (*context).pacing.is_some() };
            let scope_start_ns = if timing { pacing_now_ns() } else { 0 };
            let tick = unsafe { (*context).trace_tick };
            if let Some(pacing) = unsafe { (*context).pacing.as_mut() } {
                pacing.sleep = None;
            }
            slot.set(Some(PendingFrame {
                context,
                running: false,
                result: None,
                timing,
                callback_start_ns: 0,
                tick_end_ns: 0,
                callback_end_ns: 0,
            }));
            let background = hp2_platform::background_mode();
            let mut request_start_ns = 0;
            let mut request_end_ns = 0;
            if background {
                dispatch_frame();
            } else {
                hp2_platform::native_window::set_frame_callback(Some(dispatch_frame));
                let input_result = match unsafe { &*(*context).boot }.owner.as_ref() {
                    Some(owner) => unsafe {
                        hp2_engine::game_engine_owner::with_menu_input(owner.access(), || {
                            if timing {
                                request_start_ns = pacing_now_ns();
                            }
                            hp2_platform::native_window::request_frame();
                            if timing {
                                request_end_ns = pacing_now_ns();
                            }
                            Ok(())
                        })
                    },
                    None => Err(RuntimeError::new("Native frame has no Core owner")),
                };
                hp2_platform::native_window::set_frame_callback(None);
                if let Err(error) = input_result {
                    unsafe {
                        (*context).event_failed = true;
                        (&mut *(*context).boot).retain(error);
                    }
                }
            }
            let frame = slot.take();
            if let (Some(pacing), Some(frame)) = (unsafe { (*context).pacing.as_mut() }, frame) {
                let sleep = pacing.sleep.take();
                pacing.samples.push(NativePacingSample {
                    tick,
                    background,
                    scope_start_ns,
                    request_start_ns,
                    request_end_ns,
                    scope_end_ns: pacing_now_ns(),
                    callback_start_ns: frame.callback_start_ns,
                    tick_end_ns: frame.tick_end_ns,
                    callback_end_ns: frame.callback_end_ns,
                    sleep,
                });
            }
            let result = frame.and_then(|frame| frame.result).unwrap_or(Ok(()));
            if unsafe { (*context).event_failed } { Err(1) } else { result }
        }),
    };
    match result {
        Ok(()) => 0,
        Err(_) => 1,
    }
}
fn call_leaf(
    c: &mut Context,
    boot: &mut BootHost,
    leaf: Leaf,
    argument: f32,
    out: &mut Hp2LauncherMainLoopValue,
) -> RuntimeResult<()> {
    if let Some(value) = crate::fire_probe::loop_leaf(leaf, boot.engine.cast())? {
        out.integer = value;
        return Ok(());
    }
    match leaf {
        Leaf::InitializeNativeState => {
            c.state = State::default();
            c.old_time = 0;
            c.second_start_time = 0;
            c.trace_tick = 0;
        }
        Leaf::CheckEngine => {
            if boot.engine.is_null() {
                return Err(RuntimeError::new("MainLoop requires a live UGameEngine"));
            }
        }
        Leaf::ActorSlotDumpEnabled | Leaf::CapturePostStartup | Leaf::WriteActorSlotDump => {
            return Err(RuntimeError::new("FireProbe did not handle an actor-slot reporter operation"));
        }
        Leaf::FidelityEnabled | Leaf::CreateFidelityReporter => {
            let reporters = boot
                .reporters
                .as_mut()
                .ok_or_else(|| RuntimeError::new("RuntimeReporters unavailable during main loop"))?;
            out.integer = reporters
                .loop_leaf(leaf)?
                .ok_or_else(|| RuntimeError::new("RuntimeReporters did not handle a fidelity operation"))?;
        }
        Leaf::SetOldTimeNow => c.old_time = now(),
        Leaf::CopySecondStartFromOld => c.second_start_time = c.old_time,
        Leaf::ResetTraceTickIndex => c.trace_tick = 0,
        Leaf::FixedDeltaSeconds => out.scalar = c.fixed_delta,
        Leaf::TickElapsed => out.scalar = hp2_core::time::subtract(c.new_time, c.old_time),
        Leaf::RandEngineTick => hp2_core::ansi_trace::set_process_tick(c.trace_tick, b"engine_tick"),
        Leaf::EngineTick => {
            let owner = boot
                .owner
                .as_ref()
                .ok_or_else(|| RuntimeError::new("EngineOwner is unavailable during tick"))?;
            let start = c.timing.is_some().then(Instant::now);
            let ticked =
                unsafe { hp2_engine::game_engine_owner::tick(owner.access(), boot.engine, argument) };
            if let (Some(timing), Some(start)) = (c.timing.as_mut(), start) {
                timing.tick_ms.push(start.elapsed().as_secs_f32() * 1000.0);
                let first = *timing.first_start.get_or_insert(start);
                let level = unsafe { (*boot.engine).g_level.cast::<hp2_abi::engine::generated::ULevel>() };
                if !level.is_null() {
                    let fixed = i64::from_ne_bytes(unsafe { (*level).time_seconds });
                    timing.clock.push((first.elapsed().as_secs_f64(), fixed as f64 / 4_294_967_296.0));
                }
                if let Some(previous) = timing.last_start.replace(start) {
                    timing.interval_ms.push(start.duration_since(previous).as_secs_f32() * 1000.0);
                }
            }
            ticked?;
        }
        Leaf::RandAfterTick => hp2_core::ansi_trace::set_process_tick(c.trace_tick, b"after_tick"),
        Leaf::CopyOldFromNew => c.old_time = c.new_time,
        Leaf::IncrementTickCount => c.state.tick_count += 1,
        Leaf::IncrementTraceTickIndex => c.trace_tick += 1,
        Leaf::DecrementRemainingTestTicks => {
            c.state.remaining_test_ticks -= 1;
            out.integer = c.state.remaining_test_ticks;
        }
        Leaf::RequestExit => {
            boot.exit_requested = true;
            hp2_core::unix_signal::set_exit_requested(true);
        }
        Leaf::RateIntervalElapsed => {
            out.integer = i32::from(hp2_core::time::subtract(c.old_time, c.second_start_time) > 1.0)
        }
        Leaf::PublishTickRate => {
            let elapsed = hp2_core::time::subtract(c.old_time, c.second_start_time);
            unsafe {
                (*boot.engine).current_tick_rate = c.state.tick_count as f32 / elapsed;
            }
        }
        Leaf::GetMaxTickRate => {
            let owner = boot.owner.as_ref().ok_or_else(|| RuntimeError::new("EngineOwner is unavailable"))?;
            out.scalar =
                unsafe { hp2_engine::game_engine_owner::get_max_tick_rate(owner.access(), boot.engine)? };
        }
        Leaf::KeyboardFocusAbsent => {
            out.integer = i32::from(hp2_platform::keyboard_focus::keyboard_focus_absent())
        }
        Leaf::SleepFrameCap => {
            let elapsed = hp2_core::time::subtract(now(), c.old_time);
            let requested = (1.0f32 / argument) - elapsed;
            let delay = if 0.0f32 >= requested { 0.0 } else { requested };
            let start = c.pacing.as_ref().map(|_| pacing_now_ns());
            unsafe {
                hp2_core::unix_clock::sleep(delay);
            }
            if let (Some(pacing), Some(start)) = (c.pacing.as_mut(), start) {
                pacing.sleep = Some((start, pacing_now_ns(), argument, delay));
            }
        }
        Leaf::LogScriptDeferred => log_resolution_record(boot, b"<HP2_RES> script_deferred=0")?,
        Leaf::LogScriptDeferralReasons => {
            log_resolution_record(boot, b"<HP2_RES> script_deferral_reasons=none")?
        }
        Leaf::LogScriptDeferralSubjects => {
            log_resolution_record(boot, b"<HP2_RES> script_deferral_subjects=none")?
        }
    }
    Ok(())
}
fn log_resolution_record(boot: &BootHost, text: &[u8]) -> RuntimeResult<()> {
    let owner = boot
        .owner
        .as_ref()
        .ok_or_else(|| RuntimeError::new("EngineOwner is unavailable while logging loop results"))?;
    let access = owner.access();
    let category = access.intern_str("Log", hp2_core::name_owner::FindName::Add)?;
    let message = text.iter().copied().map(u32::from).collect::<Vec<_>>();
    access.emit_log(category, &message)
}
