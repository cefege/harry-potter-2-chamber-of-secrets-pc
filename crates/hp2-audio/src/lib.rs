//! Rust-owned implementation of the `ALAudio.ALAudioSubsystem` compatibility
//! class. Game-side source selection, decoded streaming, and resource ownership
//! feed a native Rust mixer and the operating system's audio output.
//!
//! Deterministic verification samples the same mixer offline through
//! [`verification`], with its clock driven by game ticks.

pub mod ambient;
pub mod binaural;
pub mod console;
pub mod exec;
pub mod fade;
pub mod file_stream;
pub mod host;
#[cfg(target_os = "linux")]
mod linux_output;
pub mod lipsync;
pub mod listener;
#[cfg(target_os = "macos")]
mod mac_output_route;
pub mod mixer;
pub mod music;
pub mod output;
mod output_route;
pub mod playback;
pub mod priority;
pub mod radius;
pub mod sort;
pub mod stream;
pub mod subsystem;
pub mod update;
pub mod vec3;
pub mod verification;
