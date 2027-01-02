//! `DriverPolicyAdapter` for `CorePolicy`: the leaf dispatch the shared WGPU driver
//! policy calls back into.

use super::*;

#[cfg(feature = "renderer-wgpu")]
impl hp2_wgpu::driver_policy::DriverPolicyAdapter for CorePolicy<'_> {
    type Error = RuntimeError;

    fn invoke(
        &self,
        leaf: hp2_wgpu::driver_policy::Hp2WgpuDriverLeaf,
        a: i64,
        b: i64,
        x: f64,
    ) -> RuntimeResult<hp2_wgpu::driver_policy::Hp2WgpuDriverValue> {
        use hp2_wgpu::driver_policy::Hp2WgpuDriverLeaf as Leaf;
        let value = |integer, real| hp2_wgpu::driver_policy::Hp2WgpuDriverValue { integer, real };
        match leaf {
            Leaf::Properties => Ok(value(0, 0.0)),
            Leaf::DefaultBlending => {
                unsafe {
                    ptr::addr_of_mut!((*self.device).one_x_blending).write_unaligned(a as i32);
                    ptr::addr_of_mut!((*self.device).actor_x_blending).write_unaligned(a as i32);
                }
                Ok(value(0, 0.0))
            }
            Leaf::DefaultGammaMultiplier => {
                unsafe {
                    ptr::addr_of_mut!((*self.device).gamma_multiplier).write_unaligned(x as f32);
                    ptr::addr_of_mut!((*self.device).gamma_multiplier_ued).write_unaligned(x as f32);
                }
                Ok(value(0, x))
            }
            Leaf::DefaultVSync => {
                unsafe {
                    ptr::addr_of_mut!((*self.device).use_v_sync).write_unaligned(a as u8);
                }
                Ok(value(0, 0.0))
            }
            Leaf::DefaultScale => {
                unsafe {
                    ptr::addr_of_mut!((*self.device).render_scale).write_unaligned(x as f32);
                }
                Ok(value(0, x))
            }
            Leaf::DefaultAA => {
                unsafe {
                    ptr::addr_of_mut!((*self.device).use_aa).write_unaligned(a as i32);
                }
                Ok(value(0, 0.0))
            }
            Leaf::DefaultSamples => {
                unsafe {
                    ptr::addr_of_mut!((*self.device).num_aa_samples).write_unaligned(a as i32);
                }
                Ok(value(0, 0.0))
            }
            Leaf::DefaultAnisotropy => {
                unsafe {
                    ptr::addr_of_mut!((*self.device).max_anisotropy).write_unaligned(x as f32);
                }
                Ok(value(0, x))
            }
            Leaf::DefaultSrgb => {
                unsafe {
                    ptr::addr_of_mut!((*self.device).use_srgb_textures).write_unaligned(a as i32);
                }
                Ok(value(0, 0.0))
            }
            Leaf::Device => Ok(value(
                i64::from(!unsafe { ptr::addr_of!((*self.device).rust_device).read_unaligned() }.is_null()),
                0.0,
            )),
            Leaf::DestroyDevice => self
                .with_resources(|resources| {
                    resources.release_device();
                    unsafe {
                        ptr::addr_of_mut!((*self.device).rust_device).write_unaligned(ptr::null_mut());
                    }
                    Ok(0)
                })
                .map(|v| value(v, 0.0)),
            Leaf::DestroyText => self.destroy_text().map(|()| value(0, 0.0)),
            Leaf::Mac => Ok(value(i64::from(crate::sys::TARGET_IS_MACOS), 0.0)),
            Leaf::Metal => self
                .with_resources(|resources| {
                    #[cfg(hp2_metal_view)]
                    {
                        Ok(i64::from(resources.metal_view.is_some()))
                    }
                    #[cfg(not(hp2_metal_view))]
                    {
                        let _ = resources;
                        Ok(0)
                    }
                })
                .map(|v| value(v, 0.0)),
            Leaf::DestroyMetal => self
                .with_resources(|resources| {
                    #[cfg(hp2_metal_view)]
                    {
                        resources.metal_view = None;
                        unsafe {
                            ptr::addr_of_mut!((*self.device).metal_view).write_unaligned(ptr::null_mut());
                        }
                    }
                    #[cfg(not(hp2_metal_view))]
                    {
                        let _ = resources;
                    }
                    Ok(0)
                })
                .map(|v| value(v, 0.0)),
            Leaf::Window => self.window().map(|window| value(i64::from(window.is_some()), 0.0)),
            Leaf::CreateMetal => self.create_metal().map(|created| value(i64::from(created), 0.0)),
            Leaf::MetalFailed => self
                .log("Init", "WgpuDrv: SDL Metal view creation failed, continuing without it")
                .map(|()| value(0, 0.0)),
            Leaf::WindowMissing => self
                .log("Init", "WgpuDrv: Viewport has no SDL window, continuing without it")
                .map(|()| value(0, 0.0)),
            Leaf::CreateDevice => self.create_device().map(|created| value(i64::from(created), 0.0)),
            Leaf::Backend => {
                Ok(value(i64::from(self.read_u8(unsafe { ptr::addr_of!((*self.device).backend) })), 0.0))
            }
            Leaf::BackendError | Leaf::BackendRetryError => {
                Err(RuntimeError::new("Unable to create the selected WGPU backend"))
            }
            Leaf::BackendInvalidError => {
                Err(RuntimeError::new("Canonical WGPU backend selection is invalid"))
            }
            Leaf::PublishDevice => self
                .with_resources(|resources| {
                    let marker = if resources.created.is_some() {
                        Rc::as_ptr(&self.runtime).cast_mut().cast::<c_void>()
                    } else {
                        ptr::null_mut()
                    };
                    unsafe {
                        ptr::addr_of_mut!((*self.device).rust_device).write_unaligned(marker);
                    }
                    Ok(0)
                })
                .map(|v| value(v, 0.0)),
            Leaf::PublishMetal => self
                .with_resources(|resources| {
                    #[cfg(hp2_metal_view)]
                    {
                        let view = resources.metal_view.map_or(ptr::null_mut(), NonNull::as_ptr);
                        unsafe {
                            ptr::addr_of_mut!((*self.device).metal_view).write_unaligned(view);
                        }
                    }
                    #[cfg(not(hp2_metal_view))]
                    {
                        let _ = resources;
                    }
                    Ok(0)
                })
                .map(|v| value(v, 0.0)),
            // Applied transactionally with persisted graphics before the first draw.
            Leaf::Anisotropy => Ok(value(0, 0.0)),
            Leaf::Srgb => self
                .with_resources(|resources| {
                    let srgb = self.read_i32(unsafe { ptr::addr_of!((*self.device).use_srgb_textures) }) != 0;
                    resources.loop_state.set_srgb_framebuffer(srgb);
                    let quality = quality_settings(self.access);
                    resources.loop_state.set_quality(wgpu_quality(quality, bloom_strength(self.access)));
                    DRAW_DISTANCE.store(draw_distance(self.access), std::sync::atomic::Ordering::Relaxed);
                    unsafe {
                        apply_engine_quality(self.device, quality);
                    }
                    Ok(0)
                })
                .map(|v| value(v, 0.0)),
            Leaf::AdapterLog => self.log_adapter().map(|()| value(0, 0.0)),
            Leaf::Surface => self
                .with_resources(|resources| {
                    Ok(i64::from(resources.created.as_ref().is_some_and(|created| created.surface.is_some())))
                })
                .map(|v| value(v, 0.0)),
            Leaf::SurfaceLog => self.log("Log", "WgpuDrv: surface is active").map(|()| value(0, 0.0)),
            Leaf::CreateText => self.create_text().map(|created| value(i64::from(created), 0.0)),
            Leaf::InitState => {
                unsafe {
                    ptr::addr_of_mut!((*self.device).base.viewport).write_unaligned(self.viewport.cast());
                    ptr::addr_of_mut!((*self.device).set_scene_node_call_count).write_unaligned(0);
                    ptr::addr_of_mut!((*self.device).draw2_d_line_call_count).write_unaligned(0);
                    ptr::addr_of_mut!((*self.device).draw_tile_call_count).write_unaligned(0);
                    ptr::addr_of_mut!((*self.device).draw2_d_point_call_count).write_unaligned(0);
                    ptr::addr_of_mut!((*self.device).draw_triangles_call_count).write_unaligned(0);
                    ptr::addr_of_mut!((*self.device).draw_complex_surface_call_count).write_unaligned(0);
                    ptr::addr_of_mut!((*self.device).end_flash_draw_count).write_unaligned(0);
                    ptr::addr_of_mut!((*self.device).current_flash_scale).write_unaligned(hp2_abi::FPlane {
                        x: 0.5,
                        y: 0.5,
                        z: 0.5,
                        w: 0.0,
                    });
                    ptr::addr_of_mut!((*self.device).current_flash_fog).write_unaligned(hp2_abi::FPlane {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                        w: 0.0,
                    });
                }
                Ok(value(0, x))
            }
            Leaf::InitSetRes => {
                let mut nested = self.clone();
                nested.width = self.viewport_width();
                nested.height = self.viewport_height();
                with_policy(nested, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::SetRes)
                    .map(|v| value(v, 0.0))
            }
            Leaf::Flush => {
                let nested = self.clone();
                with_policy(nested, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::Flush)
                    .map(|v| value(v, 0.0))
            }
            Leaf::ConfigureSurface => {
                self.configure_surface().map(|configured| value(i64::from(configured), 0.0))
            }
            Leaf::Viewport => Ok(value(i64::from(!self.viewport.is_null()), 0.0)),
            Leaf::Client => Ok(value(i64::from(self.client().is_some()), 0.0)),
            Leaf::Brightness => Ok(value(0, f64::from(self.brightness()))),
            Leaf::Editor => Ok(value(i64::from(self.access.process_mode().is_editor), 0.0)),
            Leaf::GammaMultiplier => Ok(value(
                0,
                f64::from(self.read_f32(unsafe { ptr::addr_of!((*self.device).gamma_multiplier) })),
            )),
            Leaf::EditorGammaMultiplier => Ok(value(
                0,
                f64::from(self.read_f32(unsafe { ptr::addr_of!((*self.device).gamma_multiplier_ued) })),
            )),
            Leaf::GammaWrite => {
                unsafe {
                    ptr::addr_of_mut!((*self.device).gamma).write_unaligned(x as f32);
                }
                Ok(value(0, x))
            }
            Leaf::ClearCache => self
                .with_resources(|resources| {
                    if let Some(created) = resources.created.as_ref() {
                        resources.loop_state.clear_texture_cache(created);
                    }
                    Ok(0)
                })
                .map(|v| value(v, 0.0)),
            Leaf::CountsLog => self.log_counts().map(|()| value(0, 0.0)),
            Leaf::DrawCountsLog => self.log_draw_counts().map(|()| value(0, 0.0)),
            Leaf::FlashState => Ok(value(0, 0.0)),
            Leaf::Drawable
            | Leaf::WindowSize
            | Leaf::PixelWidth
            | Leaf::PixelHeight
            | Leaf::LogicalHeight
            | Leaf::LogicalFallback => self.viewport_dimension(leaf).map(|dimension| value(dimension, 0.0)),
            Leaf::BackingScale => self
                .with_resources(|resources| {
                    resources.loop_state.set_backing_scale(x);
                    Ok(0)
                })
                .map(|v| value(v, 0.0)),
            Leaf::LockDevice => self.lock_frame(a, b).map(|outcome| {
                value(if outcome == hp2_wgpu::FrameOutcome::CaptureOnly { 0 } else { outcome as i64 }, 0.0)
            }),
            Leaf::LockLog => self
                .log("Dev", &format!("WgpuDrv: Lock outcome code {a}: no window frame presented this tick"))
                .map(|()| value(0, 0.0)),
            Leaf::UnlockDevice => self.unlock_frame().map(|presented| value(i64::from(presented), 0.0)),
            Leaf::FixCache => self.fix_cache().map(|id| value(id as i64, 0.0)),
            Leaf::Cached => self.cached().map(|cached| value(i64::from(cached), 0.0)),
            Leaf::Dirty => self.dirty().map(|dirty| value(i64::from(dirty), 0.0)),
            Leaf::ResetDirty => self.reset_dirty().map(|()| value(0, 0.0)),
            Leaf::Texture => self.texture_present().map(|present| value(i64::from(present), 0.0)),
            Leaf::UClamp => self.texture_field_i32(|i| i.u_clamp).map(|v| value(i64::from(v), 0.0)),
            Leaf::VClamp => self.texture_field_i32(|i| i.v_clamp).map(|v| value(i64::from(v), 0.0)),
            Leaf::USize => self.texture_field_i32(|i| i.u_size).map(|v| value(i64::from(v), 0.0)),
            Leaf::VSize => self.texture_field_i32(|i| i.v_size).map(|v| value(i64::from(v), 0.0)),
            Leaf::PolyFlags => Ok(value(i64::from(self.call.borrow().upload_poly_flags), 0.0)),
            Leaf::Sampler => {
                self.call.borrow_mut().sampler_flags = a as u32;
                Ok(value(0, 0.0))
            }
            Leaf::Format => self.texture_field_i32(|i| i.format).map(|v| value(i64::from(v), 0.0)),
            Leaf::Palette => {
                self.texture_field_ptr(|i| i.palette).map(|p| value(i64::from(!p.is_null()), 0.0))
            }
            Leaf::NoPalette => self
                .log("Warning", "WgpuDrv: TEXF_P8 texture has a null Palette, skipping upload")
                .map(|()| value(0, 0.0)),
            Leaf::NumMips => self.texture_field_i32(|i| i.num_mips).map(|v| value(i64::from(v), 0.0)),
            Leaf::Mip => self.select_mip(a as usize).map(|present| value(i64::from(present), 0.0)),
            Leaf::MipData => self.mip_data().map(|present| value(i64::from(present), 0.0)),
            Leaf::MipWidth => self.mip_dimension(true).map(|v| value(i64::from(v), 0.0)),
            Leaf::MipHeight => self.mip_dimension(false).map(|v| value(i64::from(v), 0.0)),
            Leaf::AllocMips => self.alloc_mips(a as usize).map(|()| value(0, 0.0)),
            Leaf::InvalidMip => self
                .log("Warning", &format!("WgpuDrv: DXT1 texture has invalid mip {}", a))
                .map(|()| value(0, 0.0)),
            Leaf::WriteMip => self.write_mip(a as usize, b as usize).map(|()| value(0, 0.0)),
            Leaf::UploadCompressed => {
                self.upload_compressed().map(|uploaded| value(i64::from(uploaded), 0.0))
            }
            Leaf::UploadUncompressed => self.upload_uncompressed(a as usize, b != 0).map(|()| value(0, 0.0)),
            Leaf::SceneFields => self.scene_fields().map(|()| value(0, 0.0)),
            Leaf::Wire => self.wire().map(|wire| value(i64::from(wire), 0.0)),
            Leaf::SceneWire => {
                self.scene_update(|scene| scene.is_wireframe_zfar = a != 0).map(|()| value(0, 0.0))
            }
            Leaf::SceneOrtho => self.scene_read(|scene| i64::from(scene.is_ortho)).map(|v| value(v, 0.0)),
            Leaf::Gamma => {
                Ok(value(0, f64::from(self.read_f32(unsafe { ptr::addr_of!((*self.device).gamma) }))))
            }
            Leaf::SceneGamma => self.scene_update(|scene| scene.gamma = x as f32).map(|()| value(0, 0.0)),
            Leaf::ActorBlending => Ok(value(
                i64::from(self.read_i32(unsafe { ptr::addr_of!((*self.device).actor_x_blending) }) != 0),
                0.0,
            )),
            Leaf::OneBlending => Ok(value(
                i64::from(self.read_i32(unsafe { ptr::addr_of!((*self.device).one_x_blending) }) != 0),
                0.0,
            )),
            Leaf::SceneColor => {
                self.scene_update(|scene| scene.light_color_intensity = x as f32).map(|()| value(0, 0.0))
            }
            Leaf::SceneMap => {
                self.scene_update(|scene| scene.light_map_intensity = x as f32).map(|()| value(0, 0.0))
            }
            Leaf::Count => self.draw_count().map(|count| value(i64::from(count), 0.0)),
            Leaf::CountWrite => self.set_draw_count(a as i32).map(|()| value(0, 0.0)),
            Leaf::FirstLog => self.log_first_draw().map(|()| value(0, 0.0)),
            Leaf::Submit => self.submit().map(|submitted| value(i64::from(submitted), 0.0)),
            Leaf::Points => Ok(value(i64::from(!self.call.borrow().points.is_null()), 0.0)),
            Leaf::NumPoints => {
                let call = self.call.borrow();
                let count = match self.action {
                    hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawTriangles
                    | hp2_wgpu::driver_policy::Hp2WgpuDriverAction::TrianglesBody => call.num_points,
                    hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawComplexSurface
                    | hp2_wgpu::driver_policy::Hp2WgpuDriverAction::ComplexBody => {
                        if call.current_poly.is_null() {
                            return Err(RuntimeError::new(
                                "Canonical complex surface has no current polygon",
                            ));
                        }
                        unsafe { ptr::addr_of!((*call.current_poly).num_pts).read_unaligned() }
                    }
                    _ => {
                        return Err(RuntimeError::new(
                            "Canonical NumPoints leaf reached outside a geometry draw",
                        ));
                    }
                };
                Ok(value(i64::from(count), 0.0))
            }
            Leaf::Indexed => Ok(value(i64::from(self.call.borrow().indexed), 0.0)),
            Leaf::NumIndices => Ok(value(i64::from(self.call.borrow().num_indices), 0.0)),
            Leaf::ReadIndex => self.read_index(a as usize).map(|index| value(i64::from(index), 0.0)),
            Leaf::PointExists => self.point_exists(a as usize).map(|exists| value(i64::from(exists), 0.0)),
            Leaf::InvalidVertex => self
                .log("Warning", "WgpuDrv: DrawTriangles contains an invalid vertex index")
                .map(|()| value(0, 0.0)),
            Leaf::AllocateVertices => self.allocate_vertices(a as usize, b != 0).map(|()| value(0, 0.0)),
            Leaf::FillVertex => self.fill_vertex(a as usize, b as usize).map(|()| value(0, 0.0)),
            Leaf::OutputCount => Ok(value(self.call.borrow().output_count as i64, 0.0)),
            Leaf::Upload => self.upload_for_draw().map(|id| value(id as i64, 0.0)),
            Leaf::HasTexture => {
                self.call.borrow_mut().has_texture = a != 0;
                Ok(value(0, 0.0))
            }
            Leaf::TextureMaterial => self.read_texture_material().map(|()| value(0, 0.0)),
            Leaf::TextureAlpha => self.read_texture_alpha().map(|()| value(0, 0.0)),
            Leaf::NeutralScale => {
                let flash = unsafe { ptr::addr_of!((*self.device).current_flash_scale).read_unaligned() };
                Ok(value(i64::from(flash == FPlane { x: 0.5, y: 0.5, z: 0.5, w: 0.0 }), 0.0))
            }
            Leaf::ZeroFog => {
                let fog = unsafe { ptr::addr_of!((*self.device).current_flash_fog).read_unaligned() };
                Ok(value(i64::from(fog == FPlane { x: 0.0, y: 0.0, z: 0.0, w: 0.0 }), 0.0))
            }
            Leaf::FlashScale => {
                let flash = unsafe { ptr::addr_of!((*self.device).current_flash_scale).read_unaligned() };
                Ok(value(0, f64::from(flash.x)))
            }
            Leaf::FlashAlpha => {
                self.call.borrow_mut().texture_alpha = x as f32;
                Ok(value(0, x))
            }
            Leaf::SurfaceTexture => {
                self.surface_field_ptr(|s| s.texture).map(|p| value(i64::from(!p.is_null()), 0.0))
            }
            Leaf::UploadDiffuse => self.upload_surface_texture(true, false).map(|id| value(id as i64, 0.0)),
            Leaf::LightMap => {
                self.surface_field_ptr(|s| s.light_map).map(|p| value(i64::from(!p.is_null()), 0.0))
            }
            Leaf::HasLightMap => {
                self.call.borrow_mut().has_light = a != 0;
                Ok(value(0, 0.0))
            }
            Leaf::UploadLight => self.upload_surface_texture(false, false).map(|id| value(id as i64, 0.0)),
            Leaf::FogMap => {
                self.surface_field_ptr(|s| s.fog_map).map(|p| value(i64::from(!p.is_null()), 0.0))
            }
            Leaf::FogMip => self.fog_mip().map(|present| value(i64::from(present), 0.0)),
            Leaf::FogData => self.mip_data().map(|present| value(i64::from(present), 0.0)),
            Leaf::HasFogMap => {
                self.call.borrow_mut().has_fog = a != 0;
                Ok(value(0, 0.0))
            }
            Leaf::UploadFog => self.upload_surface_texture(false, true).map(|id| value(id as i64, 0.0)),
            Leaf::Axes => self.surface_axes().map(|()| value(0, 0.0)),
            Leaf::FirstPoly => self.first_poly().map(|present| value(i64::from(present), 0.0)),
            Leaf::NextPoly => self.next_poly().map(|present| value(i64::from(present), 0.0)),
            Leaf::LightMaterial => self.light_material().map(|()| value(0, 0.0)),
            Leaf::FogMaterial => self.fog_material().map(|()| value(0, 0.0)),
            Leaf::SavedLight => Ok(value(i64::from(self.call.borrow().has_light), 0.0)),
            Leaf::SavedFog => Ok(value(i64::from(self.call.borrow().has_fog), 0.0)),
            Leaf::SavedTexture => Ok(value(i64::from(self.call.borrow().has_texture), 0.0)),
            _ => self.text_leaf(leaf, a, b, x).map(|(integer, real)| value(integer, real)),
        }
    }
}
