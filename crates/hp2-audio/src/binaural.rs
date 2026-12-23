//! Fixed-frame binaural rendering using measured SADIE II head-related responses.
//!
//! The embedded responses are the SADIE II H14 measurements by the University
//! of York (Cal Armstrong, Lewis Thresh and Gavin Kearney), licensed under
//! Apache-2.0. The accompanying provenance and license files identify the data
//! and its terms. Responses were converted to 32-bit floats and triangulated.
//!
//! Armstrong, Thresh, Murphy and Kearney, “A Perceptual Evaluation of Individual
//! and Non-Individual HRTFs: A Case Study of the SADIE II Database”, Applied
//! Sciences 8(11), 2029 (2018), <https://doi.org/10.3390/app8112029>.

use std::fmt;

use hrtf::{HrirSphere, HrtfContext, HrtfProcessor, Vec3};

const DATA: &[u8] = include_bytes!("sadie_h14.hrir");
const DATA_RATE: u32 = 48_000;
const DATA_LENGTH: usize = 256;
// A power-of-two FFT permits rustfft's in-place transform with the scratch
// buffer supplied by hrtf 0.8.1, without an allocation during processing.
const MIN_BLOCK_LENGTH: usize = 64;
const MIN_SAMPLE_RATE: u32 = 8_000;
const MAX_SAMPLE_RATE: u32 = 192_000;
const RESAMPLE_LOBES: f64 = 16.0;

/// Failure to initialize the embedded HRTF for a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinauralInitError {
    /// The device rate is outside the supported 8–192 kHz range.
    UnsupportedSampleRate,
    /// The embedded sphere could not be decoded by the HRTF library.
    InvalidDataset,
}

impl fmt::Display for BinauralInitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedSampleRate => f.write_str("unsupported binaural sample rate"),
            Self::InvalidDataset => f.write_str("invalid embedded binaural dataset"),
        }
    }
}

impl std::error::Error for BinauralInitError {}

/// A rejected render call; no output or source history was changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinauralProcessError {
    /// Input, output, or source history does not match this renderer's frame size.
    FrameSize,
    /// The direction or gain is not finite, or the gain is negative.
    InvalidParameters,
}

impl fmt::Display for BinauralProcessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FrameSize => f.write_str("binaural frame size mismatch"),
            Self::InvalidParameters => f.write_str("invalid binaural render parameters"),
        }
    }
}

impl std::error::Error for BinauralProcessError {}

/// Shared convolution processor for sequentially rendering individual sources.
///
/// Construct this and all [`BinauralSource`] values off the audio callback.
/// The renderer owns FFT scratch and is reused sequentially across sources;
/// every simultaneously playing source needs its own history.
#[derive(Debug)]
pub struct Binaural {
    processor: HrtfProcessor,
    sample_rate: u32,
    frame_len: usize,
    history_len: usize,
}

/// Preallocated convolution and gain history belonging to one source.
#[derive(Debug)]
pub struct BinauralSource {
    left: Vec<f32>,
    right: Vec<f32>,
    input: Vec<f32>,
    previous_gain: Option<f32>,
}

impl Binaural {
    /// Initializes the sphere and FFT for the device sample rate.
    ///
    /// This allocates and performs substantial setup work. It must not be called
    /// on the audio callback. The dataset is resampled before loading because
    /// hrtf 0.8.1 does not update its declared impulse length after resampling.
    ///
    /// # Errors
    /// Returns an error for an unsupported rate or an invalid embedded sphere.
    pub fn new(sample_rate: u32) -> Result<Self, BinauralInitError> {
        if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&sample_rate) {
            return Err(BinauralInitError::UnsupportedSampleRate);
        }

        let (resampled, impulse_len) = if sample_rate == DATA_RATE {
            (None, DATA_LENGTH)
        } else {
            let (data, len) = resample_dataset(DATA, sample_rate)?;
            (Some(data), len)
        };
        let fft_len = (impulse_len + MIN_BLOCK_LENGTH - 1).next_power_of_two();
        let frame_len = fft_len - impulse_len + 1;
        let sphere = HrirSphere::new(resampled.as_deref().unwrap_or(DATA), sample_rate)
            .map_err(|_| BinauralInitError::InvalidDataset)?;
        let processor = HrtfProcessor::new(sphere, 1, frame_len);
        Ok(Self {
            processor,
            sample_rate,
            frame_len,
            history_len: impulse_len - 1,
        })
    }

    /// Device sample rate in hertz used to initialize this processor.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Number of mono samples consumed, and stereo frames produced, per call.
    pub fn frame_len(&self) -> usize {
        self.frame_len
    }

    /// Number of silent input samples needed to flush the convolution tail.
    pub fn tail_len(&self) -> usize {
        self.history_len
    }

    /// Allocates independent history for one source; call outside the callback.
    pub fn new_source(&self) -> BinauralSource {
        BinauralSource {
            left: vec![0.0; self.history_len],
            right: vec![0.0; self.history_len],
            input: vec![0.0; self.frame_len],
            previous_gain: None,
        }
    }

    /// Adds one mono frame to a stereo output without allocation or I/O.
    ///
    /// `direction` points from listener to source in listener coordinates:
    /// +X is forward, +Y is left, and +Z is up. A zero vector denotes a
    /// coincident source and uses forward. `gain` is nonnegative and is ramped
    /// over the frame from this source's previous gain. Direction changes are
    /// applied at frame boundaries. The caller clears `output` once per mixed
    /// frame and can call this repeatedly to sum different sources into it.
    /// To render the end of a source, feed zero frames until at least
    /// [`Self::tail_len`] samples have passed.
    ///
    /// # Errors
    /// Returns an error if either buffer or the source history has the wrong
    /// size, or if a parameter is non-finite or the gain is negative.
    pub fn process(
        &mut self,
        source: &mut BinauralSource,
        input: &[f32],
        output: &mut [(f32, f32)],
        direction: [f32; 3],
        gain: f32,
    ) -> Result<(), BinauralProcessError> {
        if input.len() != self.frame_len
            || output.len() != self.frame_len
            || source.input.len() != self.frame_len
            || source.left.len() != self.history_len
            || source.right.len() != self.history_len
        {
            return Err(BinauralProcessError::FrameSize);
        }
        if !gain.is_finite() || gain < 0.0 || direction.iter().any(|v| !v.is_finite()) {
            return Err(BinauralProcessError::InvalidParameters);
        }

        // Scaling first avoids overflow when normalizing large finite vectors.
        let scale = direction.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
        let direction = if scale == 0.0 {
            Vec3::new(1.0, 0.0, 0.0)
        } else {
            let [x, y, z] = direction.map(|v| v / scale);
            let inv_len = (x * x + y * y + z * z).sqrt().recip();
            Vec3::new(x * inv_len, y * inv_len, z * inv_len)
        };

        let previous_gain = source.previous_gain.unwrap_or(gain);
        let gain_step = (gain - previous_gain) / self.frame_len as f32;
        for (i, (dst, sample)) in source.input.iter_mut().zip(input).enumerate() {
            *dst = sample * (previous_gain + gain_step * (i + 1) as f32);
        }
        self.processor.process_samples(HrtfContext {
            source: &source.input,
            output,
            new_sample_vector: direction,
            prev_sample_vector: direction,
            prev_left_samples: &mut source.left,
            prev_right_samples: &mut source.right,
            new_distance_gain: 1.0,
            prev_distance_gain: 1.0,
        });
        source.previous_gain = Some(gain);
        Ok(())
    }
}

impl BinauralSource {
    /// Clears prior sound and gain before reusing this source for new playback.
    pub fn reset(&mut self) {
        self.left.fill(0.0);
        self.right.fill(0.0);
        self.input.fill(0.0);
        self.previous_gain = None;
    }
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, BinauralInitError> {
    let data = bytes
        .get(offset..offset + 4)
        .ok_or(BinauralInitError::InvalidDataset)?;
    Ok(u32::from_le_bytes([data[0], data[1], data[2], data[3]]))
}

// Re-serialize at the device rate so hrtf's loader sees consistent lengths.
// A windowed-sinc low-pass avoids aliasing when the device rate is lower.
fn resample_dataset(data: &[u8], sample_rate: u32) -> Result<(Vec<u8>, usize), BinauralInitError> {
    if data.get(..4) != Some(&b"HRIR"[..])
        || read_u32(data, 4)? != DATA_RATE
        || read_u32(data, 8)? as usize != DATA_LENGTH
    {
        return Err(BinauralInitError::InvalidDataset);
    }
    let vertices = read_u32(data, 12)? as usize;
    let indices = read_u32(data, 16)? as usize;
    let header_len = 20 + indices * 4;
    let vertex_len = 12 + DATA_LENGTH * 8;
    if data.len() != header_len + vertices * vertex_len {
        return Err(BinauralInitError::InvalidDataset);
    }

    let new_len = ((DATA_LENGTH as u64 * u64::from(sample_rate) + u64::from(DATA_RATE) - 1)
        / u64::from(DATA_RATE)) as usize;
    let mut output = Vec::with_capacity(header_len + vertices * (12 + new_len * 8));
    output.extend_from_slice(&data[..header_len]);
    output[4..8].copy_from_slice(&sample_rate.to_le_bytes());
    output[8..12].copy_from_slice(&(new_len as u32).to_le_bytes());

    let ratio = sample_rate as f64 / DATA_RATE as f64;
    let cutoff = ratio.min(1.0);
    let radius = RESAMPLE_LOBES / cutoff;
    for vertex in 0..vertices {
        let base = header_len + vertex * vertex_len;
        output.extend_from_slice(&data[base..base + 12]);
        for ear in 0..2 {
            let samples = &data[base + 12 + ear * DATA_LENGTH * 4..][..DATA_LENGTH * 4];
            for index in 0..new_len {
                let center = index as f64 / ratio;
                let first = ((center - radius).ceil() as isize).max(0) as usize;
                let last = ((center + radius).floor() as usize).min(DATA_LENGTH - 1);
                let mut value = 0.0;
                for i in first..=last {
                    let x = (i as f64 - center) * cutoff;
                    let sinc = if x == 0.0 {
                        1.0
                    } else {
                        let phase = std::f64::consts::PI * x;
                        phase.sin() / phase
                    };
                    let window = 0.5 + 0.5 * (std::f64::consts::PI * x / RESAMPLE_LOBES).cos();
                    let offset = i * 4;
                    let sample = f32::from_le_bytes([
                        samples[offset], samples[offset + 1], samples[offset + 2], samples[offset + 3],
                    ]);
                    value += f64::from(sample) * sinc * window * cutoff / ratio;
                }
                output.extend_from_slice(&(value as f32).to_le_bytes());
            }
        }
    }
    Ok((output, new_len))
}
