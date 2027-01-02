# hp2-audio: ALAudio subsystem, mixer and OS output

Read the root [handbook](../../AGENTS.md) and [architecture](../../Docs/ARCHITECTURE.md) first.

This crate is the Rust implementation of the `ALAudio.ALAudioSubsystem` class: source
selection and priority, positional/HRTF audio, music and ambient streams, fades, lipsync,
a Rust mixer (oddio) and OS output. It owns its sources, buffers, streams and mixer
resources. It does not own engine objects (`USound`, `AActor`, `ULevel`, `UViewport`) or
file access; `hp2-engine` supplies them through the `host.rs` traits
(`audio_owner.rs`, `audio_core_host*.rs`). Decoders live in `hp2-codecs`.

## Where things are

- `subsystem.rs`: init, destroy, viewport, sound registration, stream tables.
- `update.rs`, `playback.rs`, `priority.rs`, `sort.rs`, `radius.rs`: per-tick source work.
- `listener.rs`, `binaural.rs`, `vec3.rs`: listener and HRTF/positional math.
- `mixer.rs`: the mixer graph. `output.rs`, `output_route.rs`: device and offline output.
- `linux_output.rs` (PulseAudio protocol), `mac_output_route.rs` (both declared in
  `output.rs`); cpal on macOS, Windows, iOS and Android. These output files are the crate's
  only OS seam: other modules ask `hp2_core::sys` (e.g. `HAS_THREADS`); `cargo xtask os-cfg`
  checks it.
- `stream.rs`, `file_stream.rs`, `music.rs`, `ambient.rs`, `fade.rs`, `lipsync.rs`.
- `verification.rs`: tick-driven offline rendering for deterministic runs.
- `host.rs`: services the engine provides. `console.rs`, `exec.rs`: console commands.

## Entry points

`hp2-engine/src/audio_owner.rs` creates and drives the subsystem; the
`audio_core_host*.rs` files implement `host.rs`. OS output is compiled only with
`native-audio` (requested by `hp2-engine`'s feature of the same name).

## Check your change

```sh
cargo xtask check hp2-audio  # Clippy, unit tests, then the CTests below
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^audio_lifecycle$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^file_stream_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^verification_audio_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^audio_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^actor_audio_contracts$'
```

## Do not break

- The first failed host operation stops the operation; keep the original ordering and
  partial effects.
- Verification mode samples the same mixer signal as physical output, driven by game
  ticks; never substitute a synthetic model.
- Unknown route or channel metadata is reported, not silently downmixed to stereo.
- Bare `cargo test` must not open an audio device; OS output stays behind `native-audio`.
- There is no OpenAL; the class name is kept for script and ini compatibility.
