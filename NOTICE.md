# Notices

This project's own code is licensed under the MIT license (`LICENSE`). The
runtime ships zero game data: players import retail media they own via
`hp2_import` (`RETAIL_IMPORT.md`). The repository tree
additionally carries prototype reference assets (maps, packages, music) that
serve internal development and testing only; any publication export excludes
them.
Third-party components are vendored or fetched exactly as recorded in
`ThirdParty/sources.json` and keep their own licenses. They are not covered by
the MIT license above.

## Vendored in-tree

| Component | License | Upstream | Notes |
| --- | --- | --- | --- |
| `ThirdParty/vgmstream` | ISC | vgmstream/vgmstream | Includes EA-XA decoder coefficient data; see its attribution notice |
| `ThirdParty/rust/gilrs` 0.11.2 | MIT option | gilrs-project/gilrs | Raw-event/metadata accessor patch; original copyright in `LICENSE-MIT`; controller mapping data retains its separate license |
| `ThirdParty/rust/hrtf` 0.8.1 | MIT | mrDIMAS/hrtf | Wrapping-arithmetic patch preserves release behavior in debug builds; original license retained |

## Rust desktop runtime

Window/input uses winit, gilrs, arboard and softbuffer. Audio uses oddio, hrtf
and rtrb with OS output APIs (CPAL/CoreAudio on macOS; PulseAudio/ALSA on Linux).
Exact Rust versions and package licenses are retained in `Cargo.toml`,
`Cargo.lock` and the corresponding upstream package archives.
Redistributed dependency notices are collected in
`ThirdParty/rust/RUNTIME-LICENSES.txt` and installed under `licenses/`.

The embedded SADIE II H14 responses are by Cal Armstrong, Lewis Thresh and
Gavin Kearney, University of York, licensed under Apache-2.0:
<https://zenodo.org/records/12092466>. The full response sphere was converted
to 32-bit floats and triangulated. License and reproducible provenance:
`crates/hp2-audio/src/sadie_h14_LICENSE.txt` and `sadie_h14_provenance.txt`.
Citation: Armstrong, Thresh, Murphy and Kearney, Applied Sciences 8(11), 2029
(2018), <https://doi.org/10.3390/app8112029>.

Bundled fonts retain their notices under `ThirdParty/fonts`.

## Import helper and build dependencies

Pinned libarchive, zlib, bzip2 and xz are linked only into the separate
`hp2_import` helper. Corrosion imports the Rust products into CMake.
Their upstream licenses and immutable revisions are in `ThirdParty/sources.json`.

## Reference-only projects

- SurrealEngine (dpjudas/SurrealEngine, zlib-style license) was used as an
  unread oracle reference for engine behavior questions. No code was copied
  from it.
- SDL2, OpenAL Soft, libogg, libvorbis, libSquish, Dear ImGui and
  nativefiledialog remain pinned historical references, not desktop build or
  runtime dependencies. Their original licenses and pins are retained.
