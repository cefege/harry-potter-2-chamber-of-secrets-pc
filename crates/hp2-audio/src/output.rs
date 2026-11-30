//! Physical and offline output for the mixer.

use oddio::Signal;

/// A zero sample rate cannot be rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputError;

impl std::fmt::Display for OutputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("audio sample rate must be nonzero")
    }
}

impl std::error::Error for OutputError {}

/// Samples a stereo signal without opening a device.
///
/// # Errors
/// Returns an error if the sample rate is zero.
pub fn render_offline<S: Signal<Frame = [f32; 2]> + ?Sized>(
    signal: &mut S,
    sample_rate: u32,
    frames: &mut [[f32; 2]],
) -> Result<(), OutputError> {
    if sample_rate == 0 { return Err(OutputError); }
    oddio::run(signal, sample_rate, frames);
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) use crate::linux_output::Output;

#[cfg(target_os = "macos")]
pub(crate) use platform::Output;

#[cfg(target_os = "macos")]
mod platform {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{FromSample, SampleFormat, SizedSample};

    use crate::mixer::{MixerSignal, SpeakerLayout};

    /// A running default-device stream. Dropping it stops output.
    pub struct Output {
        _stream: cpal::Stream,
        sample_rate: u32,
        stream_error: Arc<AtomicBool>,
    }

    impl std::fmt::Debug for Output {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Output").field("sample_rate", &self.sample_rate)
                .field("stream_error", &self.has_stream_error()).finish_non_exhaustive()
        }
    }

    impl Output {
        /// Opens the default device using its actual channel layout and sample rate.
        ///
        /// # Errors
        /// Returns an error if the route, layout, signal, or stream cannot be initialized.
        pub fn open<C>(
            create: impl FnOnce(u32, SpeakerLayout, bool) -> Result<(MixerSignal, C), String> + Send + 'static,
        ) -> Result<(Self, C), String> {
            let device = cpal::default_host().default_output_device()
                .ok_or_else(|| "no default audio output device".to_owned())?;
            let config = device.default_output_config().map_err(|e| format!("querying output configuration: {e}"))?;
            let sample_rate = config.sample_rate();
            if sample_rate == 0 { return Err("audio sample rate must be nonzero".to_owned()); }
            let layout = crate::mac_output_route::layout(usize::from(config.channels()))?;
            let hrtf = crate::output_route::hrtf_enabled()?;
            let (mut signal, control) = create(sample_rate, layout, hrtf)?;
            signal.set_layout(layout).map_err(|e| format!("configuring mixer layout: {e}"))?;
            let stream_error = Arc::new(AtomicBool::new(false));
            let error_flag = Arc::clone(&stream_error);
            let stream_config = config.config();
            let stream = match config.sample_format() {
                SampleFormat::I8 => build_stream::<i8>(&device, &stream_config, signal, error_flag),
                SampleFormat::I16 => build_stream::<i16>(&device, &stream_config, signal, error_flag),
                SampleFormat::I24 => build_stream::<cpal::I24>(&device, &stream_config, signal, error_flag),
                SampleFormat::I32 => build_stream::<i32>(&device, &stream_config, signal, error_flag),
                SampleFormat::I64 => build_stream::<i64>(&device, &stream_config, signal, error_flag),
                SampleFormat::U8 => build_stream::<u8>(&device, &stream_config, signal, error_flag),
                SampleFormat::U16 => build_stream::<u16>(&device, &stream_config, signal, error_flag),
                SampleFormat::U24 => build_stream::<cpal::U24>(&device, &stream_config, signal, error_flag),
                SampleFormat::U32 => build_stream::<u32>(&device, &stream_config, signal, error_flag),
                SampleFormat::U64 => build_stream::<u64>(&device, &stream_config, signal, error_flag),
                SampleFormat::F32 => build_stream::<f32>(&device, &stream_config, signal, error_flag),
                SampleFormat::F64 => build_stream::<f64>(&device, &stream_config, signal, error_flag),
                _ => return Err("output device has an unsupported PCM format".to_owned()),
            }.map_err(|e| format!("building audio output stream: {e}"))?;
            stream.play().map_err(|e| format!("starting audio output stream: {e}"))?;
            Ok((Self { _stream: stream, sample_rate, stream_error }, control))
        }

        /// The output sample rate.
        pub fn sample_rate(&self) -> u32 { self.sample_rate }

        /// Whether the stream has reported an asynchronous error.
        pub fn has_stream_error(&self) -> bool { self.stream_error.load(Ordering::Relaxed) }
    }

    fn build_stream<T: SizedSample + FromSample<f32>>(
        device: &cpal::Device,
        config: &cpal::StreamConfig,
        mut signal: MixerSignal,
        error_flag: Arc<AtomicBool>,
    ) -> Result<cpal::Stream, cpal::BuildStreamError> {
        let channels = usize::from(config.channels);
        device.build_output_stream(config, move |data: &mut [T], _| {
            let mut samples = [0.0; 256 * 8];
            for chunk in data.chunks_mut(256 * channels) {
                signal.render_interleaved(&mut samples[..chunk.len()]);
                for (out, &sample) in chunk.iter_mut().zip(&samples) {
                    let sample = if sample.is_nan() { 0.0 } else { sample.clamp(-1.0, f32::from_bits(0x3f7f_ffff)) };
                    *out = T::from_sample(sample);
                }
            }
        }, move |_| error_flag.store(true, Ordering::Relaxed), None)
    }
}
