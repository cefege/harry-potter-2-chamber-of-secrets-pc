//! `CorePolicy` texture selection, mip access and uploads, and lightmap
//! texel expansion.

use super::*;

/// Copies initialized lightmap texels and extends their edges across the GPU
/// texture. Unused columns are not initialized and bottom rows may not exist.
///
/// # Safety
/// The first `v_clamp` rows must contain `u_clamp` initialized RGBA texels
/// at stride `width * 4`. Dimensions and clamps must be nonzero and bounded,
/// with size arithmetic fitting isize.
#[cfg(feature = "renderer-wgpu")]
pub(super) unsafe fn expand_clamped_rgba7(
    out: &mut Vec<u8>,
    source: *const u8,
    width: usize,
    height: usize,
    u_clamp: usize,
    v_clamp: usize,
) {
    let stride = width * 4;
    let row_bytes = u_clamp * 4;
    out.clear();
    out.reserve(stride * height);
    for row in 0..v_clamp {
        let valid = unsafe { std::slice::from_raw_parts(source.add(row * stride), row_bytes) };
        out.extend_from_slice(valid);
        let edge = &valid[row_bytes - 4..];
        for _ in u_clamp..width {
            out.extend_from_slice(edge);
        }
    }
    let last_row = (v_clamp - 1) * stride;
    for _ in v_clamp..height {
        out.extend_from_within(last_row..last_row + stride);
    }
}

impl CorePolicy<'_> {
    pub(super) fn texture_info(&self) -> RuntimeResult<*mut FTextureInfo> {
        let info = self.call.borrow().info;
        if info.is_null() {
            Err(RuntimeError::new("Canonical texture operation has no FTextureInfo"))
        } else {
            Ok(info)
        }
    }
    pub(super) fn texture_field_i32(&self, f: impl FnOnce(&FTextureInfo) -> i32) -> RuntimeResult<i32> {
        let info = self.texture_info()?;
        Ok(unsafe { f(&*info) })
    }
    pub(super) fn texture_field_ptr(
        &self,
        f: impl FnOnce(&FTextureInfo) -> *mut c_void,
    ) -> RuntimeResult<*mut c_void> {
        let info = self.texture_info()?;
        Ok(unsafe { f(&*info) })
    }
    pub(super) fn fix_cache(&self) -> RuntimeResult<u64> {
        let info = self.texture_info()?;
        let (cache, raw_format, flags) =
            unsafe { ((*info).cache_id, (*info).format, self.call.borrow().upload_poly_flags) };
        let raw_format =
            u8::try_from(raw_format).map_err(|_| RuntimeError::new("Canonical texture format is invalid"))?;
        let format = hp2_wgpu::texture::TextureFormat::from_raw(raw_format)
            .ok_or_else(|| RuntimeError::new("Canonical texture format is invalid"))?;
        let cache = hp2_wgpu::texture::fix_cache_id(cache, format, flags);
        self.call.borrow_mut().cache_id = cache;
        Ok(cache)
    }
    pub(super) fn cached(&self) -> RuntimeResult<bool> {
        let id = self.call.borrow().cache_id;
        self.with_resources(|resources| Ok(resources.loop_state.is_texture_cached(id)))
    }
    pub(super) fn dirty(&self) -> RuntimeResult<bool> {
        let info = self.texture_info()?;
        Ok(unsafe { (*info).b_realtime_changed() })
    }
    pub(super) fn reset_dirty(&self) -> RuntimeResult<()> {
        let info = self.texture_info()?;
        unsafe {
            (*info).set_b_realtime_changed(false);
        }
        Ok(())
    }
    pub(super) fn texture_present(&self) -> RuntimeResult<bool> {
        // `DrawComplexSurface`'s `Texture` leaf reads `Surface.Texture`; every
        // other action reads the `FTextureInfo` passed to that action, including
        // the nested uploads that reuse this adapter while a surface is set.
        let c = self.call.borrow();
        let reads_surface =
            matches!(self.action, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawComplexSurface)
                && !c.surface.is_null();
        let info =
            if reads_surface { unsafe { (*c.surface).texture.cast::<FTextureInfo>() } } else { c.info };
        if info.is_null() {
            return Ok(false);
        }
        Ok(unsafe { !(*info).texture.is_null() })
    }
    pub(super) fn select_mip(&self, index: usize) -> RuntimeResult<bool> {
        let info = self.texture_info()?;
        let (count, mip) = unsafe {
            let count = (*info).num_mips;
            if index >= 12 || index >= usize::try_from(count.max(0)).unwrap_or(0) {
                (count, ptr::null_mut())
            } else {
                (count, (*info).mips[index].cast::<FMipmapBase>())
            }
        };
        let _ = count;
        self.call.borrow_mut().current_mip = mip;
        Ok(!mip.is_null())
    }
    pub(super) fn mip_data(&self) -> RuntimeResult<bool> {
        let mip = self.call.borrow().current_mip;
        if mip.is_null() {
            return Ok(false);
        }
        Ok(unsafe { !(*mip).data_ptr.is_null() })
    }
    pub(super) fn mip_dimension(&self, horizontal: bool) -> RuntimeResult<i32> {
        let mip = self.call.borrow().current_mip;
        if mip.is_null() {
            return Err(RuntimeError::new("Canonical texture mip is null"));
        }
        Ok(unsafe { if horizontal { (*mip).u_size } else { (*mip).v_size } })
    }
    pub(super) fn alloc_mips(&self, count: usize) -> RuntimeResult<()> {
        if count > 12 {
            return Err(RuntimeError::new("Canonical compressed texture mip count exceeds FTextureInfo"));
        }
        self.call.borrow_mut().raw_mips = vec![RawMip::default(); count];
        Ok(())
    }
    pub(super) fn write_mip(&self, index: usize, byte_count: usize) -> RuntimeResult<()> {
        let mip = self.call.borrow().current_mip;
        if mip.is_null() {
            return Err(RuntimeError::new("Canonical compressed texture mip is null"));
        }
        let (width, height, data) = unsafe { ((*mip).u_size, (*mip).v_size, (*mip).data_ptr.cast::<u8>()) };
        if width <= 0 || height <= 0 || data.is_null() {
            return Err(RuntimeError::new("Canonical compressed texture mip data is invalid"));
        }
        let blocks_wide = (width as usize)
            .checked_add(3)
            .ok_or_else(|| RuntimeError::new("Canonical compressed mip width overflow"))?
            / 4;
        let blocks_high = (height as usize)
            .checked_add(3)
            .ok_or_else(|| RuntimeError::new("Canonical compressed mip height overflow"))?
            / 4;
        let expected = blocks_wide
            .checked_mul(blocks_high)
            .and_then(|blocks| blocks.checked_mul(8))
            .ok_or_else(|| RuntimeError::new("Canonical compressed mip byte count overflow"))?;
        if byte_count != expected {
            return Err(RuntimeError::new("Canonical compressed mip byte count is invalid"));
        }
        let mut call = self.call.borrow_mut();
        let out = call
            .raw_mips
            .get_mut(index)
            .ok_or_else(|| RuntimeError::new("Canonical compressed mip index is invalid"))?;
        *out = RawMip { width: width as u32, height: height as u32, data, len: expected };
        Ok(())
    }
    pub(super) fn upload_compressed(&self) -> RuntimeResult<bool> {
        let info = self.texture_info()?;
        let format = u8::try_from(unsafe { (*info).format })
            .ok()
            .and_then(hp2_wgpu::texture::TextureFormat::from_raw)
            .ok_or_else(|| RuntimeError::new("Canonical compressed texture format is invalid"))?;
        if format != hp2_wgpu::texture::TextureFormat::Dxt1 {
            return Err(RuntimeError::new("Uncompressed texture reached the compressed upload path"));
        }
        let (cache_id, flags, srgb) = {
            let call = self.call.borrow();
            (
                call.cache_id,
                call.sampler_flags,
                self.read_i32(unsafe { ptr::addr_of!((*self.device).use_srgb_textures) }) != 0,
            )
        };
        let mips = {
            let call = self.call.borrow();
            call.raw_mips
                .iter()
                .map(|mip| {
                    if mip.data.is_null() {
                        return Err(RuntimeError::new("Canonical compressed mip has null data"));
                    }
                    let data = unsafe { std::slice::from_raw_parts(mip.data, mip.len) };
                    Ok(hp2_wgpu::texture::CompressedMipLevel { width: mip.width, height: mip.height, data })
                })
                .collect::<RuntimeResult<Vec<_>>>()?
        };
        let width = unsafe { (*info).u_size };
        let height = unsafe { (*info).v_size };
        if width <= 0 || height <= 0 {
            return Err(RuntimeError::new("Canonical compressed texture dimensions are invalid"));
        }
        let uploaded = self.with_resources(|resources| {
            let created = resources
                .created
                .as_ref()
                .ok_or_else(|| RuntimeError::new("Canonical WGPU device is unavailable"))?;
            Ok(resources.loop_state.upload_compressed_texture(
                created,
                cache_id,
                width as u32,
                height as u32,
                &mips,
                hp2_wgpu::texture::TextureOptions {
                    srgb,
                    sampler_key: hp2_wgpu::texture::SamplerKey::from_bits(flags),
                },
            ))
        })?;
        if !uploaded {
            return Err(RuntimeError::new("Canonical compressed texture upload failed"));
        }
        Ok(true)
    }
    pub(super) fn upload_uncompressed(&self, byte_count: usize, masked: bool) -> RuntimeResult<()> {
        let info = self.texture_info()?;
        let mip = self.call.borrow().current_mip;
        if mip.is_null() {
            return Err(RuntimeError::new("Canonical texture mip is null"));
        }
        let (width, height, data) = unsafe { ((*mip).u_size, (*mip).v_size, (*mip).data_ptr.cast::<u8>()) };
        if width <= 0 || height <= 0 || data.is_null() {
            return Err(RuntimeError::new("Canonical texture mip data is invalid"));
        }
        let (cache_id, flags) = {
            let call = self.call.borrow();
            (call.cache_id, call.sampler_flags)
        };
        let raw_format = u8::try_from(unsafe { (*info).format })
            .map_err(|_| RuntimeError::new("Canonical texture format is invalid"))?;
        let format = hp2_wgpu::texture::TextureFormat::from_raw(raw_format)
            .ok_or_else(|| RuntimeError::new("Canonical texture format is invalid"))?;
        if format == hp2_wgpu::texture::TextureFormat::Dxt1 {
            return Err(RuntimeError::new("Compressed texture reached the uncompressed upload path"));
        }
        let pixel_count = (width as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| RuntimeError::new("Canonical texture dimensions overflow"))?;
        let bytes_per_pixel = match format {
            hp2_wgpu::texture::TextureFormat::P8 => 1,
            hp2_wgpu::texture::TextureFormat::Rgba7 | hp2_wgpu::texture::TextureFormat::Rgba8 => 4,
            hp2_wgpu::texture::TextureFormat::Rgb8 => 3,
            hp2_wgpu::texture::TextureFormat::Rgb16 => 2,
            hp2_wgpu::texture::TextureFormat::Dxt1 => unreachable!(),
        };
        cold_texture_trace::input_metadata(
            cache_id,
            width,
            height,
            unsafe { (*info).u_clamp },
            unsafe { (*info).v_clamp },
            bytes_per_pixel,
        );
        let expected_bytes = pixel_count
            .checked_mul(bytes_per_pixel)
            .filter(|&length| isize::try_from(length).is_ok())
            .ok_or_else(|| RuntimeError::new("Canonical texture mip byte count overflow"))?;
        let rgba_byte_count = pixel_count
            .checked_mul(4)
            .filter(|&length| isize::try_from(length).is_ok())
            .ok_or_else(|| RuntimeError::new("Canonical RGBA texture size overflow"))?;
        if byte_count != expected_bytes {
            return Err(RuntimeError::new("Canonical texture mip byte count is invalid"));
        }
        if format == hp2_wgpu::texture::TextureFormat::Rgba7 {
            let (u_clamp, v_clamp) = unsafe { ((*info).u_clamp, (*info).v_clamp) };
            if u_clamp <= 0 || v_clamp <= 0 {
                return Err(RuntimeError::new("Canonical RGBA7 texture clamp is invalid"));
            }
            let u_clamp = (u_clamp as usize).min(width as usize);
            let v_clamp = (v_clamp as usize).min(height as usize);
            let conversion_started = cold_texture_trace::start();
            return self.with_resources(|resources| {
                let rgba = if u_clamp == width as usize && v_clamp == height as usize {
                    unsafe { std::slice::from_raw_parts(data, rgba_byte_count) }
                } else {
                    unsafe {
                        expand_clamped_rgba7(
                            &mut resources.rgba7_scratch,
                            data,
                            width as usize,
                            height as usize,
                            u_clamp,
                            v_clamp,
                        );
                    }
                    &resources.rgba7_scratch
                };
                cold_texture_trace::record(conversion_started, expected_bytes);
                let created = resources
                    .created
                    .as_ref()
                    .ok_or_else(|| RuntimeError::new("Canonical WGPU device is unavailable"))?;
                resources.loop_state.upload_texture(
                    created,
                    cache_id,
                    width as u32,
                    height as u32,
                    rgba,
                    hp2_wgpu::texture::TextureOptions {
                        srgb: false,
                        sampler_key: hp2_wgpu::texture::SamplerKey::from_bits(flags),
                    },
                );
                Ok(())
            });
        }
        let bytes = unsafe { std::slice::from_raw_parts(data, expected_bytes) };
        let conversion_started = cold_texture_trace::start();
        let rgba = match format {
            hp2_wgpu::texture::TextureFormat::P8 => {
                let palette = unsafe { (*info).palette.cast::<hp2_wgpu::texture::FColor>() };
                if palette.is_null() {
                    return Err(RuntimeError::new("Canonical P8 texture has no palette"));
                }
                let palette = unsafe { &*palette.cast::<[hp2_wgpu::texture::FColor; 256]>() };
                let mode = if masked {
                    hp2_wgpu::texture::P8MaskMode::Masked
                } else {
                    hp2_wgpu::texture::P8MaskMode::Unmasked
                };
                std::borrow::Cow::Owned(hp2_wgpu::texture::p8_to_rgba8_bytes(bytes, palette, mode))
            }
            hp2_wgpu::texture::TextureFormat::Rgba8 => std::borrow::Cow::Borrowed(bytes),
            hp2_wgpu::texture::TextureFormat::Rgba7 => unreachable!(),
            hp2_wgpu::texture::TextureFormat::Rgb8 => {
                std::borrow::Cow::Owned(hp2_wgpu::texture::rgb8_to_rgba8(bytes))
            }
            hp2_wgpu::texture::TextureFormat::Rgb16 => {
                std::borrow::Cow::Owned(hp2_wgpu::texture::rgb16_to_rgba8(bytes))
            }
            hp2_wgpu::texture::TextureFormat::Dxt1 => unreachable!(),
        };
        cold_texture_trace::record(conversion_started, expected_bytes);
        if rgba.len() != rgba_byte_count {
            return Err(RuntimeError::new("Canonical RGBA texture conversion has an invalid size"));
        }
        let srgb = self.read_i32(unsafe { ptr::addr_of!((*self.device).use_srgb_textures) }) != 0
            && !matches!(
                format,
                hp2_wgpu::texture::TextureFormat::Rgba7 | hp2_wgpu::texture::TextureFormat::Rgb16
            );
        self.with_resources(|resources| {
            let created = resources
                .created
                .as_ref()
                .ok_or_else(|| RuntimeError::new("Canonical WGPU device is unavailable"))?;
            resources.loop_state.upload_texture(
                created,
                cache_id,
                width as u32,
                height as u32,
                &rgba,
                hp2_wgpu::texture::TextureOptions {
                    srgb,
                    sampler_key: hp2_wgpu::texture::SamplerKey::from_bits(flags),
                },
            );
            Ok(())
        })
    }
    pub(super) fn upload_for_draw(&self) -> RuntimeResult<u64> {
        let nested = self.clone();
        let id = with_policy(nested.clone(), hp2_wgpu::driver_policy::Hp2WgpuDriverAction::UploadTexture)?;
        nested.call.borrow_mut().cache_id = id as u64;
        Ok(id as u64)
    }
    pub(super) fn with_resources<T>(
        &self,
        f: impl FnOnce(&mut RenderResources) -> RuntimeResult<T>,
    ) -> RuntimeResult<T> {
        let mut lease = self.runtime.lease()?;
        f(lease.resources())
    }

    pub(super) fn read_u8(&self, field: *const u8) -> u8 {
        unsafe { field.read_unaligned() }
    }
    pub(super) fn read_i32(&self, field: *const i32) -> i32 {
        unsafe { field.read_unaligned() }
    }
    pub(super) fn read_f32(&self, field: *const f32) -> f32 {
        unsafe { field.read_unaligned() }
    }
}
