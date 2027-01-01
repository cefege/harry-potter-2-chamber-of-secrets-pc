# hp2-codecs: pure media codecs

Read the root [handbook](../../AGENTS.md) first.

Pure, dependency-light codecs: EA-XA ADPCM block decode, DXT1 block decode and encode,
and Vorbis streaming decode (via `lewton`). No I/O, engine objects or GPU. Callers own
the data: `hp2-audio` and `hp2-engine/src/audio_core_host_stream.rs` stream audio;
texture upload is in `hp2-wgpu`.

## Where things are

- `eaxa.rs`: EA-XA ADPCM blocks.
- `dxt1.rs`: DXT1 block decode. `dxt1_encode.rs`, `dxt1_encode_lookup.rs`: encoder and tables.
- `vorbis.rs`: Vorbis stream decode.

## Check your change

```sh
cargo xtask check hp2-codecs  # Clippy, unit tests, then the CTests below
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^dxt1_codec$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^eaxa_decoder$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^file_stream_contracts$'
```

## Do not break

- Decoded samples and texels are bit-exact with the original decoders.
- No platform conditionals, I/O or global state; keep the functions pure.
