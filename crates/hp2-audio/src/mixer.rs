//! Bounded, real-time spatial mixer.
//!
//! Create the pair with [`mixer`], passing the device's actual sample rate, then
//! give the signal to the output device. The same signal can be sampled offline.
//! All control calls are nonblocking; a full command queue is reported to the
//! caller. Drain completions regularly: until drained they occupy queue capacity.
//! Clip storage is returned to the control thread with each completion, so the
//! callback never frees PCM. Destroy the signal outside the audio callback.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::binaural::{Binaural, BinauralSource};
use oddio::Signal;
use rtrb::{Consumer, Producer, RingBuffer};

/// A channel position in the device's native interleaving order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    Mono,
    FrontLeft,
    FrontRight,
    FrontCenter,
    FrontLeftCenter,
    FrontRightCenter,
    Lfe,
    RearLeft,
    RearRight,
    SideLeft,
    SideRight,
    RearCenter,
}

/// An ordered device channel map, containing at most eight channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeakerLayout {
    speakers: [Speaker; 8],
    channels: usize,
}

impl SpeakerLayout {
    /// Constructs a layout from distinct channel positions.
    pub fn new(speakers: &[Speaker]) -> Option<Self> {
        if speakers.is_empty()
            || speakers.len() > 8
            || speakers.iter().enumerate().any(|(i, speaker)| speakers[..i].contains(speaker))
            || (speakers.contains(&Speaker::Mono) && speakers.len() != 1)
            || speakers.iter().all(|speaker| *speaker == Speaker::Lfe)
        {
            return None;
        }
        let mut layout = Self { speakers: [Speaker::Mono; 8], channels: speakers.len() };
        layout.speakers[..speakers.len()].copy_from_slice(speakers);
        Some(layout)
    }

    /// Number of interleaved channels.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Channel positions in interleaved order.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers[..self.channels]
    }
}

impl Default for SpeakerLayout {
    fn default() -> Self {
        Self {
            speakers: [
                Speaker::FrontLeft,
                Speaker::FrontRight,
                Speaker::Mono,
                Speaker::Mono,
                Speaker::Mono,
                Speaker::Mono,
                Speaker::Mono,
                Speaker::Mono,
            ],
            channels: 2,
        }
    }
}

/// A source slot belonging to one mixer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VoiceId(usize);

/// Identifies a clip created by a particular controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClipId(u64);

/// Identifies one enqueue operation, even when a clip or voice is reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct QueueId(u64);

/// Interleaved PCM encoding. Sixteen-bit samples are signed little-endian.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcmFormat {
    Mono8,
    Stereo8,
    Mono16,
    Stereo16,
}

#[derive(Debug)]
struct Pcm {
    frames: Box<[[f32; 2]]>,
    rate: u32,
    byte_len: usize,
    mono: bool,
}

/// Immutable decoded PCM. Cloning a handle does not copy samples.
#[derive(Debug, Clone)]
pub struct Clip {
    id: ClipId,
    pcm: Arc<Pcm>,
}

impl Clip {
    /// The identity supplied in completion events.
    pub fn id(&self) -> ClipId {
        self.id
    }
    /// Number of PCM frames.
    pub fn len(&self) -> usize {
        self.pcm.frames.len()
    }
    /// Whether the clip has no frames.
    pub fn is_empty(&self) -> bool {
        self.pcm.frames.is_empty()
    }
    /// PCM sample rate in hertz.
    pub fn sample_rate(&self) -> u32 {
        self.pcm.rate
    }
    /// Number of bytes in the original interleaved PCM payload.
    pub fn byte_len(&self) -> usize {
        self.pcm.byte_len
    }
}

/// Playback state, published by the audio thread after processing commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState {
    Stopped,
    Playing,
    Paused,
}

/// Position and motion in OpenAL coordinates: +X right, +Y up, -Z forward.
#[derive(Debug, Clone, Copy)]
pub struct Listener {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub forward: [f32; 3],
    pub up: [f32; 3],
    pub gain: f32,
    pub doppler_factor: f32,
    pub speed_of_sound: f32,
}

impl Default for Listener {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            velocity: [0.0; 3],
            forward: [0.0, 0.0, -1.0],
            up: [0.0, 1.0, 0.0],
            gain: 1.0,
            doppler_factor: 1.0,
            speed_of_sound: 343.3,
        }
    }
}

/// Parameters of one voice. Stereo clips bypass spatialization and Doppler.
#[derive(Debug, Clone, Copy)]
pub struct VoiceParams {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    /// Coordinates and velocity are relative to the listener when true.
    pub relative: bool,
    pub gain: f32,
    pub pitch: f32,
    pub reference_distance: f32,
    pub max_distance: f32,
    pub rolloff: f32,
    /// Repeat the entire queued sequence without retiring its clips.
    pub looping: bool,
}

impl Default for VoiceParams {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            velocity: [0.0; 3],
            relative: false,
            gain: 1.0,
            pitch: 1.0,
            reference_distance: 1.0,
            max_distance: f32::MAX,
            rolloff: 1.0,
            looping: false,
        }
    }
}

/// A control operation could not be accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixerError {
    InvalidConfiguration,
    InvalidPcm,
    InvalidVoice,
    InvalidParameters,
    CommandQueueFull,
    VoiceQueueFull,
    CompletionQueueFull,
    IdExhausted,
}

impl fmt::Display for MixerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidConfiguration => "invalid mixer configuration",
            Self::InvalidPcm => "invalid PCM data",
            Self::InvalidVoice => "invalid voice",
            Self::InvalidParameters => "invalid audio parameters",
            Self::CommandQueueFull => "audio command queue full",
            Self::VoiceQueueFull => "voice queue full; drain completions",
            Self::CompletionQueueFull => "audio completion queue full; drain completions",
            Self::IdExhausted => "audio identifiers exhausted",
        })
    }
}
impl std::error::Error for MixerError {}

/// One queued clip that completed or was stopped, in source queue order.
#[derive(Debug)]
pub struct Completion {
    pub voice: VoiceId,
    pub clip: Clip,
    pub queue_id: QueueId,
    epoch: u64,
}

#[derive(Debug)]
enum Command {
    Queue(Completion),
    Play(VoiceId),
    Pause(VoiceId),
    Stop(VoiceId),
    Rewind(VoiceId),
    Voice(VoiceId, VoiceParams),
    Listener(Listener),
}

/// Nonblocking game-thread control. Calls take effect in FIFO order at a render boundary.
#[derive(Debug)]
pub struct MixerControl {
    commands: Producer<Command>,
    completions: Consumer<Completion>,
    pending: Vec<usize>,
    epochs: Vec<u64>,
    outstanding: usize,
    completion_capacity: usize,
    next_queue: u64,
    states: Arc<[AtomicU8]>,
    per_voice: usize,
    next_clip: u64,
}

#[derive(Debug)]
struct Voice {
    queue: VecDeque<Completion>,
    index: usize,
    position: f64,
    params: VoiceParams,
    state: PlaybackState,
    hrtf: Option<BinauralSource>,
    tail: usize,
}

/// The callback-owned signal. It owns only preallocated render state.
#[derive(Debug)]
pub struct MixerSignal {
    commands: Consumer<Command>,
    completions: Producer<Completion>,
    voices: Vec<Voice>,
    states: Arc<[AtomicU8]>,
    listener: Listener,
    sample_rate: u32,
    binaural: Option<Binaural>,
    layout: SpeakerLayout,
    mono: Vec<f32>,
    block: Vec<[f32; 8]>,
    hrtf_block: Vec<(f32, f32)>,
    command_capacity: usize,
    block_cursor: usize,
}

/// Allocate a mixer and all callback storage before starting the output stream.
///
/// `voices` and `clips_per_voice` are hard limits. The completion queue can
/// hold every outstanding clip, even if the game thread temporarily stops polling.
/// `commands` bounds pending control updates independently of PCM capacity.
///
/// # Errors
/// Returns an error for zero capacities, zero sample rate, or capacity overflow.
pub fn mixer(
    sample_rate: u32,
    voices: usize,
    clips_per_voice: usize,
    commands: usize,
) -> Result<(MixerControl, MixerSignal), MixerError> {
    make_mixer(sample_rate, voices, clips_per_voice, commands, None)
}

/// Construct with an already initialized HRTF processor at the device rate.
///
/// Headphone mode renders mono sources in fixed blocks and introduces up to
/// one block of control latency. Stereo clips remain non-spatialized.
/// Construct the processor and call this function outside the audio callback.
pub fn mixer_with_binaural(
    sample_rate: u32,
    voices: usize,
    clips_per_voice: usize,
    commands: usize,
    binaural: Binaural,
) -> Result<(MixerControl, MixerSignal), MixerError> {
    make_mixer(sample_rate, voices, clips_per_voice, commands, Some(binaural))
}

fn make_mixer(
    sample_rate: u32,
    voices: usize,
    clips_per_voice: usize,
    commands: usize,
    binaural: Option<Binaural>,
) -> Result<(MixerControl, MixerSignal), MixerError> {
    if binaural.as_ref().is_some_and(|renderer| renderer.sample_rate() != sample_rate) {
        return Err(MixerError::InvalidConfiguration);
    }
    let capacity = voices.checked_mul(clips_per_voice).ok_or(MixerError::InvalidConfiguration)?;
    if sample_rate == 0 || capacity == 0 || commands == 0 {
        return Err(MixerError::InvalidConfiguration);
    }
    let (command_tx, command_rx) = RingBuffer::new(commands);
    let completion_capacity = capacity.checked_add(commands).ok_or(MixerError::InvalidConfiguration)?;
    let (completion_tx, completion_rx) = RingBuffer::new(completion_capacity);
    let states: Arc<[AtomicU8]> = (0..voices).map(|_| AtomicU8::new(0)).collect();
    let block_len = binaural.as_ref().map_or(0, Binaural::frame_len);
    let slots = (0..voices)
        .map(|_| Voice {
            queue: VecDeque::with_capacity(clips_per_voice),
            index: 0,
            position: 0.0,
            params: VoiceParams::default(),
            state: PlaybackState::Stopped,
            hrtf: binaural.as_ref().map(Binaural::new_source),
            tail: 0,
        })
        .collect();
    Ok((
        MixerControl {
            commands: command_tx,
            completions: completion_rx,
            pending: vec![0; voices],
            epochs: vec![0; voices],
            outstanding: 0,
            completion_capacity,
            next_queue: 0,
            states: states.clone(),
            per_voice: clips_per_voice,
            next_clip: 0,
        },
        MixerSignal {
            commands: command_rx,
            completions: completion_tx,
            voices: slots,
            states,
            listener: Listener::default(),
            sample_rate,
            binaural,
            layout: SpeakerLayout::default(),
            mono: vec![0.0; block_len],
            block: vec![[0.0; 8]; block_len],
            hrtf_block: vec![(0.0, 0.0); block_len],
            block_cursor: block_len,
            command_capacity: commands,
        },
    ))
}

impl MixerControl {
    /// Get a fixed source slot by index. Slots are reused by stopping and requeueing.
    pub fn voice(&self, index: usize) -> Option<VoiceId> {
        (index < self.pending.len()).then_some(VoiceId(index))
    }

    /// Decode unsigned 8-bit or signed little-endian 16-bit interleaved PCM.
    ///
    /// # Errors
    /// Rejects empty, misaligned, or zero-rate PCM and exhausted identifiers.
    pub fn clip(&mut self, format: PcmFormat, rate: u32, bytes: &[u8]) -> Result<Clip, MixerError> {
        let (channels, width) = match format {
            PcmFormat::Mono8 => (1, 1),
            PcmFormat::Stereo8 => (2, 1),
            PcmFormat::Mono16 => (1, 2),
            PcmFormat::Stereo16 => (2, 2),
        };
        let stride = channels * width;
        if rate == 0 || bytes.is_empty() || !bytes.len().is_multiple_of(stride) {
            return Err(MixerError::InvalidPcm);
        }
        let next = self.next_clip.checked_add(1).ok_or(MixerError::IdExhausted)?;
        let mut frames = Vec::with_capacity(bytes.len() / stride);
        for frame in bytes.chunks_exact(stride) {
            let sample = |channel: usize| -> f32 {
                let i = channel * width;
                if width == 1 {
                    (f32::from(frame[i]) - 128.0) / 128.0
                } else {
                    f32::from(i16::from_le_bytes([frame[i], frame[i + 1]])) / 32768.0
                }
            };
            let left = sample(0);
            frames.push([left, if channels == 1 { left } else { sample(1) }]);
        }
        let id = ClipId(self.next_clip);
        self.next_clip = next;
        Ok(Clip {
            id,
            pcm: Arc::new(Pcm {
                frames: frames.into_boxed_slice(),
                rate,
                mono: channels == 1,
                byte_len: bytes.len(),
            }),
        })
    }

    fn send(&mut self, command: Command) -> Result<(), MixerError> {
        self.commands.push(command).map_err(|_| MixerError::CommandQueueFull)
    }
    fn check(&self, voice: VoiceId) -> Result<(), MixerError> {
        if voice.0 < self.pending.len() { Ok(()) } else { Err(MixerError::InvalidVoice) }
    }
    /// Enqueue a clip and return the identity of this particular enqueue.
    /// Every successful enqueue yields exactly one completion with that identity.
    pub fn queue(&mut self, voice: VoiceId, clip: &Clip) -> Result<QueueId, MixerError> {
        self.check(voice)?;
        if self.pending[voice.0] == self.per_voice {
            return Err(MixerError::VoiceQueueFull);
        }
        if self.outstanding == self.completion_capacity {
            return Err(MixerError::CompletionQueueFull);
        }
        let next = self.next_queue.checked_add(1).ok_or(MixerError::IdExhausted)?;
        let queue_id = QueueId(self.next_queue);
        let event = Completion { voice, clip: clip.clone(), queue_id, epoch: self.epochs[voice.0] };
        self.send(Command::Queue(event))?;
        self.next_queue = next;
        self.pending[voice.0] += 1;
        self.outstanding += 1;
        Ok(queue_id)
    }
    /// Start or resume the queued source.
    pub fn play(&mut self, voice: VoiceId) -> Result<(), MixerError> {
        self.check(voice)?;
        self.send(Command::Play(voice))
    }
    /// Pause without advancing the source cursor.
    pub fn pause(&mut self, voice: VoiceId) -> Result<(), MixerError> {
        self.check(voice)?;
        self.send(Command::Pause(voice))
    }
    /// Stop and retire all outstanding clips in queue order.
    pub fn stop(&mut self, voice: VoiceId) -> Result<(), MixerError> {
        self.check(voice)?;
        let epoch = self.epochs[voice.0].checked_add(1).ok_or(MixerError::IdExhausted)?;
        self.send(Command::Stop(voice))?;
        self.epochs[voice.0] = epoch;
        self.pending[voice.0] = 0;
        Ok(())
    }
    /// Rewind the remaining queue and enter the stopped state without retiring it.
    pub fn rewind(&mut self, voice: VoiceId) -> Result<(), MixerError> {
        self.check(voice)?;
        self.send(Command::Rewind(voice))
    }
    /// Replace voice parameters atomically at the next render boundary.
    pub fn set_voice(&mut self, voice: VoiceId, params: VoiceParams) -> Result<(), MixerError> {
        self.check(voice)?;
        if !finite3(params.position)
            || !finite3(params.velocity)
            || !params.gain.is_finite()
            || !(0.0..=1e6).contains(&params.gain)
            || !params.pitch.is_finite()
            || params.pitch <= 0.0
            || params.pitch > 256.0
            || !params.reference_distance.is_finite()
            || !(0.0..=1e10).contains(&params.reference_distance)
            || !params.max_distance.is_finite()
            || params.max_distance < params.reference_distance
            || !params.rolloff.is_finite()
            || !(0.0..=1e6).contains(&params.rolloff)
        {
            return Err(MixerError::InvalidParameters);
        }
        self.send(Command::Voice(voice, params))
    }
    /// Replace listener parameters atomically at the next render boundary.
    pub fn set_listener(&mut self, listener: Listener) -> Result<(), MixerError> {
        if !finite3(listener.position)
            || !finite3(listener.velocity)
            || !finite3(listener.forward)
            || !finite3(listener.up)
            || length(listener.forward) < 1e-6
            || length(cross(normalize(listener.forward), normalize(listener.up))) < 1e-6
            || !listener.gain.is_finite()
            || !(0.0..=1e6).contains(&listener.gain)
            || !listener.doppler_factor.is_finite()
            || !(0.0..=1e6).contains(&listener.doppler_factor)
            || !listener.speed_of_sound.is_finite()
            || !(1e-6..=1e10).contains(&listener.speed_of_sound)
        {
            return Err(MixerError::InvalidParameters);
        }
        self.send(Command::Listener(listener))
    }
    /// Read the most recently published state; pending commands may not yet be reflected.
    pub fn state(&self, voice: VoiceId) -> Result<PlaybackState, MixerError> {
        self.check(voice)?;
        Ok(match self.states[voice.0].load(Ordering::Acquire) {
            1 => PlaybackState::Playing,
            2 => PlaybackState::Paused,
            _ => PlaybackState::Stopped,
        })
    }
    /// Remove the next completion. Drop or reuse its clip on this thread.
    pub fn completion(&mut self) -> Option<Completion> {
        let event = self.completions.pop().ok()?;
        self.outstanding -= 1;
        if event.epoch == self.epochs[event.voice.0] {
            self.pending[event.voice.0] -= 1;
        }
        Some(event)
    }
}

fn finite3(v: [f32; 3]) -> bool {
    v.iter().all(|x| x.is_finite() && x.abs() <= 1e10)
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn length(a: [f32; 3]) -> f32 {
    (a.iter().map(|&x| f64::from(x) * f64::from(x)).sum::<f64>()).sqrt() as f32
}
fn normalize(a: [f32; 3]) -> [f32; 3] {
    let n = length(a);
    if n > 0.0 { a.map(|x| x / n) } else { [0.0; 3] }
}

fn spatial(listener: Listener, p: VoiceParams) -> (f32, f32, f64) {
    let delta = if p.relative {
        p.position
    } else {
        [
            p.position[0] - listener.position[0],
            p.position[1] - listener.position[1],
            p.position[2] - listener.position[2],
        ]
    };
    let distance = length(delta);
    let direction = normalize(delta);
    let right = if p.relative {
        [1.0, 0.0, 0.0]
    } else {
        normalize(cross(normalize(listener.forward), normalize(listener.up)))
    };
    let pan = dot(direction, right).clamp(-1.0, 1.0);
    let d = distance.clamp(p.reference_distance, p.max_distance);
    let denominator = p.reference_distance + p.rolloff * (d - p.reference_distance);
    // OpenAL 1.1 §§3.4/4.3.2 allow zero reference distance and require no
    // attenuation when the formula is undefined, rather than producing NaN.
    let attenuation = if denominator == 0.0 { 1.0 } else { p.reference_distance / denominator };
    let gain = p.gain * listener.gain * attenuation;
    let listener_speed = if p.relative { 0.0 } else { dot(listener.velocity, direction) };
    let source_speed = dot(p.velocity, direction);
    let c = listener.speed_of_sound;
    let factor = listener.doppler_factor;
    let limit = c * 0.99;
    let numerator = c + (factor * listener_speed).clamp(-limit, limit);
    let denominator = c + (factor * source_speed).clamp(-limit, limit);
    (gain * ((1.0 - pan) * 0.5).sqrt(), gain * ((1.0 + pan) * 0.5).sqrt(), f64::from(numerator / denominator))
}
fn speaker_angle(speaker: Speaker) -> Option<f32> {
    use std::f32::consts::PI;
    match speaker {
        Speaker::Mono | Speaker::FrontCenter => Some(0.0),
        Speaker::FrontLeft => Some(-PI / 6.0),
        Speaker::FrontRight => Some(PI / 6.0),
        Speaker::FrontLeftCenter => Some(-PI / 12.0),
        Speaker::FrontRightCenter => Some(PI / 12.0),
        Speaker::SideLeft => Some(-PI / 2.0),
        Speaker::SideRight => Some(PI / 2.0),
        Speaker::RearLeft => Some(-5.0 * PI / 6.0),
        Speaker::RearRight => Some(5.0 * PI / 6.0),
        Speaker::RearCenter => Some(PI),
        Speaker::Lfe => None,
    }
}

fn channel_gains(
    layout: SpeakerLayout,
    listener: Listener,
    params: VoiceParams,
    left: f32,
    right: f32,
) -> [f32; 8] {
    let mut gains = [0.0; 8];
    let gain = left.hypot(right);
    if layout.channels() == 2
        && layout.speakers().contains(&Speaker::FrontLeft)
        && layout.speakers().contains(&Speaker::FrontRight)
    {
        for (index, speaker) in layout.speakers().iter().enumerate() {
            gains[index] = if *speaker == Speaker::FrontLeft { left } else { right };
        }
        return gains;
    }
    let delta = if params.relative {
        params.position
    } else {
        [
            params.position[0] - listener.position[0],
            params.position[1] - listener.position[1],
            params.position[2] - listener.position[2],
        ]
    };
    let forward = if params.relative { [0.0, 0.0, -1.0] } else { normalize(listener.forward) };
    let right_axis = if params.relative { [1.0, 0.0, 0.0] } else { normalize(cross(forward, listener.up)) };
    let angle = dot(delta, right_axis).atan2(dot(delta, forward));
    let tau = std::f32::consts::TAU;
    let mut before = (usize::MAX, f32::INFINITY);
    let mut after = (usize::MAX, f32::INFINITY);
    for (i, speaker) in layout.speakers().iter().copied().enumerate() {
        if let Some(position) = speaker_angle(speaker) {
            let b = (angle - position).rem_euclid(tau);
            let a = (position - angle).rem_euclid(tau);
            if b < before.1 {
                before = (i, b);
            }
            if a < after.1 {
                after = (i, a);
            }
        }
    }
    if before.0 == after.0 {
        gains[before.0] = gain;
    } else {
        let fraction = before.1 / (before.1 + after.1);
        let theta = fraction * std::f32::consts::FRAC_PI_2;
        gains[before.0] = gain * theta.cos();
        gains[after.0] = gain * theta.sin();
    }
    gains
}

impl MixerSignal {
    /// Selects the native output channel map before rendering.
    ///
    /// Binaural output requires front-left/front-right stereo. A partially consumed
    /// binaural block cannot be remapped.
    pub fn set_layout(&mut self, layout: SpeakerLayout) -> Result<(), MixerError> {
        if self.binaural.is_some()
            && (layout.channels() != 2
                || !layout.speakers().contains(&Speaker::FrontLeft)
                || !layout.speakers().contains(&Speaker::FrontRight)
                || self.block_cursor != self.block.len())
        {
            return Err(MixerError::InvalidConfiguration);
        }
        self.layout = layout;
        Ok(())
    }

    /// Renders interleaved samples in the selected channel order without allocation.
    /// An incomplete final frame is filled with silence.
    pub fn render_interleaved(&mut self, out: &mut [f32]) {
        let channels = self.layout.channels();
        let mut frames = [[0.0; 8]; 256];
        let whole = out.len() / channels * channels;
        out[whole..].fill(0.0);
        for chunk in out[..whole].chunks_mut(256 * channels) {
            let count = chunk.len() / channels;
            self.sample_frames(&mut frames[..count]);
            for (dst, src) in chunk.chunks_exact_mut(channels).zip(&frames[..count]) {
                dst.copy_from_slice(&src[..channels]);
            }
        }
    }

    fn sample_frames(&mut self, out: &mut [[f32; 8]]) {
        if self.binaural.is_none() {
            self.render(out);
            return;
        }
        let mut written = 0;
        while written < out.len() {
            if self.block_cursor == self.block.len() {
                let mut block = std::mem::take(&mut self.block);
                self.render(&mut block);
                self.block = block;
                self.block_cursor = 0;
            }
            let count = (out.len() - written).min(self.block.len() - self.block_cursor);
            out[written..written + count]
                .copy_from_slice(&self.block[self.block_cursor..self.block_cursor + count]);
            self.block_cursor += count;
            written += count;
        }
    }

    fn retire(&mut self, voice: usize) {
        if let Some(event) = self.voices[voice].queue.pop_front() {
            // Every outstanding enqueue reserves one slot in the completion ring.
            if let Err(error) = self.completions.push(event) {
                panic!("completion capacity invariant violated: {error:?}");
            }
        }
    }
    fn commands(&mut self) {
        for _ in 0..self.command_capacity {
            let Ok(command) = self.commands.pop() else {
                break;
            };
            match command {
                Command::Queue(event) => self.voices[event.voice.0].queue.push_back(event),
                Command::Play(id) => {
                    let v = &mut self.voices[id.0];
                    if !v.queue.is_empty() {
                        v.state = PlaybackState::Playing;
                    }
                }
                Command::Pause(id) => {
                    let v = &mut self.voices[id.0];
                    if v.state == PlaybackState::Playing {
                        v.state = PlaybackState::Paused;
                    }
                }
                Command::Stop(id) => {
                    while !self.voices[id.0].queue.is_empty() {
                        self.retire(id.0);
                    }
                    let v = &mut self.voices[id.0];
                    v.position = 0.0;
                    v.index = 0;
                    v.state = PlaybackState::Stopped;
                    v.tail = 0;
                    if let Some(hrtf) = &mut v.hrtf {
                        hrtf.reset();
                    }
                }
                Command::Rewind(id) => {
                    let v = &mut self.voices[id.0];
                    v.position = 0.0;
                    v.index = 0;
                    v.state = PlaybackState::Stopped;
                    v.tail = 0;
                    if let Some(hrtf) = &mut v.hrtf {
                        hrtf.reset();
                    }
                }
                Command::Voice(id, params) => {
                    if self.voices[id.0].params.looping && !params.looping {
                        while self.voices[id.0].index > 0 {
                            self.retire(id.0);
                            self.voices[id.0].index -= 1;
                        }
                    }
                    self.voices[id.0].params = params;
                }
                Command::Listener(listener) => self.listener = listener,
            }
        }
    }
    fn publish(&self) {
        for (state, voice) in self.states.iter().zip(&self.voices) {
            state.store(
                match voice.state {
                    PlaybackState::Stopped => 0,
                    PlaybackState::Playing => 1,
                    PlaybackState::Paused => 2,
                },
                Ordering::Release,
            );
        }
    }

    fn render(&mut self, out: &mut [[f32; 8]]) {
        self.commands();
        out.fill([0.0; 8]);
        for vi in 0..self.voices.len() {
            let params = self.voices[vi].params;
            let (left, right, doppler) = spatial(self.listener, params);
            let gains = channel_gains(self.layout, self.listener, params, left, right);
            if self.binaural.is_some() {
                self.mono.fill(0.0);
            }
            let mut last_mono = None;
            for (offset, frame) in out.iter_mut().enumerate() {
                if self.voices[vi].state != PlaybackState::Playing {
                    break;
                }
                let v = &self.voices[vi];
                let Some(clip) = v.queue.get(v.index) else {
                    self.voices[vi].state = PlaybackState::Stopped;
                    break;
                };
                let pcm = &clip.clip.pcm;
                let at = v.position as usize;
                let fraction = (v.position - at as f64) as f32;
                let first = pcm.frames[at];
                let second = if at + 1 < pcm.frames.len() {
                    pcm.frames[at + 1]
                } else {
                    let next = if v.index + 1 < v.queue.len() {
                        v.index + 1
                    } else if params.looping {
                        0
                    } else {
                        v.queue.len()
                    };
                    v.queue.get(next).map_or(first, |c| c.clip.pcm.frames[0])
                };
                let sample = [
                    first[0] + (second[0] - first[0]) * fraction,
                    first[1] + (second[1] - first[1]) * fraction,
                ];
                let mono = pcm.mono;
                let rate = pcm.rate;
                if mono {
                    if self.binaural.is_some() {
                        self.mono[offset] = sample[0];
                        last_mono = Some(offset);
                    } else {
                        for (dst, gain) in frame.iter_mut().zip(gains) {
                            *dst += sample[0] * gain;
                        }
                    }
                } else {
                    let gain = params.gain * self.listener.gain;
                    for (channel, speaker) in self.layout.speakers().iter().enumerate() {
                        frame[channel] += gain
                            * match speaker {
                                Speaker::FrontLeft => sample[0],
                                Speaker::FrontRight => sample[1],
                                Speaker::Mono => (sample[0] + sample[1]) * 0.5,
                                Speaker::FrontCenter
                                    if !self.layout.speakers().contains(&Speaker::FrontLeft)
                                        && !self.layout.speakers().contains(&Speaker::FrontRight) =>
                                {
                                    (sample[0] + sample[1]) * 0.5
                                }
                                _ => 0.0,
                            };
                    }
                }
                let step = f64::from(rate) / f64::from(self.sample_rate)
                    * f64::from(params.pitch)
                    * if mono { doppler } else { 1.0 };
                self.voices[vi].position += step;
                loop {
                    let v = &self.voices[vi];
                    let Some(current) = v.queue.get(v.index) else {
                        break;
                    };
                    let len = current.clip.pcm.frames.len() as f64;
                    if v.position < len {
                        break;
                    }
                    let mut seconds = (v.position - len) / f64::from(current.clip.pcm.rate);
                    if params.looping {
                        let duration: f64 = v
                            .queue
                            .iter()
                            .map(|c| c.clip.pcm.frames.len() as f64 / f64::from(c.clip.pcm.rate))
                            .sum();
                        seconds %= duration;
                    }
                    if params.looping {
                        let v = &mut self.voices[vi];
                        v.index = (v.index + 1) % v.queue.len();
                        v.position = seconds * f64::from(v.queue[v.index].clip.pcm.rate);
                    } else {
                        self.retire(vi);
                        let v = &mut self.voices[vi];
                        v.position = if let Some(next) = v.queue.front() {
                            seconds * f64::from(next.clip.pcm.rate)
                        } else {
                            v.state = PlaybackState::Stopped;
                            0.0
                        };
                    }
                }
            }
            if let Some(renderer) = &mut self.binaural {
                let voice = &mut self.voices[vi];
                if voice.state != PlaybackState::Paused && (last_mono.is_some() || voice.tail > 0) {
                    let delta = if params.relative {
                        params.position
                    } else {
                        [
                            params.position[0] - self.listener.position[0],
                            params.position[1] - self.listener.position[1],
                            params.position[2] - self.listener.position[2],
                        ]
                    };
                    let (forward, right_axis, up) = if params.relative {
                        ([0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0])
                    } else {
                        let forward = normalize(self.listener.forward);
                        let right = normalize(cross(forward, self.listener.up));
                        (forward, right, cross(right, forward))
                    };
                    let direction = [dot(delta, forward), -dot(delta, right_axis), dot(delta, up)];
                    self.hrtf_block.fill((0.0, 0.0));
                    let gain = left.hypot(right);
                    if let Some(source) = &mut voice.hrtf {
                        renderer
                            .process(source, &self.mono, &mut self.hrtf_block, direction, gain)
                            .expect("preallocated binaural buffers and validated parameters");
                    }
                    let left_channel = usize::from(self.layout.speakers()[0] != Speaker::FrontLeft);
                    let right_channel = 1 - left_channel;
                    for (dst, &(l, r)) in out.iter_mut().zip(&self.hrtf_block) {
                        dst[left_channel] += l;
                        dst[right_channel] += r;
                    }
                    voice.tail = match last_mono {
                        Some(last) => renderer.tail_len().saturating_sub(out.len() - 1 - last),
                        None => voice.tail.saturating_sub(out.len()),
                    };
                }
            }
        }
        self.publish();
    }
}

impl Signal for MixerSignal {
    type Frame = [f32; 2];
    fn sample(&mut self, _interval: f32, out: &mut [[f32; 2]]) {
        let mut frames = [[0.0; 8]; 256];
        for chunk in out.chunks_mut(frames.len()) {
            self.sample_frames(&mut frames[..chunk.len()]);
            for (dst, src) in chunk.iter_mut().zip(&frames) {
                *dst = [src[0], src[1]];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn surround_renders_rear_in_native_channel_order() {
        let (mut control, mut signal) = mixer(4, 1, 1, 8).expect("mixer");
        let layout = SpeakerLayout::new(&[
            Speaker::RearRight,
            Speaker::FrontLeft,
            Speaker::Lfe,
            Speaker::FrontRight,
            Speaker::RearLeft,
            Speaker::FrontCenter,
        ])
        .expect("layout");
        signal.set_layout(layout).expect("layout");
        let voice = control.voice(0).expect("voice");
        control
            .set_voice(voice, VoiceParams { position: [0.0, 0.0, 1.0], ..VoiceParams::default() })
            .expect("parameters");
        let clip = control.clip(PcmFormat::Mono8, 4, &[255]).expect("clip");
        control.queue(voice, &clip).expect("queue");
        control.play(voice).expect("play");
        let mut frame = [0.0; 6];
        signal.render_interleaved(&mut frame);
        assert!(frame[0] > 0.6 && frame[4] > 0.6, "rear channels: {frame:?}");
        assert_eq!([frame[1], frame[2], frame[3], frame[5]], [0.0; 4]);
    }

    #[test]
    fn stereo_clip_follows_reordered_channel_map() {
        let (mut control, mut signal) = mixer(4, 1, 1, 8).expect("mixer");
        signal
            .set_layout(SpeakerLayout::new(&[Speaker::FrontRight, Speaker::FrontLeft]).expect("layout"))
            .expect("set layout");
        let voice = control.voice(0).expect("voice");
        let clip = control.clip(PcmFormat::Stereo8, 4, &[255, 0]).expect("clip");
        control.queue(voice, &clip).expect("queue");
        control.play(voice).expect("play");
        let mut frame = [0.0; 2];
        signal.render_interleaved(&mut frame);
        assert!(frame[0] < -0.9 && frame[1] > 0.9, "reordered stereo: {frame:?}");
    }
    #[test]
    fn seven_one_routes_side_and_preserves_lfe_silence() {
        let layout = SpeakerLayout::new(&[
            Speaker::FrontLeft,
            Speaker::FrontRight,
            Speaker::FrontCenter,
            Speaker::Lfe,
            Speaker::RearLeft,
            Speaker::RearRight,
            Speaker::SideLeft,
            Speaker::SideRight,
        ])
        .expect("7.1 layout");
        let listener = Listener::default();
        let params = VoiceParams { position: [1.0, 0.0, 0.0], ..VoiceParams::default() };
        let (left, right, _) = spatial(listener, params);
        let gains = channel_gains(layout, listener, params, left, right);
        assert!(gains[7] > 0.99, "right side gain: {gains:?}");
        assert!(gains[..7].iter().all(|gain| gain.abs() < 1e-5), "other channels: {gains:?}");
    }

    #[test]
    fn queue_retires_in_order_and_stop_returns_remaining_clips() {
        let (mut control, mut signal) = mixer(4, 1, 3, 16).expect("mixer");
        let voice = control.voice(0).expect("voice");
        let a = control.clip(PcmFormat::Mono8, 4, &[255, 255]).expect("clip");
        let b = control.clip(PcmFormat::Mono8, 4, &[128, 128]).expect("clip");
        control.queue(voice, &a).expect("queue");
        control.queue(voice, &b).expect("queue");
        control.play(voice).expect("play");
        let mut output = [[0.0; 2]; 2];
        signal.sample(0.25, &mut output);
        assert!(output[0][0] > 0.0 && output[0][1] > 0.0);
        assert_eq!(control.completion().expect("first completion").clip.id(), a.id());
        control.stop(voice).expect("stop");
        signal.sample(0.25, &mut output);
        assert_eq!(control.completion().expect("second completion").clip.id(), b.id());
        assert!(control.completion().is_none());
        assert_eq!(control.state(voice).expect("state"), PlaybackState::Stopped);
    }

    #[test]
    fn resamples_stereo_and_pause_preserves_position() {
        let (mut control, mut signal) = mixer(4, 1, 1, 8).expect("mixer");
        let voice = control.voice(0).expect("voice");
        let clip = control.clip(PcmFormat::Stereo8, 2, &[128, 128, 255, 0]).expect("clip");
        control.queue(voice, &clip).expect("queue");
        control.play(voice).expect("play");
        let mut output = [[0.0; 2]; 2];
        signal.sample(0.25, &mut output);
        assert_eq!(output[0], [0.0, 0.0]);
        assert!(output[1][0] > 0.4 && output[1][1] < -0.4);
        control.pause(voice).expect("pause");
        signal.sample(0.25, &mut output);
        assert_eq!(output, [[0.0; 2]; 2]);
        control.play(voice).expect("resume");
        signal.sample(0.25, &mut output);
        assert!(output[0][0] > 0.9 && output[0][1] < -0.9);
        assert_eq!(control.completion().expect("completion").clip.id(), clip.id());
    }
}

#[cfg(test)]
mod reuse_tests {
    use super::*;

    #[test]
    fn stop_allows_immediate_requeue_and_preserves_enqueue_identity() {
        let (mut control, mut signal) = mixer(4, 1, 1, 8).expect("mixer");
        let voice = control.voice(0).expect("voice");
        let clip = control.clip(PcmFormat::Mono8, 4, &[255]).expect("clip");
        let first = control.queue(voice, &clip).expect("first queue");
        control.play(voice).expect("play");
        control.stop(voice).expect("stop");
        control.rewind(voice).expect("rewind");
        let second = control.queue(voice, &clip).expect("second queue");
        control.play(voice).expect("replay");
        assert_ne!(first, second);
        let mut out = [[0.0; 2]; 1];
        signal.sample(0.25, &mut out);
        assert_eq!(control.completion().expect("stopped").queue_id, first);
        assert_eq!(control.completion().expect("played").queue_id, second);
        assert!(out[0][0] > 0.0);
    }

    #[test]
    fn pcm_gain_and_inverse_distance_clamping_affect_rendered_samples() {
        let (mut control, mut signal) = mixer(4, 1, 1, 16).expect("mixer");
        let voice = control.voice(0).expect("voice");
        let clip = control.clip(PcmFormat::Mono16, 4, &[0xff, 0x7f]).expect("PCM");
        let mut params = VoiceParams { position: [0.0, 0.0, -1.0], looping: true, ..VoiceParams::default() };
        control.set_voice(voice, params).expect("parameters");
        control.queue(voice, &clip).expect("queue");
        control.play(voice).expect("play");
        let mut frame = [[0.0; 2]; 1];
        signal.sample(0.25, &mut frame);
        let near = frame[0];
        assert!(near[0] > 0.7 && near[1] > 0.7, "near: {near:?}");

        params.position[2] = -2.0;
        control.set_voice(voice, params).expect("distance");
        signal.sample(0.25, &mut frame);
        assert!((frame[0][0] * 2.0 - near[0]).abs() < 1e-5, "distance: {frame:?}");

        params.gain = 0.25;
        params.position[2] = -0.5;
        control.set_voice(voice, params).expect("gain");
        control.set_listener(Listener { gain: 0.5, ..Listener::default() }).expect("listener");
        signal.sample(0.25, &mut frame);
        assert!((frame[0][0] - near[0] * 0.125).abs() < 1e-5, "gain and clamped distance: {frame:?}");
    }

    #[test]
    fn zero_reference_distance_preserves_finite_distance_attenuation() {
        let (mut control, mut signal) = mixer(4, 1, 1, 16).expect("mixer");
        let voice = control.voice(0).expect("voice");
        let clip = control.clip(PcmFormat::Mono16, 4, &[0xff, 0x7f]).expect("PCM");
        let mut params = VoiceParams { looping: true, ..VoiceParams::default() };
        control.set_voice(voice, params).expect("initial parameters");
        control.queue(voice, &clip).expect("queue");
        control.play(voice).expect("play");
        let mut frame = [[0.0; 2]; 1];
        signal.sample(0.25, &mut frame);
        let near = frame[0];
        assert!(near[0] > 0.7 && near[1] > 0.7);

        // Retail playback can update a playing source's radius to zero.
        params.reference_distance = 0.0;
        params.position = [0.0, 0.0, -1.0];
        control.set_voice(voice, params).expect("zero radius");
        signal.sample(0.25, &mut frame);
        assert_eq!(frame[0], [0.0; 2]);

        // The coincident and zero-rolloff cases would otherwise divide 0/0.
        params.position = [0.0; 3];
        control.set_voice(voice, params).expect("coincident source");
        signal.sample(0.25, &mut frame);
        assert_eq!(frame[0], near);
        params.position[2] = -1.0;
        params.rolloff = 0.0;
        control.set_voice(voice, params).expect("no attenuation");
        signal.sample(0.25, &mut frame);
        assert_eq!(frame[0], near);
    }

    #[test]
    fn approaching_source_and_listener_advance_playback_faster() {
        for (source_velocity, listener_velocity) in
            [([-200.0, 0.0, 0.0], [0.0; 3]), ([0.0; 3], [300.0, 0.0, 0.0])]
        {
            let (mut control, mut signal) = mixer(8, 1, 1, 8).expect("mixer");
            let voice = control.voice(0).expect("voice");
            let clip = control.clip(PcmFormat::Mono8, 8, &[255; 8]).expect("PCM");
            control
                .set_voice(
                    voice,
                    VoiceParams {
                        position: [1.0, 0.0, 0.0],
                        velocity: source_velocity,
                        ..VoiceParams::default()
                    },
                )
                .expect("source");
            control
                .set_listener(Listener { velocity: listener_velocity, ..Listener::default() })
                .expect("listener");
            let id = control.queue(voice, &clip).expect("queue");
            control.play(voice).expect("play");
            let mut output = [[0.0; 2]; 5];
            signal.sample(0.125, &mut output);
            assert_eq!(control.completion().expect("Doppler completion").queue_id, id);
        }
        let (mut control, mut signal) = mixer(8, 1, 1, 8).expect("mixer");
        let voice = control.voice(0).expect("voice");
        let clip = control.clip(PcmFormat::Mono8, 8, &[255; 8]).expect("PCM");
        control
            .set_voice(voice, VoiceParams { position: [1.0, 0.0, 0.0], ..VoiceParams::default() })
            .expect("source");
        control.queue(voice, &clip).expect("queue");
        control.play(voice).expect("play");
        signal.sample(0.125, &mut [[0.0; 2]; 5]);
        assert!(control.completion().is_none(), "stationary source must not have completed");
    }

    #[test]
    fn looping_repeats_pcm_without_retirement_until_stopped() {
        let (mut control, mut signal) = mixer(4, 1, 1, 8).expect("mixer");
        let voice = control.voice(0).expect("voice");
        let clip = control.clip(PcmFormat::Stereo8, 4, &[255, 0, 128, 128]).expect("PCM");
        control.set_voice(voice, VoiceParams { looping: true, ..VoiceParams::default() }).expect("loop");
        let id = control.queue(voice, &clip).expect("queue");
        control.play(voice).expect("play");
        let mut output = [[0.0; 2]; 6];
        signal.sample(0.25, &mut output);
        assert_eq!(output[0], output[2]);
        assert_eq!(output[2], output[4]);
        assert_eq!(output[1], [0.0; 2]);
        assert!(control.completion().is_none());
        control.stop(voice).expect("stop");
        signal.sample(0.25, &mut output[..1]);
        assert_eq!(control.completion().expect("completion").queue_id, id);
        assert!(control.completion().is_none());
    }

    #[test]
    fn pcm_ownership_returns_to_control_and_is_released_on_teardown() {
        let (mut control, mut signal) = mixer(4, 1, 1, 8).expect("mixer");
        let voice = control.voice(0).expect("voice");
        let clip = control.clip(PcmFormat::Mono8, 4, &[255]).expect("PCM");
        let weak = Arc::downgrade(&clip.pcm);
        control.queue(voice, &clip).expect("queue");
        drop(clip);
        control.play(voice).expect("play");
        signal.sample(0.25, &mut [[0.0; 2]; 1]);
        let completion = control.completion().expect("completion");
        assert!(weak.upgrade().is_some(), "completion owns PCM");
        drop(completion);
        assert!(weak.upgrade().is_none(), "PCM released on control thread");

        let clip = control.clip(PcmFormat::Mono8, 4, &[255]).expect("PCM");
        let weak = Arc::downgrade(&clip.pcm);
        control.queue(voice, &clip).expect("queue");
        drop(clip);
        drop(signal);
        drop(control);
        assert!(weak.upgrade().is_none(), "queued PCM released during teardown");
    }
}
