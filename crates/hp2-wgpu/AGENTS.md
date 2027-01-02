# hp2-wgpu: GPU device, pipelines and render device policy

Read the root [handbook](../../AGENTS.md) and [architecture](../../Docs/ARCHITECTURE.md) first.

This crate owns the wgpu instance, adapter, device and surface, the WGSL pipelines,
texture conversion and upload, draw submission, frame captures, MSAA, mipmaps, world
render scale and the native-text atlas. It also holds the `UWgpuRenderDevice` driver
policy. It does not own engine objects or the render device's lifetime
(`hp2-engine/src/render_device_owner.rs`), scene algorithms (`hp2-render`) or the
window (`hp2-platform`). Comments that mention `hp2-ffi` or C++ describe removed code.

## Where things are

- `lib.rs`: backend choice (`BackendChoice`: Auto/Metal/Vulkan/Dx12/Gl), instance,
  adapter and device creation, the `RenderLoop` and queued-batch types, native pacing.
- `render_loop.rs`, `queue.rs`: `RenderLoop` targets/settings/readback; draw queueing.
- `surface.rs`: surface configuration and present mode. `scene_frame.rs`: frame uniforms.
- `frame.rs`: `lock_frame*`, batch dispatch and `unlock_frame`. Unit tests: `tests.rs`.
- `driver_policy.rs`: render-device action ordering, texture selection, lifecycle.
- `draw.rs`: render state, shader sources and pipeline types; `draw/`: simple, tile,
  gouraud, complex-surface and post-process pipelines, quad math and `DrawArena`.
- `texture.rs`, `texture/conversion.rs`: `ETextureFormat` conversion, cache, upload.
- `world_scale.rs`, `msaa.rs`, `mipmaps.rs`: render scale, MSAA, mip generation.
- `capture.rs`: `HP2_CAPTURE_FRAMES` readback. `gpu_timing.rs`: GPU timing.
- `native_text.rs`, `text_atlas.rs`: native-text drawing over an atlas.
- `shaders/*.wgsl`: all shaders.

## Entry points

`hp2-engine/src/render_device_owner/` (`lifecycle.rs`, `policy_device.rs`) creates the
device and `RenderLoop` and drives frames; `hp2-game/src/main_loop_services.rs` flushes
pacing records. Backend selection comes from the `[WgpuDrv.WgpuRenderDevice]` ini section.

## Check your change

```sh
cargo xtask check hp2-wgpu  # Clippy, unit tests, then the CTests below
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^wgpu_mipmap_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^wgpu_world_scale_gpu$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^wgpu_frame_checkpoint_filter$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^texture_p8_upload_round_trip$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^wgpu_background_capture_contracts$'
ctest --preset macos-arm64 --no-tests=error --output-on-failure -R '^renderer_smoke_wgpu$'
```

`wgpu_surface_round_trip` runs the non-ignored library tests only; it does not prove real
surface presentation. Rendering changes need captured frames compared pixel by pixel.

## Do not break

- Every GPU feature needs a fallback for OpenGL/GLES adapters (the `Gl` backend, WebGL 2
  on the web). Check downlevel limits before using a capability: for example WGSL
  `textureLoad` on depth textures is unsupported in GLSL, and WebGL 2 guarantees only
  16 KiB per uniform block. Unsupported features degrade; they do not fail the frame.
- `Mipmaps`, `AlphaToCoverage`, `SmoothLightmaps` and render scale 50-200% default on.
- Load-fade frames (`Blit=false`) submit without presenting and invalidate the surface
  configuration; the next lock recreates the swapchain. Keep that ordering.
- An occluded surface stays reported as occluded; an offscreen capture is not proof of
  presentation. `HP2_BACKGROUND=1` frames render offscreen and still capture.
- Texture formats, lightmap channel order and DXT1 mip handling match the original.
