//! Linux playback through the PulseAudio protocol, including PipeWire's Pulse server.
//!
//! The selected sink is pinned for the lifetime of the stream. Unknown route or
//! channel metadata is reported rather than silently selecting a stereo route.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::mixer::{MixerSignal, Speaker, SpeakerLayout};
use crate::output_route;

#[repr(C)]
#[derive(Clone, Copy)]
struct SampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct ChannelMap {
    channels: u8,
    map: [c_int; 32],
}
#[repr(C)]
struct Volume {
    channels: u8,
    values: [u32; 32],
}
#[repr(C)]
struct SinkPort {
    name: *const c_char,
    description: *const c_char,
    priority: u32,
    available: c_int,
}
#[repr(C)]
struct SinkInfo {
    name: *const c_char,
    index: u32,
    description: *const c_char,
    sample_spec: SampleSpec,
    channel_map: ChannelMap,
    owner_module: u32,
    volume: Volume,
    mute: c_int,
    monitor_source: u32,
    monitor_source_name: *const c_char,
    latency: u64,
    driver: *const c_char,
    flags: c_int,
    proplist: *const c_void,
    configured_latency: u64,
    base_volume: u32,
    state: c_int,
    n_volume_steps: u32,
    card: u32,
    n_ports: u32,
    ports: *const *const SinkPort,
    active_port: *const SinkPort,
}
#[repr(C)]
struct ServerInfo {
    user_name: *const c_char,
    host_name: *const c_char,
    server_version: *const c_char,
    server_name: *const c_char,
    sample_spec: SampleSpec,
    default_sink_name: *const c_char,
    default_source_name: *const c_char,
    cookie: u32,
    channel_map: ChannelMap,
}

type Handle = c_void;
#[link(name = "pulse")]
unsafe extern "C" {
    fn pa_mainloop_new() -> *mut Handle;
    fn pa_mainloop_free(m: *mut Handle);
    fn pa_mainloop_get_api(m: *mut Handle) -> *mut Handle;
    fn pa_mainloop_iterate(m: *mut Handle, block: c_int, retval: *mut c_int) -> c_int;
    fn pa_context_new(api: *mut Handle, name: *const c_char) -> *mut Handle;
    fn pa_context_connect(c: *mut Handle, server: *const c_char, flags: c_int, api: *const c_void) -> c_int;
    fn pa_context_get_state(c: *const Handle) -> c_int;
    fn pa_context_disconnect(c: *mut Handle);
    fn pa_context_unref(c: *mut Handle);
    fn pa_context_get_server_info(
        c: *mut Handle,
        cb: unsafe extern "C" fn(*mut Handle, *const ServerInfo, *mut c_void),
        data: *mut c_void,
    ) -> *mut Handle;
    fn pa_context_get_sink_info_by_name(
        c: *mut Handle,
        name: *const c_char,
        cb: unsafe extern "C" fn(*mut Handle, *const SinkInfo, c_int, *mut c_void),
        data: *mut c_void,
    ) -> *mut Handle;
    fn pa_operation_get_state(op: *const Handle) -> c_int;
    fn pa_operation_unref(op: *mut Handle);
    fn pa_proplist_gets(p: *const Handle, key: *const c_char) -> *const c_char;
    fn pa_stream_new(
        c: *mut Handle,
        name: *const c_char,
        spec: *const SampleSpec,
        map: *const ChannelMap,
    ) -> *mut Handle;
    fn pa_stream_connect_playback(
        s: *mut Handle,
        device: *const c_char,
        attr: *const c_void,
        flags: c_int,
        volume: *const c_void,
        sync: *mut Handle,
    ) -> c_int;
    fn pa_stream_get_state(s: *const Handle) -> c_int;
    fn pa_stream_set_write_callback(
        s: *mut Handle,
        cb: Option<unsafe extern "C" fn(*mut Handle, usize, *mut c_void)>,
        data: *mut c_void,
    );
    fn pa_stream_begin_write(s: *mut Handle, data: *mut *mut c_void, bytes: *mut usize) -> c_int;
    fn pa_stream_cancel_write(s: *mut Handle) -> c_int;
    fn pa_stream_write(
        s: *mut Handle,
        data: *const c_void,
        bytes: usize,
        free: Option<unsafe extern "C" fn(*mut c_void)>,
        offset: i64,
        seek: c_int,
    ) -> c_int;
    fn pa_stream_disconnect(s: *mut Handle) -> c_int;
    fn pa_stream_unref(s: *mut Handle);
}

struct Pulse {
    mainloop: *mut Handle,
    context: *mut Handle,
    stream: *mut Handle,
}
impl Drop for Pulse {
    fn drop(&mut self) {
        // SAFETY: all handles were created on this thread and are released in reverse order.
        unsafe {
            if !self.stream.is_null() {
                pa_stream_set_write_callback(self.stream, None, ptr::null_mut());
                pa_stream_disconnect(self.stream);
                pa_stream_unref(self.stream);
            }
            if !self.context.is_null() {
                pa_context_disconnect(self.context);
                pa_context_unref(self.context);
            }
            if !self.mainloop.is_null() {
                pa_mainloop_free(self.mainloop);
            }
        }
    }
}
impl Pulse {
    fn connect() -> Result<Self, String> {
        let mut p = Self { mainloop: ptr::null_mut(), context: ptr::null_mut(), stream: ptr::null_mut() };
        // SAFETY: Pulse objects are checked for null and remain confined to this thread.
        unsafe {
            p.mainloop = pa_mainloop_new();
            if p.mainloop.is_null() {
                return Err("cannot create PulseAudio mainloop".into());
            }
            p.context = pa_context_new(pa_mainloop_get_api(p.mainloop), c"hp2-audio".as_ptr());
            if p.context.is_null() || pa_context_connect(p.context, ptr::null(), 0, ptr::null()) < 0 {
                return Err("cannot connect to PulseAudio server".into());
            }
            loop {
                match pa_context_get_state(p.context) {
                    4 => break,
                    5 | 6 => return Err("PulseAudio connection failed".into()),
                    _ => p.iterate(true)?,
                }
            }
        }
        Ok(p)
    }
    fn iterate(&self, block: bool) -> Result<(), String> {
        // SAFETY: the mainloop belongs to this thread and stays live throughout the call.
        if unsafe { pa_mainloop_iterate(self.mainloop, i32::from(block), ptr::null_mut()) } < 0 {
            Err("PulseAudio mainloop failed".into())
        } else {
            Ok(())
        }
    }
    fn wait_operation(&self, op: *mut Handle) -> Result<(), String> {
        if op.is_null() {
            return Err("PulseAudio query could not be started".into());
        }
        let result = loop {
            // SAFETY: op is a live operation owned by this scope.
            let state = unsafe { pa_operation_get_state(op) };
            if state != 0 {
                break if state == 1 { Ok(()) } else { Err("PulseAudio query cancelled".into()) };
            }
            if let Err(e) = self.iterate(true) {
                break Err(e);
            }
            // SAFETY: context remains live until Pulse is dropped.
            if unsafe { pa_context_get_state(self.context) } != 4 {
                break Err("PulseAudio connection lost".into());
            }
        };
        // SAFETY: releases the operation after its last use.
        unsafe {
            pa_operation_unref(op);
        }
        result
    }
}

struct Sink {
    spec: SampleSpec,
    map: ChannelMap,
    headphones: Option<bool>,
}
struct SinkQuery {
    sink: Option<Sink>,
    failed: bool,
}

unsafe extern "C" fn server_info(_: *mut Handle, info: *const ServerInfo, data: *mut c_void) {
    // SAFETY: the query passes valid storage and Pulse keeps info alive during the callback.
    unsafe {
        let result = &mut *data.cast::<Option<CString>>();
        if !info.is_null() && !(*info).default_sink_name.is_null() {
            *result = Some(CStr::from_ptr((*info).default_sink_name).to_owned());
        }
    }
}
unsafe extern "C" fn sink_info(_: *mut Handle, info: *const SinkInfo, eol: c_int, data: *mut c_void) {
    // SAFETY: storage is live for the query and Pulse owns the callback structures.
    unsafe {
        let query = &mut *data.cast::<SinkQuery>();
        if eol < 0 {
            query.failed = true;
            return;
        }
        if eol != 0 || info.is_null() {
            return;
        }
        let info = &*info;
        if info.name.is_null() {
            query.failed = true;
            return;
        }
        let port = if info.active_port.is_null() || (*info.active_port).name.is_null() {
            None
        } else {
            Some(CStr::from_ptr((*info.active_port).name).to_string_lossy().to_ascii_lowercase())
        };
        let form = if info.proplist.is_null() {
            None
        } else {
            let value = pa_proplist_gets(info.proplist, c"device.form_factor".as_ptr());
            if value.is_null() {
                None
            } else {
                Some(CStr::from_ptr(value).to_string_lossy().to_ascii_lowercase())
            }
        };
        let headphones = classify_route(port.as_deref(), form.as_deref());
        query.sink = Some(Sink { spec: info.sample_spec, map: info.channel_map, headphones });
    }
}
fn classify_route(port: Option<&str>, form: Option<&str>) -> Option<bool> {
    if let Some(port) = port {
        if port.contains("headphone") || port.contains("headset") {
            return Some(true);
        }
        if port.contains("speaker")
            || port.contains("lineout")
            || port.contains("line-out")
            || port.contains("hdmi")
        {
            return Some(false);
        }
    }
    match form {
        Some("headphone" | "headset") => Some(true),
        Some("speaker" | "internal" | "hifi" | "tv" | "receiver" | "car" | "handset") => Some(false),
        _ => None,
    }
}
fn discover(p: &Pulse) -> Result<Sink, String> {
    let mut name: Option<CString> = None;
    // SAFETY: callbacks access stack storage only until the synchronous wait completes.
    let op = unsafe {
        pa_context_get_server_info(p.context, server_info, (&mut name as *mut Option<CString>).cast())
    };
    p.wait_operation(op)?;
    let name = name.ok_or_else(|| "PulseAudio has no identifiable default sink".to_owned())?;
    let mut query = SinkQuery { sink: None, failed: false };
    // SAFETY: name and query live until the operation has completed.
    let op = unsafe {
        pa_context_get_sink_info_by_name(
            p.context,
            name.as_ptr(),
            sink_info,
            (&mut query as *mut SinkQuery).cast(),
        )
    };
    p.wait_operation(op)?;
    if query.failed {
        return Err("PulseAudio sink query failed".into());
    }
    query.sink.ok_or_else(|| "PulseAudio default sink disappeared".into())
}
fn layout(map: &ChannelMap) -> Result<SpeakerLayout, String> {
    if map.channels == 0 || map.channels > 8 {
        return Err(format!("unsupported PulseAudio channel count {}", map.channels));
    }
    let mut speakers = Vec::with_capacity(map.channels as usize);
    for &position in &map.map[..map.channels as usize] {
        speakers.push(match position {
            0 => Speaker::Mono,
            1 => Speaker::FrontLeft,
            2 => Speaker::FrontRight,
            3 => Speaker::FrontCenter,
            4 => Speaker::RearCenter,
            5 => Speaker::RearLeft,
            6 => Speaker::RearRight,
            7 => Speaker::Lfe,
            8 => Speaker::FrontLeftCenter,
            9 => Speaker::FrontRightCenter,
            10 => Speaker::SideLeft,
            11 => Speaker::SideRight,
            _ => return Err(format!("unsupported PulseAudio channel position {position}")),
        });
    }
    SpeakerLayout::new(&speakers).ok_or_else(|| "invalid PulseAudio speaker layout".into())
}

// A single Pulse request can require several shared-memory blocks.
fn write_blocks(
    mut remaining: usize,
    frame_bytes: usize,
    mut write: impl FnMut(usize) -> Option<usize>,
) -> bool {
    while remaining != 0 {
        let Some(bytes) = write(remaining) else {
            return false;
        };
        if bytes == 0 || bytes > remaining || bytes % frame_bytes != 0 {
            return false;
        }
        remaining -= bytes;
    }
    true
}

struct Callback {
    signal: MixerSignal,
    channels: usize,
    failed: Arc<AtomicBool>,
}
unsafe extern "C" fn write_callback(stream: *mut Handle, requested: usize, data: *mut c_void) {
    // SAFETY: the callback storage outlives the registered callback and is used only by this thread.
    let callback = unsafe { &mut *data.cast::<Callback>() };
    let frame_bytes = callback.channels * std::mem::size_of::<f32>();
    let requested = requested - requested % frame_bytes;
    // Pulse may provide a smaller shared-memory block than requested. Fill the
    // entire request, or playback can remain stuck below its prebuffer target.
    let success = write_blocks(requested, frame_bytes, |remaining| {
        let mut bytes = remaining;
        let mut buffer = ptr::null_mut();
        // SAFETY: Pulse provides a writable buffer valid until write/cancel.
        unsafe {
            if pa_stream_begin_write(stream, &mut buffer, &mut bytes) < 0 {
                return None;
            }
            bytes -= bytes % frame_bytes;
            if buffer.is_null()
                || bytes == 0
                || bytes > remaining
                || !(buffer as usize).is_multiple_of(std::mem::align_of::<f32>())
            {
                pa_stream_cancel_write(stream);
                return None;
            }
            let samples = std::slice::from_raw_parts_mut(buffer.cast::<f32>(), bytes / 4);
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                callback.signal.render_interleaved(samples)
            }));
            if result.is_err() {
                pa_stream_cancel_write(stream);
                return None;
            }
            if pa_stream_write(stream, buffer, bytes, None, 0, 0) < 0 {
                return None;
            }
        }
        Some(bytes)
    });
    if !success {
        callback.failed.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod pulse_write_tests {
    use super::write_blocks;

    #[test]
    fn partial_blocks_deliver_the_entire_request_and_stop_on_bad_progress() {
        let source: Vec<u8> = (0..88_200).map(|i| (i % 251) as u8).collect();
        let mut delivered = Vec::new();
        let mut requests = Vec::new();
        assert!(write_blocks(source.len(), 8, |remaining| {
            requests.push(remaining);
            let bytes = remaining.min(65_472);
            let start = delivered.len();
            delivered.extend_from_slice(&source[start..start + bytes]);
            Some(bytes)
        }));
        assert_eq!(requests, [88_200, 22_728]);
        assert_eq!(delivered, source);

        for invalid in [None, Some(0), Some(7), Some(16)] {
            let mut calls = 0;
            assert!(!write_blocks(8, 8, |_| {
                calls += 1;
                invalid
            }));
            assert_eq!(calls, 1);
        }
        assert!(write_blocks(0, 8, |_| panic!("empty request must not write")));
    }
}

/// A running PulseAudio output stream.
pub(crate) struct Output {
    thread: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    sample_rate: u32,
}
impl std::fmt::Debug for Output {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Output").field("sample_rate", &self.sample_rate).finish_non_exhaustive()
    }
}
impl Output {
    /// Discover the default sink and construct the signal for its exact rate and layout.
    pub(crate) fn open<C: Send + 'static>(
        create: impl FnOnce(u32, SpeakerLayout, bool) -> Result<(MixerSignal, C), String> + Send + 'static,
    ) -> Result<(Self, C), String> {
        let stop = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::sync_channel(1);
        let thread_stop = Arc::clone(&stop);
        let thread_failed = Arc::clone(&failed);
        let thread = thread::Builder::new()
            .name("hp2-pulse".into())
            .spawn(move || {
                let run = || -> Result<(), String> {
                    let mut pulse = match Pulse::connect() {
                        Ok(pulse) => pulse,
                        Err(pulse_error) => {
                            return alsa_output(create, &sender, &thread_stop).map_err(|error| {
                                format!(
                                    "PulseAudio unavailable ({pulse_error}); ALSA fallback failed: {error}"
                                )
                            });
                        }
                    };
                    let sink = discover(&pulse)?;
                    if sink.spec.rate == 0 || sink.spec.channels != sink.map.channels {
                        return Err("invalid PulseAudio sink format".into());
                    }
                    let layout = layout(&sink.map)?;
                    let headphones = output_route::hrtf_for_route(sink.headphones)?;
                    let (mut signal, control) = create(sink.spec.rate, layout, headphones)?;
                    signal
                        .set_layout(layout)
                        .map_err(|error| format!("cannot configure PulseAudio speaker layout: {error}"))?;
                    let mut callback = Callback {
                        signal,
                        channels: sink.map.channels as usize,
                        failed: Arc::clone(&thread_failed),
                    };
                    // Pulse's native-endian float format is 5 on little-endian and 6 on big-endian systems.
                    let spec = SampleSpec {
                        format: if cfg!(target_endian = "little") { 5 } else { 6 },
                        rate: sink.spec.rate,
                        channels: sink.spec.channels,
                    };
                    // SAFETY: all structures and callback data remain live until stream teardown.
                    unsafe {
                        pulse.stream = pa_stream_new(pulse.context, c"HP2 audio".as_ptr(), &spec, &sink.map);
                        if pulse.stream.is_null() {
                            return Err("cannot create PulseAudio stream".into());
                        }
                        pa_stream_set_write_callback(
                            pulse.stream,
                            Some(write_callback),
                            (&mut callback as *mut Callback).cast(),
                        );
                        if pa_stream_connect_playback(
                            pulse.stream,
                            ptr::null(),
                            ptr::null(),
                            0,
                            ptr::null(),
                            ptr::null_mut(),
                        ) < 0
                        {
                            return Err("cannot connect PulseAudio playback stream".into());
                        }
                        loop {
                            match pa_stream_get_state(pulse.stream) {
                                2 => break,
                                3 | 4 => return Err("PulseAudio playback stream failed".into()),
                                _ => pulse.iterate(true)?,
                            }
                        }
                    }
                    if sender.send(Ok((sink.spec.rate, control))).is_err() {
                        return Ok(());
                    }
                    while !thread_stop.load(Ordering::Relaxed) && !thread_failed.load(Ordering::Relaxed) {
                        pulse.iterate(false)?;
                        // SAFETY: both handles remain live while the stream runs.
                        if unsafe {
                            pa_context_get_state(pulse.context) != 4 || pa_stream_get_state(pulse.stream) != 2
                        } {
                            return Err("PulseAudio playback disconnected".into());
                        }
                        thread::sleep(Duration::from_millis(2));
                    }
                    // Unregister before callback storage is dropped.
                    unsafe {
                        pa_stream_set_write_callback(pulse.stream, None, ptr::null_mut());
                    }
                    Ok(())
                };
                if let Err(error) = run() {
                    thread_failed.store(true, Ordering::Relaxed);
                    let _ = sender.send(Err(error));
                }
            })
            .map_err(|e| format!("cannot start PulseAudio thread: {e}"))?;
        match receiver.recv() {
            Ok(Ok((sample_rate, control))) => {
                Ok((Self { thread: Some(thread), stop, failed, sample_rate }, control))
            }
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                let _ = thread.join();
                Err("PulseAudio thread stopped during initialization".into())
            }
        }
    }
    pub(crate) fn has_stream_error(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[repr(C)]
struct AlsaMap {
    channels: u32,
    positions: [u32; 0],
}
#[repr(C)]
struct AlsaMapQuery {
    kind: c_int,
    map: AlsaMap,
}

#[link(name = "asound")]
unsafe extern "C" {
    fn snd_pcm_open(pcm: *mut *mut Handle, name: *const c_char, stream: c_int, mode: c_int) -> c_int;
    fn snd_pcm_close(pcm: *mut Handle) -> c_int;
    fn snd_pcm_query_chmaps(pcm: *mut Handle) -> *mut *mut AlsaMapQuery;
    fn snd_pcm_free_chmaps(maps: *mut *mut AlsaMapQuery);
    fn snd_pcm_get_chmap(pcm: *mut Handle) -> *mut AlsaMap;
    fn snd_pcm_hw_params_malloc(params: *mut *mut Handle) -> c_int;
    fn snd_pcm_hw_params_free(params: *mut Handle);
    fn snd_pcm_hw_params_any(pcm: *mut Handle, params: *mut Handle) -> c_int;
    fn snd_pcm_hw_params_set_access(pcm: *mut Handle, params: *mut Handle, access: c_int) -> c_int;
    fn snd_pcm_hw_params_set_format(pcm: *mut Handle, params: *mut Handle, format: c_int) -> c_int;
    fn snd_pcm_hw_params_test_channels(pcm: *mut Handle, params: *mut Handle, channels: u32) -> c_int;
    fn snd_pcm_set_params(
        pcm: *mut Handle,
        format: c_int,
        access: c_int,
        channels: u32,
        rate: u32,
        resample: c_int,
        latency: u32,
    ) -> c_int;
    fn snd_pcm_writei(pcm: *mut Handle, buffer: *const c_void, frames: usize) -> isize;
    fn snd_pcm_recover(pcm: *mut Handle, error: c_int, silent: c_int) -> c_int;
    fn snd_strerror(error: c_int) -> *const c_char;
    fn free(ptr: *mut c_void);
}
struct Alsa(*mut Handle);
impl Drop for Alsa {
    fn drop(&mut self) {
        // SAFETY: the handle was opened successfully and is owned by this worker.
        unsafe {
            snd_pcm_close(self.0);
        }
    }
}
fn alsa_error(code: c_int) -> String {
    // SAFETY: ALSA returns a static NUL-terminated description for every error code.
    unsafe { CStr::from_ptr(snd_strerror(code)).to_string_lossy().into_owned() }
}
fn alsa_layout(positions: &[u32]) -> Option<SpeakerLayout> {
    let mut speakers = [Speaker::Mono; 8];
    if positions.is_empty() || positions.len() > speakers.len() {
        return None;
    }
    for (speaker, position) in speakers.iter_mut().zip(positions) {
        *speaker = match *position {
            2 => Speaker::Mono,
            3 => Speaker::FrontLeft,
            4 => Speaker::FrontRight,
            5 => Speaker::RearLeft,
            6 => Speaker::RearRight,
            7 => Speaker::FrontCenter,
            8 => Speaker::Lfe,
            9 => Speaker::SideLeft,
            10 => Speaker::SideRight,
            11 => Speaker::RearCenter,
            12 => Speaker::FrontLeftCenter,
            13 => Speaker::FrontRightCenter,
            _ => return None,
        };
    }
    SpeakerLayout::new(&speakers[..positions.len()])
}
fn alsa_default_layout(count: u32) -> Option<SpeakerLayout> {
    use Speaker::{
        FrontCenter as Fc, FrontLeft as Fl, FrontRight as Fr, Lfe, Mono, RearCenter as Rc, RearLeft as Rl,
        RearRight as Rr, SideLeft as Sl, SideRight as Sr,
    };
    let speakers: &[Speaker] = match count {
        1 => &[Mono],
        2 => &[Fl, Fr],
        4 => &[Fl, Fr, Rl, Rr],
        6 => &[Fl, Fr, Sl, Sr, Fc, Lfe],
        7 => &[Fl, Fr, Fc, Lfe, Rc, Sl, Sr],
        8 => &[Fl, Fr, Rl, Rr, Fc, Lfe, Sl, Sr],
        _ => return None,
    };
    SpeakerLayout::new(speakers)
}
fn alsa_default_supported_layout(pcm: &Alsa) -> Result<SpeakerLayout, String> {
    let mut params = ptr::null_mut();
    // SAFETY: ALSA initializes the parameter object and all calls use the open PCM.
    unsafe {
        let result = snd_pcm_hw_params_malloc(&mut params);
        if result < 0 {
            return Err(alsa_error(result));
        }
        let result = (|| {
            let status = snd_pcm_hw_params_any(pcm.0, params);
            if status < 0 {
                return Err(alsa_error(status));
            }
            let status = snd_pcm_hw_params_set_access(pcm.0, params, 3);
            if status < 0 {
                return Err(alsa_error(status));
            }
            let status = snd_pcm_hw_params_set_format(
                pcm.0,
                params,
                if cfg!(target_endian = "little") { 14 } else { 15 },
            );
            if status < 0 {
                return Err(alsa_error(status));
            }
            [8, 7, 6, 4, 2, 1]
                .into_iter()
                .find(|count| snd_pcm_hw_params_test_channels(pcm.0, params, *count) >= 0)
                .and_then(alsa_default_layout)
                .ok_or_else(|| "ALSA default PCM has no supported channel count".to_owned())
        })();
        snd_pcm_hw_params_free(params);
        result
    }
}
fn alsa_output<C>(
    create: impl FnOnce(u32, SpeakerLayout, bool) -> Result<(MixerSignal, C), String>,
    sender: &mpsc::SyncSender<Result<(u32, C), String>>,
    stop: &AtomicBool,
) -> Result<(), String> {
    let mut raw = ptr::null_mut();
    // SAFETY: the returned PCM handle is checked and owned by Alsa on success.
    let result = unsafe { snd_pcm_open(&mut raw, c"default".as_ptr(), 0, 0) };
    if result < 0 {
        return Err(alsa_error(result));
    }
    let pcm = Alsa(raw);
    // The queried maps describe the PCM itself, not a guessed channel-count convention.
    let maps = unsafe { snd_pcm_query_chmaps(pcm.0) };
    let have_maps = !maps.is_null();
    let mut selected = None;
    // SAFETY: ALSA returns a null-terminated array of live map allocations.
    if have_maps {
        unsafe {
            let mut entry = maps;
            while !(*entry).is_null() {
                let map = &(**entry).map;
                if (1..=8).contains(&map.channels) {
                    let positions = std::slice::from_raw_parts(map.positions.as_ptr(), map.channels as usize);
                    if let Some(candidate) = alsa_layout(positions)
                        && selected
                            .as_ref()
                            .is_none_or(|current: &SpeakerLayout| candidate.channels() > current.channels())
                    {
                        selected = Some(candidate);
                    }
                }
                entry = entry.add(1);
            }
            snd_pcm_free_chmaps(maps);
        }
    }
    let selected = if have_maps {
        selected.ok_or_else(|| "ALSA default PCM has no supported channel map".to_owned())?
    } else {
        alsa_default_supported_layout(&pcm)?
    };
    let rate = 48_000;
    // ALSA's software conversion permits a native f32 stream without changing the requested channel map.
    let result = unsafe {
        snd_pcm_set_params(
            pcm.0,
            if cfg!(target_endian = "little") { 14 } else { 15 },
            3,
            selected.channels() as u32,
            rate,
            1,
            40_000,
        )
    };
    if result < 0 {
        return Err(alsa_error(result));
    }
    // The active map may differ from the candidate if a plugin or device chooses its own ordering.
    let actual = unsafe { snd_pcm_get_chmap(pcm.0) };
    let layout = if actual.is_null() {
        alsa_default_layout(selected.channels() as u32)
            .ok_or_else(|| "ALSA default PCM has no standard channel order".to_owned())?
    } else {
        // SAFETY: ALSA allocates this variable-sized structure with malloc.
        unsafe {
            let count = (*actual).channels as usize;
            let result = if count <= 8 {
                alsa_layout(std::slice::from_raw_parts((*actual).positions.as_ptr(), count))
            } else {
                None
            };
            free(actual.cast());
            result
        }
        .ok_or_else(|| "ALSA default PCM has an unsupported active channel map".to_owned())?
    };
    if layout.channels() != selected.channels() {
        return Err("ALSA changed the configured channel count".into());
    }
    let hrtf = output_route::hrtf_for_route(None)?;
    let (mut signal, control) = create(rate, layout, hrtf)?;
    signal.set_layout(layout).map_err(|error| format!("cannot configure ALSA speaker layout: {error}"))?;
    if sender.send(Ok((rate, control))).is_err() {
        return Ok(());
    }
    let mut samples = vec![0.0_f32; 512 * layout.channels()];
    while !stop.load(Ordering::Relaxed) {
        signal.render_interleaved(&mut samples);
        let mut written = 0;
        while written < 512 && !stop.load(Ordering::Relaxed) {
            // SAFETY: the slice contains the remaining interleaved frames.
            let result = unsafe {
                snd_pcm_writei(pcm.0, samples[written * layout.channels()..].as_ptr().cast(), 512 - written)
            };
            if result < 0 {
                let recovered = unsafe { snd_pcm_recover(pcm.0, result as c_int, 1) };
                if recovered < 0 {
                    return Err(alsa_error(recovered));
                }
            } else if result == 0 {
                return Err("ALSA made no playback progress".into());
            } else {
                written += result as usize;
            }
        }
    }
    Ok(())
}
