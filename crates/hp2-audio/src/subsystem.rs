//! ALAudio subsystem state and lifecycle, ported from
//! `HarryPotter2/Unreal/ALAudio/Src/ALAudioSubsystem.cpp` at 06bfdd3:
//! `Init`, `Destroy`, `ShutdownAfterError`, `SetViewport`, `RegisterSound`,
//! `UnregisterSound`, and `GetNewStreamStruct`.
//!
//! Rust owns the `Sources`, `Buffers`, and `Streams` tables that the original
//! kept on `UALAudioSubsystem`, along with their mixer resources. Engine
//! state (`USound`, `AActor`, `ULevel`, `UViewport`, file streams, the ogg
//! decoder) is reached only through [`Host`]. The Rust engine owns the UObject
//! and adapts its configuration properties to subsystem calls.

use std::collections::VecDeque;

use crate::mixer::{Clip, ClipId, Listener, MixerControl, PcmFormat, QueueId, VoiceId, VoiceParams};
use crate::output::Output;
pub use crate::ambient::SF_LOOPING;
use crate::fade::FadeMode;
use crate::host::{Host, HostFailed, HostResult, LogKind, SoundInfo};
use crate::lipsync::LipSync;
use crate::stream::{BufferState, MAX_BUFFERS_PER_STREAM, StreamState};
use crate::vec3::Vec3;

/// `MAX_AUDIOCHANNELS` (Init caps `MaxChannels` at this).
pub const MAX_AUDIOCHANNELS: usize = 32;
/// `MAX_AUDIOSTREAMS` (size of the stream slot table).
pub const MAX_AUDIOSTREAMS: usize = 32;
/// `OGGVORBIS_STREAM_CHUNKSIZE`.
pub const OGGVORBIS_STREAM_CHUNKSIZE: i32 = 65536;
/// `XA_STREAM_CHUNKSIZE`.
pub const XA_STREAM_CHUNKSIZE: i32 = 32768;

/// `SF_Streaming` (`UnAudio.h`).
pub const SF_STREAMING: i32 = 4;
/// `SF_Music`.
pub const SF_MUSIC: i32 = 8;
/// `SF_No3D`.
pub const SF_NO3D: i32 = 16;
/// `SF_NoUpdates`.
pub const SF_NO_UPDATES: i32 = 64;
/// `SF_HasLipSync`.
pub const SF_HAS_LIPSYNC: i32 = 128;

/// `0xDEADBEEF` as the `INT` that `USound::Handle` holds while a sound is
/// being registered (and left behind by a failed ogg/XA registration).
pub const HANDLE_PENDING: i32 = 0xDEAD_BEEFu32 as i32;

/// Config values supplied by the Rust engine owner on each call. The UObject
/// retains the properties; initialization writes `roll_off` back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    pub doppler_factor: f32,
    pub music_volume: f32,
    pub sound_volume: f32,
    /// Extra gain for voice sources (dialog and other `SLOT_Talk` or streamed
    /// non-music sounds), `0.0..=1.0`. `1.0` leaves them unchanged. Not in the
    /// original: it comes from `VoiceVolume` in the user's INI.
    pub voice_volume: f32,
    pub roll_off: f32,
    pub max_channels: i32,
    pub use_precache: bool,
    /// `GAudioMaxRadiusMultiplier`.
    pub max_radius_multiplier: f32,
    /// `UseEAX`. Together with `use_mmsystem` selects the DS3D listener orientation branch.
    pub use_eax: bool,
    /// `CompatibilityMode` (MMSYSTEM).
    pub use_mmsystem: bool,
    /// `ReverseStereo`.
    pub reverse_stereo: bool,
}

/// One mixer voice (`ALSource` in the original).
#[derive(Debug)]
pub struct Source {
    /// `USound*` as an opaque handle; 0 is `NULL`.
    pub sound: usize,
    pub source: VoiceId,
    pub params: VoiceParams,
    pub(crate) pending: Vec<QueueId>,
    /// `AActor*` as an opaque handle; 0 is `NULL`.
    pub actor: usize,
    pub location: Vec3,
    pub priority: f32,
    pub radius: f32,
    pub zone_radius: f32,
    pub used_radius: f32,
    pub wanted_radius: f32,
    /// `FTime` tick count of the last update.
    pub last_change: i64,
    pub volume: f32,
    pub fade_duration: f32,
    pub fade_time: f32,
    pub fade_mode: FadeMode,
    pub flags: i32,
    pub id: i32,
    pub started: bool,
    pub paused: bool,
    /// Voice line (see [`Config::voice_volume`]); its gain is scaled live.
    pub voice: bool,
    pub lip_sync: Option<LipSync>,
}

impl Source {
    /// A zeroed voice bound to a mixer slot.
    pub fn empty(source: VoiceId) -> Self {
        Source {
            sound: 0,
            source,
            params: VoiceParams::default(),
            pending: Vec::new(),
            actor: 0,
            location: [0.0; 3],
            priority: 0.0,
            radius: 0.0,
            zone_radius: 0.0,
            used_radius: 0.0,
            wanted_radius: 0.0,
            last_change: 0,
            volume: 0.0,
            fade_duration: 0.0,
            fade_time: 0.0,
            fade_mode: FadeMode::None,
            flags: 0,
            id: 0,
            started: false,
            paused: false,
            voice: false,
            lip_sync: None,
        }
    }

    /// The `AL_GAIN` to publish for a base gain: voice sources get the live
    /// voice scale, everything else is untouched. A scale of exactly `1.0`
    /// returns the base gain bit for bit.
    pub fn output_gain(&self, base: f32, cfg: &Config) -> f32 {
        if self.voice { base * cfg.voice_volume } else { base }
    }
}

/// One OpenAL buffer record (`ALBuffer`).
#[derive(Debug, Default)]
pub struct Buffer {
    pub buffer: u32,
    pub flags: i32,
    pub name: String,
}

/// One streaming slot (`ALStream`). `id` is the engine stream id plus one; 0
/// marks a free slot.
#[derive(Debug)]
pub struct Stream {
    pub st: StreamState,
    /// Owns the refill buffers whose addresses `st.refill` hands to the host.
    pub refill_data: [Option<Box<[u8]>>; MAX_BUFFERS_PER_STREAM],
    pub id: i32,
    pub flags: i32,
    pub processed: i32,
    pub rate: i32,
    pub format: Option<PcmFormat>,
    pub stream_chunk_size: i32,
    pub name: String,
}

impl Stream {
    /// `appMemzero` of an `ALStream`: every field zero, which leaves each
    /// `BufferState` at `QueuedPending` (discriminant 0).
    pub fn empty() -> Self {
        Stream {
            st: StreamState {
                buffers: [0; MAX_BUFFERS_PER_STREAM],
                refill: [0; MAX_BUFFERS_PER_STREAM],
                state: [BufferState::QueuedPending; MAX_BUFFERS_PER_STREAM],
                num_buffers: 0,
                alive: false,
                reset: false,
            },
            refill_data: [None, None, None],
            id: 0,
            flags: 0,
            processed: 0,
            rate: 0,
            format: None,
            stream_chunk_size: 0,
            name: String::new(),
        }
    }

    /// Stores refill buffer `i`, keeping its address in `st.refill[i]` (0 when absent).
    fn set_refill(&mut self, i: usize, data: Option<Box<[u8]>>) {
        self.st.refill[i] = data.as_ref().map_or(0, |b| b.as_ptr() as usize);
        self.refill_data[i] = data;
    }
}

/// Subsystem state owned by the Rust engine's canonical audio resource owner.
#[derive(Debug)]
pub struct Subsystem {
    pub initialized: bool,
    pub(crate) mixer: Option<MixerControl>,
    pub(crate) output: Option<Output>,
    pub(crate) clips: Vec<Option<Clip>>,
    pub(crate) completions: Vec<VecDeque<ClipId>>,
    pub(crate) listener: Listener,
    verification_output: bool,
    /// `UViewport*` as an opaque handle; 0 is `NULL`.
    pub viewport: usize,
    /// Only `ZoneNumber` of the original `RegionListener` is used.
    pub region_listener_zone: i32,
    pub last_position: Vec3,
    /// `LastTime` as an `FTime` tick count.
    pub last_time: i64,
    pub last_realtime: bool,
    pub last_paused: bool,
    pub restart_sounds: bool,
    /// Static `FreeSlot` of `PlaySound`.
    pub free_slot: i32,
    pub sources: Vec<Source>,
    pub buffers: Vec<Buffer>,
    pub streams: Vec<Stream>,
}

impl Subsystem {
    /// The constructor. `last_time` is `appSeconds()` read by the C++ shell.
    pub fn new(last_time: i64) -> Self {
        Subsystem {
            initialized: false,
            mixer: None,
            output: None,
            clips: Vec::new(),
            completions: Vec::new(),
            listener: Listener::default(),
            verification_output: false,
            viewport: 0,
            region_listener_zone: 0,
            last_position: [0.0; 3],
            last_time,
            last_realtime: false,
            last_paused: false,
            restart_sounds: false,
            free_slot: 0,
            sources: Vec::new(),
            buffers: Vec::new(),
            streams: Vec::new(),
        }
    }

    /// Register immutable PCM and return its one-based buffer identifier.
    pub(crate) fn register_clip<H: Host + ?Sized>(
        &mut self,
        host: &mut H,
        format: PcmFormat,
        rate: i32,
        data: &[u8],
    ) -> HostResult<u32> {
        let clip = self.make_clip(host, format, rate, data)?;
        let Some(id) = self.clips.len().checked_add(1).and_then(|n| u32::try_from(n).ok()) else {
            host.app_error("Audio clip identifiers exhausted")?;
            return Err(HostFailed);
        };
        self.clips.push(Some(clip));
        Ok(id)
    }

    /// Replace a retired streaming clip without changing its buffer identifier.
    pub(crate) fn replace_clip<H: Host + ?Sized>(
        &mut self,
        host: &mut H,
        id: u32,
        format: PcmFormat,
        rate: i32,
        data: &[u8],
    ) -> HostResult<()> {
        let Some(index) = id.checked_sub(1).map(|i| i as usize).filter(|&i| i < self.clips.len() && self.clips[i].is_some()) else {
            host.app_error("Invalid audio clip identifier")?;
            return Err(HostFailed);
        };
        let clip = self.make_clip(host, format, rate, data)?;
        self.clips[index] = Some(clip);
        Ok(())
    }

    fn make_clip<H: Host + ?Sized>(
        &mut self,
        host: &mut H,
        format: PcmFormat,
        rate: i32,
        data: &[u8],
    ) -> HostResult<Clip> {
        let result = match (self.mixer.as_mut(), u32::try_from(rate)) {
            (Some(mixer), Ok(rate)) => mixer.clip(format, rate, data),
            _ => Err(crate::mixer::MixerError::InvalidPcm),
        };
        result.map_err(|error| {
            let _ = host.app_error(&format!("Audio mixer: {error}"));
            HostFailed
        })
    }

    /// Drain all mixer completions into their owning source queues.
    pub(crate) fn route_completions(&mut self) {
        let Some(mixer) = self.mixer.as_mut() else { return };
        while let Some(event) = mixer.completion() {
            if let Some(source) = self.sources.iter().position(|s| s.source == event.voice) {
                if let Some(index) = self.sources[source].pending.iter().position(|&id| id == event.queue_id) {
                    self.sources[source].pending.remove(index);
                    self.completions[source].push_back(event.clip.id());
                }
            }
        }
    }

    /// `UALAudioSubsystem::GetFidelityActiveSources`: every started source
    /// that has a sound, as `(sound handle, paused)`, in source order.
    pub fn fidelity_active_sources(&self) -> impl Iterator<Item = (usize, bool)> + '_ {
        self.sources
            .iter()
            .filter(|source| source.sound != 0 && source.started)
            .map(|source| (source.sound, source.paused))
    }

    /// `UALAudioSubsystem::Init`. Returns `Ok(false)` on the original's
    /// `return 0` paths. Writes `roll_off` back into `config`.
    pub fn init<H: Host + ?Sized>(
        &mut self,
        host: &mut H,
        config: &mut Config,
    ) -> HostResult<bool> {
        if self.initialized {
            return Ok(true);
        }
        if config.max_channels == 0 {
            host.log(LogKind::Init, "MaxChannels == 0")?;
            return Ok(false);
        }
        let limit = config.max_channels.clamp(0, MAX_AUDIOCHANNELS as i32) as usize;
        if limit == 0 {
            host.log(LogKind::Init, "ALAudio: couldn't allocate sources")?;
            return Ok(false);
        }

        let verification = crate::verification::enabled();
        let mut listener = Listener::default();
        listener.doppler_factor = config.doppler_factor;
        let create = move |rate, hrtf| -> Result<_, std::io::Error> {
            let pair = if hrtf {
                let binaural = crate::binaural::Binaural::new(rate)
                    .map_err(std::io::Error::other)?;
                crate::mixer::mixer_with_binaural(rate, limit, 128, 4096, binaural)
            } else {
                crate::mixer::mixer(rate, limit, 128, 4096)
            };
            let (mut control, signal) = pair.map_err(std::io::Error::other)?;
            control.set_listener(listener).map_err(std::io::Error::other)?;
            Ok((control, signal))
        };
        let mixer = if verification {
            let (control, signal) = match create(44_100, false) {
                Ok(pair) => pair,
                Err(error) => {
                    host.app_error(&format!("Audio mixer: {error}"))?;
                    return Err(HostFailed);
                }
            };
            if let Err(error) = crate::verification::install(signal, 44_100) {
                host.app_error(&format!("Audio verification: {error}"))?;
                return Err(HostFailed);
            }
            self.verification_output = true;
            control
        } else {
            let (output, control) = match Output::open(move |rate, _layout, hrtf| {
                let (control, signal) = create(rate, hrtf).map_err(|error| error.to_string())?;
                Ok((signal, control))
            }) {
                Ok(pair) => pair,
                Err(error) => {
                    host.app_error(&format!("Audio output: {error}"))?;
                    return Err(HostFailed);
                }
            };
            self.output = Some(output);
            control
        };
        self.sources = (0..limit)
            .map(|index| Source::empty(mixer.voice(index).expect("mixer was created with this voice count")))
            .collect();
        self.completions = (0..limit).map(|_| VecDeque::new()).collect();
        self.mixer = Some(mixer);
        self.streams = (0..MAX_AUDIOSTREAMS).map(|_| Stream::empty()).collect();
        if config.roll_off <= 0.0 {
            config.roll_off = 1.0;
        }
        self.listener = listener;

        self.initialized = true;
        self.last_realtime = false;
        self.last_paused = false;
        host.log(LogKind::Init, "ALAudio: subsystem initialized.")?;
        Ok(true)
    }

    /// `UALAudioSubsystem::Destroy`; the engine owner performs the base-object
    /// teardown and clears `USound::Audio`.
    pub fn destroy<H: Host + ?Sized>(&mut self, host: &mut H, config: &Config) -> HostResult<()> {
        if !self.initialized {
            return Ok(());
        }
        for i in 0..self.sources.len() {
            self.stop_sound_source(host, i)?;
        }
        self.sources.clear();

        if self.viewport != 0 {
            let count = host.sound_count()?;
            let mut sounds = vec![0usize; count];
            host.sound_fill(&mut sounds)?;
            for sound in sounds {
                self.unregister_sound(host, sound, -1)?;
            }
        }

        self.buffers.clear();

        for stream in &self.streams {
            if stream.id != 0 {
                host.gfile_destroy_stream(stream.id - 1)?;
            }
        }
        self.streams.clear();
        self.output = None;
        if self.verification_output {
            if let Err(error) = crate::verification::uninstall() {
                host.app_error(&format!("Audio verification teardown: {error}"))?;
                return Err(HostFailed);
            }
            self.verification_output = false;
        }
        self.mixer = None;
        self.clips.clear();
        self.completions.clear();
        self.initialized = false;
        self.set_viewport(host, config, 0)?;
        host.log(LogKind::Exit, "Audio subsystem shut down.")?;
        Ok(())
    }

    /// `UALAudioSubsystem::ShutdownAfterError` (the `USound::Audio` clearing
    /// is done by the C++ shell).
    pub fn shutdown_after_error<H: Host + ?Sized>(&mut self, host: &mut H) -> HostResult<()> {
        if self.initialized {
            host.log(LogKind::Exit, "UALAudioSubsystem::ShutdownAfterError")?;
        }
        Ok(())
    }

    /// `UALAudioSubsystem::SetViewport`.
    pub fn set_viewport<H: Host + ?Sized>(
        &mut self,
        host: &mut H,
        config: &Config,
        viewport: usize,
    ) -> HostResult<()> {
        for i in 0..self.sources.len() {
            if self.sources[i].started && (self.sources[i].flags & SF_MUSIC) == 0 {
                self.stop_sound_source(host, i)?;
            }
        }
        if self.viewport != viewport {
            self.viewport = viewport;
            self.region_listener_zone = 0;
            if self.viewport != 0 && config.use_precache {
                let count = host.sound_count()?;
                let mut sounds = vec![0usize; count];
                host.sound_fill(&mut sounds)?;
                for sound in sounds {
                    self.register_sound(host, sound)?;
                }
            }
        }
        Ok(())
    }

    /// `UALAudioSubsystem::RegisterSound`. Returns whether the sound is
    /// usable. A failed ogg/XA registration returns `false` without bumping
    /// `RefCount`, as the original does.
    pub fn register_sound<H: Host + ?Sized>(
        &mut self,
        host: &mut H,
        sound: usize,
    ) -> HostResult<bool> {
        if !host.sound_is_registered(sound)? {
            // Avoid recursion as USound->Load calls RegisterSound.
            host.sound_set_handle(sound, HANDLE_PENDING)?;
            let info = host.sound_info(sound)?;
            let flags = info.core_flags | info.working_flags;
            if (flags & SF_STREAMING) != 0 {
                let started = if info.is_ogg {
                    self.register_ogg(host, sound, flags)?
                } else {
                    self.register_xa(host, sound, flags, &info)?
                };
                if !started {
                    return Ok(false);
                }
            } else {
                self.register_wave(host, sound)?;
            }
        }
        // Track how many times a sound object is SUCCESSFULLY registered.
        host.sound_add_ref(sound, 1)?;
        Ok(true)
    }

    /// Ogg Vorbis branch of `RegisterSound`.
    fn register_ogg<H: Host + ?Sized>(
        &mut self,
        host: &mut H,
        sound: usize,
        flags: i32,
    ) -> HostResult<bool> {
        let chunk = OGGVORBIS_STREAM_CHUNKSIZE;
        let chunk_len = chunk as usize;
        let num = MAX_BUFFERS_PER_STREAM;
        let mut prime = vec![0u8; chunk_len * num];
        let refill: [Option<Box<[u8]>>; MAX_BUFFERS_PER_STREAM] =
            std::array::from_fn(|_| Some(vec![0u8; chunk_len].into_boxed_slice()));

        let decoder = host.vorbis_new()?;
        if decoder == 0 {
            return Ok(false);
        }
        let looping = (flags & SF_MUSIC) != 0;
        let id =
            host.gfile_create_ogg_stream(sound, chunk, num as i32, &mut prime, looping, decoder)?;
        if id < 0 {
            let filename = host.sound_filename(sound)?;
            host.log(
                LogKind::DevSound,
                &format!("Failed to register sound: {filename}"),
            )?;
            host.vorbis_free(decoder)?;
            return Ok(false);
        }
        let info = host.vorbis_info(decoder)?;
        if info.pcm_total < chunk as i64 * num as i64 {
            let filename = host.sound_filename(sound)?;
            host.log(
                LogKind::DevSound,
                &format!("Sound is too short for streaming: {filename}"),
            )?;
        }
        host.sound_set_duration(sound, info.time_total as f32)?;

        let index = self.get_new_stream_struct(host)? + 1;
        if index == 0 {
            let filename = host.sound_filename(sound)?;
            host.log(
                LogKind::DevSound,
                &format!("Failed to register sound: {filename}"),
            )?;
            // A successful CreateStream transferred the decoder to the stream.
            host.gfile_destroy_stream(id)?;
            return Ok(false);
        }
        host.sound_add_stream_handle(sound, index)?;
        let path = host.sound_path_name(sound)?;

        let stream = &mut self.streams[(index - 1) as usize];
        stream.flags = flags;
        stream.id = id + 1;
        stream.processed = 0;
        stream.st.alive = true;
        stream.st.reset = false;
        stream.rate = info.rate;
        stream.name = path;
        stream.stream_chunk_size = chunk;
        stream.st.num_buffers = num;
        for (i, data) in refill.into_iter().enumerate().take(num) {
            stream.set_refill(i, data);
            stream.st.state[i] = BufferState::QueuedNoPrefetch;
        }

        let format = match info.channels {
            1 => PcmFormat::Mono16,
            2 => PcmFormat::Stereo16,
            _ => {
                host.app_error("Invalid sound data")?;
                return Err(HostFailed);
            }
        };
        let slot = (index - 1) as usize;
        self.streams[slot].format = Some(format);
        for i in 0..num {
            let buffer = self.register_clip(host, format, info.rate, &prime[i * chunk_len..(i + 1) * chunk_len])?;
            self.streams[slot].st.buffers[i] = buffer;
        }
        for i in 0..num {
            let refill = self.streams[slot].st.refill[i];
            if host.gfile_request_chunk(id, refill)? {
                self.streams[slot].st.state[i] = BufferState::QueuedPending;
            }
        }
        Ok(true)
    }

    /// XA branch of `RegisterSound`.
    fn register_xa<H: Host + ?Sized>(
        &mut self,
        host: &mut H,
        sound: usize,
        flags: i32,
        info: &SoundInfo,
    ) -> HostResult<bool> {
        let decoded_length = info
            .raw_num_samples
            .wrapping_mul(info.raw_bits_per_sample / 8)
            .wrapping_mul(info.raw_num_channels);
        let decoded_chunks = if decoded_length == 0 {
            0
        } else {
            decoded_length.wrapping_sub(1) / XA_STREAM_CHUNKSIZE + 1
        };
        let looping = (flags & SF_LOOPING) != 0;
        let max = MAX_BUFFERS_PER_STREAM as i32;
        let num_buffers = if looping {
            max
        } else {
            decoded_chunks.min(max)
        };
        let needs_ongoing = looping || decoded_chunks > max;

        let chunk = XA_STREAM_CHUNKSIZE;
        let chunk_len = chunk as usize;
        let num = num_buffers.max(0) as usize;
        let mut prime = vec![0u8; chunk_len * num];
        let refill: [Option<Box<[u8]>>; MAX_BUFFERS_PER_STREAM] = std::array::from_fn(|i| {
            if needs_ongoing && i < num {
                Some(vec![0u8; chunk_len].into_boxed_slice())
            } else {
                None
            }
        });

        let id = host.gfile_create_xa_stream(
            sound,
            info.raw_num_samples,
            chunk,
            num as i32,
            &mut prime,
            looping,
        )?;
        if id < 0 {
            let name = host.sound_name(sound)?;
            host.log(
                LogKind::DevSound,
                &format!("Failed to register sound: {name}"),
            )?;
            return Ok(false);
        }
        let index = self.get_new_stream_struct(host)? + 1;
        if index == 0 {
            let name = host.sound_name(sound)?;
            host.log(
                LogKind::DevSound,
                &format!("Failed to register sound: {name}"),
            )?;
            host.gfile_destroy_stream(id)?;
            return Ok(false);
        }
        host.sound_add_stream_handle(sound, index)?;
        let path = host.sound_path_name(sound)?;

        let stream = &mut self.streams[(index - 1) as usize];
        stream.flags = flags;
        stream.id = id + 1;
        stream.processed = 0;
        stream.st.alive = needs_ongoing;
        stream.st.reset = false;
        stream.rate = info.raw_sample_rate;
        stream.name = path;
        stream.stream_chunk_size = chunk;
        stream.st.num_buffers = num;
        for (i, data) in refill.into_iter().enumerate().take(num) {
            stream.set_refill(i, data);
            stream.st.state[i] = BufferState::QueuedNoPrefetch;
        }

        let format = if info.raw_bits_per_sample == 8 {
            let warning = format!("WARNING: 8 bit sound detected [{}]", stream.name);
            host.log(LogKind::DevSound, &warning)?;
            if info.raw_num_channels == 1 {
                PcmFormat::Mono8
            } else {
                PcmFormat::Stereo8
            }
        } else if info.raw_num_channels == 1 {
            PcmFormat::Mono16
        } else {
            PcmFormat::Stereo16
        };
        let slot = (index - 1) as usize;
        self.streams[slot].format = Some(format);
        for i in 0..num {
            let buffer = self.register_clip(host, format, info.raw_sample_rate, &prime[i * chunk_len..(i + 1) * chunk_len])?;
            self.streams[slot].st.buffers[i] = buffer;
        }
        for i in 0..num {
            let refill = self.streams[slot].st.refill[i];
            if refill != 0 && host.gfile_request_chunk(id, refill)? {
                self.streams[slot].st.state[i] = BufferState::QueuedPending;
            }
        }
        Ok(true)
    }

    /// Wave branch of `RegisterSound`: loads the samples, makes one static
    /// buffer, and unloads the samples. Only the handle is set on failure.
    fn register_wave<H: Host + ?Sized>(&mut self, host: &mut H, sound: usize) -> HostResult<()> {
        host.sound_load_data(sound)?;
        let wave = host.sound_wave_info(sound)?;
        let flags = if wave.sample_loops_num != 0 {
            SF_LOOPING
        } else {
            0
        };
        let format = if wave.bits_per_sample == 8 {
            let path = host.sound_path_name(sound)?;
            host.log(
                LogKind::DevSound,
                &format!("WARNING: 8 bit sound detected [{path}]"),
            )?;
            if wave.channels == 1 {
                PcmFormat::Mono8
            } else {
                PcmFormat::Stereo8
            }
        } else if wave.channels == 1 {
            PcmFormat::Mono16
        } else {
            PcmFormat::Stereo16
        };

        let Ok(size) = usize::try_from(wave.sample_data_size) else {
            host.app_error("Invalid sound data")?;
            return Err(HostFailed);
        };
        if wave.sample_data == 0 || size > isize::MAX as usize {
            host.app_error("Invalid sound data")?;
            return Err(HostFailed);
        }
        // SAFETY: the host guarantees that this loaded sample range stays valid until unload.
        let data = unsafe { std::slice::from_raw_parts(wave.sample_data as *const u8, size) };
        let buffer = self.register_clip(host, format, wave.samples_per_sec, data)?;
        host.sound_unload_data(sound)?;
        let name = host.sound_path_name(sound)?;
        self.buffers.push(Buffer { buffer, flags, name });
        host.sound_set_handle(sound, self.buffers.len() as i32)?;
        Ok(())
    }

    /// `UALAudioSubsystem::UnregisterSound`. `id == -1` matches every voice
    /// playing `sound`; otherwise voices with that id.
    pub fn unregister_sound<H: Host + ?Sized>(
        &mut self,
        host: &mut H,
        sound: usize,
        id: i32,
    ) -> HostResult<()> {
        for i in 0..self.sources.len() {
            let matches = if id == -1 {
                self.sources[i].sound != 0 && self.sources[i].sound == sound
            } else {
                self.sources[i].sound != 0 && self.sources[i].id == id
            };
            if matches {
                self.old_stop_sound(host, i)?;
            }
        }

        let count = host.sound_add_ref(sound, -1)?;
        if host.sound_get_handle(sound, id)? != 0 {
            let working_flags = host.sound_info(sound)?.working_flags;
            if (working_flags & SF_STREAMING) != 0 {
                if id == -1 {
                    let n = host.sound_playing_stream_count(sound)?;
                    let mut handles = vec![0i32; n];
                    host.sound_playing_stream_fill(sound, &mut handles)?;
                    for handle in handles {
                        self.destroy_stream_slot(host, (handle - 1) as usize)?;
                    }
                    host.sound_unbind_all_streams(sound)?;
                    host.sound_delete_all_stream_handles(sound)?;
                } else {
                    let handle = host.sound_get_handle(sound, id)?;
                    self.destroy_stream_slot(host, (handle - 1) as usize)?;
                    host.sound_unbind_stream(sound, id)?;
                    host.sound_delete_stream_handle(sound, handle)?;
                }
            } else if count == 0 {
                let i = (host.sound_get_handle(sound, -1)? - 1) as usize;
                let buffer = self.buffers[i].buffer;
                if let Some(index) = buffer.checked_sub(1) {
                    self.clips[index as usize] = None;
                }
                self.buffers[i].buffer = 0;
                self.buffers[i].flags = 0;
                host.sound_set_handle(sound, 0)?;
            }
        }
        Ok(())
    }

    /// Stops and frees one stream slot and its owned refill data.
    fn destroy_stream_slot<H: Host + ?Sized>(
        &mut self,
        host: &mut H,
        slot: usize,
    ) -> HostResult<()> {
        let stream = &mut self.streams[slot];
        host.gfile_destroy_stream(stream.id - 1)?;
        for &buffer in &stream.st.buffers[..stream.st.num_buffers] {
            if let Some(index) = buffer.checked_sub(1) {
                self.clips[index as usize] = None;
            }
        }
        *stream = Stream::empty();
        Ok(())
    }

    /// `UALAudioSubsystem::GetNewStreamStruct`: claims the first free stream
    /// slot and returns its index, or -1 when all are in use.
    pub fn get_new_stream_struct<H: Host + ?Sized>(&mut self, host: &mut H) -> HostResult<i32> {
        for (i, stream) in self.streams.iter_mut().enumerate() {
            if stream.id == 0 {
                *stream = Stream::empty();
                return Ok(i as i32);
            }
        }
        host.log(
            LogKind::DevSound,
            &format!("More than {MAX_AUDIOSTREAMS} streams in use"),
        )?;
        Ok(-1)
    }
}
