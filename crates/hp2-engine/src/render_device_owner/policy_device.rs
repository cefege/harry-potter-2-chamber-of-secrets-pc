//! `CorePolicy` viewport and client reads, logging, window and device
//! creation, surface configuration and frame lock/unlock.

use super::*;

impl CorePolicy<'_> {
    pub(super) fn viewport_width(&self) -> i32 {
        if self.viewport.is_null() {
            self.width.max(1)
        } else {
            unsafe { ptr::addr_of!((*self.viewport).base.size_x).read_unaligned() }
        }
    }
    pub(super) fn viewport_height(&self) -> i32 {
        if self.viewport.is_null() {
            self.height.max(1)
        } else {
            unsafe { ptr::addr_of!((*self.viewport).base.size_y).read_unaligned() }
        }
    }
    pub(super) fn viewport_dimension(
        &self,
        leaf: hp2_wgpu::driver_policy::Hp2WgpuDriverLeaf,
    ) -> RuntimeResult<i64> {
        use hp2_wgpu::driver_policy::Hp2WgpuDriverLeaf as Leaf;
        match leaf {
            Leaf::Drawable => {
                #[cfg(feature = "native-window")]
                if let Some(window) = self.window()? {
                    let (width, height) = unsafe {
                        hp2_platform::window_lifecycle::get_window_drawable_size(window.as_ptr().cast())
                    };
                    self.pixel_width.set(width);
                    self.pixel_height.set(height);
                }
                Ok(0)
            }
            Leaf::WindowSize => {
                #[cfg(feature = "native-window")]
                if let Some(window) =
                    self.window()?.and_then(|window| hp2_platform::native_window::window(window.as_ptr()))
                {
                    let size = window.inner_size().to_logical::<f64>(window.scale_factor());
                    self.logical_width.set(size.width.round().clamp(0.0, i32::MAX as f64) as i32);
                    self.logical_height.set(size.height.round().clamp(0.0, i32::MAX as f64) as i32);
                }
                Ok(0)
            }
            Leaf::PixelWidth => Ok(i64::from(self.pixel_width.get().max(1))),
            Leaf::PixelHeight => Ok(i64::from(self.pixel_height.get().max(1))),
            Leaf::LogicalHeight => Ok(i64::from(self.logical_height.get().max(1))),
            Leaf::LogicalFallback => {
                self.pixel_width.set(self.viewport_width().max(1));
                self.pixel_height.set(self.viewport_height().max(1));
                Ok(0)
            }
            _ => Ok(0),
        }
    }
    pub(super) fn client(&self) -> Option<*mut UClient> {
        if self.viewport.is_null() {
            return None;
        }
        let client = unsafe { ptr::addr_of!((*self.viewport).base.outer).read_unaligned().cast::<UClient>() };
        (!client.is_null()).then_some(client)
    }
    pub(super) fn brightness(&self) -> f32 {
        self.client().map_or(1.0, |client| unsafe { ptr::addr_of!((*client).brightness).read_unaligned() })
    }
    pub(super) fn log(&self, category: &str, message: &str) -> RuntimeResult<()> {
        let category = self.access.intern_str(category, hp2_core::name_owner::FindName::Add)?;
        let text = message.chars().map(u32::from).collect::<Vec<_>>();
        self.access.emit_log(category, &text)
    }
    pub(super) fn log_adapter(&self) -> RuntimeResult<()> {
        let name = self.with_resources(|resources| {
            Ok(resources
                .created
                .as_ref()
                .map_or_else(|| "unknown adapter".to_owned(), |created| created.adapter_name.clone()))
        })?;
        self.log("Log", &format!("WgpuDrv: selected adapter {name}"))?;
        // Separate line: harnesses parse the adapter line above as `selected adapter (.+)$`.
        // The backend and device type tell a real GPU from WARP or OpenGL in player logs.
        let kind = self.with_resources(|resources| {
            Ok(resources
                .created
                .as_ref()
                .map(|created| (created.backend, created.adapter.get_info().device_type)))
        })?;
        match kind {
            Some((backend, device_type)) => self.log(
                "Log",
                &format!("WgpuDrv: selected backend {} ({device_type:?})", hp2_wgpu::backend_name(backend)),
            ),
            None => Ok(()),
        }
    }
    pub(super) fn log_counts(&self) -> RuntimeResult<()> {
        let counts = self.with_resources(|resources| Ok(resources.loop_state.counts()))?;
        self.log(
            "Init",
            &format!(
                "WgpuDrv: frames presented={} occluded={} outdated={} other_failure={}",
                counts.presented, counts.occluded, counts.outdated, counts.other_failure,
            ),
        )
    }
    pub(super) fn window(&self) -> RuntimeResult<Option<NonNull<c_void>>> {
        #[cfg(feature = "native-window")]
        {
            if self.viewport.is_null() {
                return Ok(None);
            }
            let window = unsafe { ptr::addr_of!((*self.viewport).sdl_window).read_unaligned() };
            if window.is_null() {
                return Ok(None);
            }
            crate::platform_owner::sdl_window(self.access, self.viewport).map(Some)
        }
        #[cfg(not(feature = "native-window"))]
        {
            Ok(None)
        }
    }
    pub(super) fn create_metal(&self) -> RuntimeResult<bool> {
        #[cfg(hp2_metal_view)]
        {
            let Some(window) = self.window()? else {
                return Ok(false);
            };
            let Some(view) = hp2_platform::native_window::native_view(window.as_ptr()) else {
                return Ok(false);
            };
            self.with_resources(|resources| {
                resources.metal_view = Some(view);
                Ok(true)
            })
        }
        #[cfg(not(hp2_metal_view))]
        {
            Ok(false)
        }
    }
    pub(super) fn create_device(&self) -> RuntimeResult<bool> {
        #[cfg(feature = "native-window")]
        {
            let Some(backend) = hp2_wgpu::BackendChoice::from_ffi_discriminant(u32::from(
                self.read_u8(unsafe { ptr::addr_of!((*self.device).backend) }),
            )) else {
                return Ok(false);
            };
            let created = if hp2_platform::background_mode() {
                hp2_wgpu::create_device_sync(backend, None::<hp2_wgpu::HeadlessSurfaceCreator>)
            } else {
                let Some(window) =
                    self.window()?.and_then(|window| hp2_platform::native_window::window(window.as_ptr()))
                else {
                    return Ok(false);
                };
                let create_surface =
                    move |instance: &_| hp2_wgpu::create_window_surface(instance, window.clone());
                hp2_wgpu::create_device_sync(backend, Some(create_surface))
            };
            let Some(created) = created else {
                return Ok(false);
            };
            self.with_resources(|resources| {
                resources.created = Some(created);
                Ok(true)
            })
        }
        #[cfg(all(not(feature = "native-window"), hp2_browser_host))]
        {
            // SAFETY: the browser host retains its canvas for the session.
            let create_surface = |instance: &_| unsafe { hp2_wgpu::create_emscripten_surface(instance) };
            let Some(created) =
                hp2_wgpu::create_device_sync(hp2_wgpu::BackendChoice::Gl, Some(create_surface))
            else {
                return Err(RuntimeError::new("Could not initialize the browser WebGL renderer"));
            };
            self.with_resources(|resources| {
                resources.created = Some(created);
                Ok(true)
            })
        }
        #[cfg(all(not(feature = "native-window"), not(hp2_browser_host)))]
        {
            Ok(false)
        }
    }

    pub(super) fn configure_surface(&self) -> RuntimeResult<bool> {
        use hp2_wgpu::driver_policy::Hp2WgpuDriverLeaf as Leaf;
        self.viewport_dimension(Leaf::Drawable)?;
        let mut width = self.pixel_width.get();
        let mut height = self.pixel_height.get();
        if width <= 0 || height <= 0 {
            width = self.viewport_width().max(1);
            height = self.viewport_height().max(1);
            self.pixel_width.set(width);
            self.pixel_height.set(height);
        }
        let (width, height) = (width as u32, height as u32);
        self.with_resources(|resources| {
            let Some(created) = resources.created.as_ref() else {
                return Err(RuntimeError::new("Canonical WGPU device is unavailable"));
            };
            let vsync = if resources.persisted_graphics_loaded {
                self.read_u8(unsafe { ptr::addr_of!((*self.device).use_v_sync) })
            } else {
                let raw_aa = self.read_i32(unsafe { ptr::addr_of!((*self.device).use_aa) });
                let raw_samples = self.read_i32(unsafe { ptr::addr_of!((*self.device).num_aa_samples) });
                let raw_anisotropy = self.read_f32(unsafe { ptr::addr_of!((*self.device).max_anisotropy) });
                let default_clamp = hp2_wgpu::texture::anisotropy_clamp(raw_anisotropy);
                let defaults = StartupGraphics {
                    msaa: if raw_aa & 1 != 0 { raw_samples } else { 0 },
                    anisotropy: if default_clamp == 1 { 0 } else { default_clamp },
                    vsync: self.read_u8(unsafe { ptr::addr_of!((*self.device).use_v_sync) }),
                };
                let (requested, warnings) = read_startup_graphics(self.access, defaults)?;
                resources.startup_warnings = warnings;
                for warning in [
                    &resources.startup_warnings.msaa,
                    &resources.startup_warnings.anisotropy,
                    &resources.startup_warnings.vsync,
                ]
                .into_iter()
                .flatten()
                {
                    eprintln!("WgpuDrv: WARNING: {warning}");
                }
                resources.persisted_graphics = Some(requested);
                requested.vsync
            };
            if created.surface.is_none() && hp2_platform::background_mode() {
                unsafe {
                    ptr::addr_of_mut!((*self.device).use_v_sync).write_unaligned(vsync);
                }
                return Ok(true);
            }
            let (effective, warning) = fallback_apply(vsync, 1, |mode| {
                hp2_wgpu::configure_surface_for_vsync_strict(
                    created,
                    &mut resources.loop_state,
                    width,
                    height,
                    mode,
                )
            })
            .map_err(|e| RuntimeError::new(&format!("Cannot apply VSync or FIFO fallback: {e}")))?;
            if let Some(error) = &warning {
                eprintln!("WgpuDrv: WARNING: requested VSync mode {vsync} unavailable; using FIFO: {error}");
            }
            if !resources.persisted_graphics_loaded && warning.is_some() {
                resources.startup_warnings.vsync = warning;
            }
            unsafe {
                ptr::addr_of_mut!((*self.device).use_v_sync).write_unaligned(effective);
            }
            Ok(true)
        })
    }
    pub(super) fn lock_frame(&self, width: i64, height: i64) -> RuntimeResult<hp2_wgpu::FrameOutcome> {
        self.with_resources(|resources| {
            let Some(created) = resources.created.as_ref() else { return Err(RuntimeError::new("Canonical WGPU device is unavailable")); };
            let fullscreen = !self.viewport.is_null() && unsafe {
                hp2_platform::viewport::is_fullscreen((*self.viewport).blit_flags)
            };
            resources.loop_state.set_logical_scene_size(if fullscreen {
                Some((self.viewport_width().max(1) as u32, self.viewport_height().max(1) as u32))
            } else { None });
            let requested = if resources.persisted_world_scale_loaded {
                persisted_world_scale_percent(self.read_f32(unsafe { ptr::addr_of!((*self.device).render_scale) }))?
            } else {
                let section: Vec<u32> = "WgpuDrv.WgpuRenderDevice".chars().map(u32::from).collect();
                let key: Vec<u32> = "RenderScale".chars().map(u32::from).collect();
                let raw = self.access.config_get_units_from(None, &section, &key)?;
                let value = match raw {
                    Some(units) => units.into_iter().map(char::from_u32).collect::<Option<String>>().and_then(|text| text.trim().parse::<f32>().ok()),
                    None => Some(self.read_f32(unsafe { ptr::addr_of!((*self.device).render_scale) })),
                };
                match value.and_then(|value| persisted_world_scale_percent(value).ok()) {
                    Some(percent) => percent,
                    None => {
                        let warning = "invalid persisted world scale; using 100%".to_owned();
                        eprintln!("WgpuDrv: WARNING: {warning}");
                        resources.startup_warnings.scale = Some(warning);
                        100
                    }
                }
            };
            if !resources.persisted_world_scale_loaded { resources.startup_requested_scale = Some(requested); }
            let outcome = if created.surface.is_none() && hp2_platform::background_mode() {
                hp2_wgpu::lock_capture_only_frame_rgba(
                    created, &mut resources.loop_state, width.max(1) as u32, height.max(1) as u32,
                    self.screen_clear,
                )
            } else {
                hp2_wgpu::lock_frame_rgba(
                    created, &mut resources.loop_state, width.max(1) as u32, height.max(1) as u32,
                    self.screen_clear, self.read_u8(unsafe { ptr::addr_of!((*self.device).use_v_sync) }),
                )
            };
            // The first scene is created by Lock, not Init. Preflight before
            // any draws so the very first world uses the persisted setting.
            // A reset replaces RenderLoop, so this also reapplies it after a
            // device recreation without touching the stored property.
            if resources.loop_state.has_world_scale_frame() {
                let apply = (|| -> RuntimeResult<()> {
                    if resources.loop_state.world_scale() != requested {
                        let (effective, warning) = fallback_apply(requested, 100, |value| resources.loop_state.set_world_scale(created, value))
                            .map_err(|error| RuntimeError::new(&format!("Cannot apply world scale or 100% fallback: {error}")))?;
                        if let Some(error) = &warning { eprintln!("WgpuDrv: WARNING: requested world scale {requested}% unavailable; using 100%: {error}"); }
                        if warning.is_some() { resources.startup_warnings.scale = warning; }
                        unsafe { ptr::addr_of_mut!((*self.device).render_scale).write_unaligned(f32::from(effective) / 100.0); }
                    }
                    if !resources.persisted_graphics_loaded {
                        let graphics = resources.persisted_graphics.ok_or_else(|| RuntimeError::new("Persisted graphics settings were not prepared"))?;
                        let (anisotropy_warning, msaa_warning) = unsafe { apply_startup_scene(&mut resources.loop_state, created, self.device, graphics)? };
                        if let Some(error) = &anisotropy_warning { eprintln!("WgpuDrv: WARNING: requested anisotropy {}x unavailable; using off: {error}", graphics.anisotropy); }
                        if let Some(error) = &msaa_warning { eprintln!("WgpuDrv: WARNING: requested MSAA {}x unavailable; using off: {error}", graphics.msaa); }
                        if anisotropy_warning.is_some() { resources.startup_warnings.anisotropy = anisotropy_warning; }
                        if msaa_warning.is_some() { resources.startup_warnings.msaa = msaa_warning; }
                        resources.persisted_graphics_loaded = true;
                    }
                    if !resources.persisted_world_scale_loaded {
                        unsafe { ptr::addr_of_mut!((*self.device).render_scale).write_unaligned(f32::from(resources.loop_state.world_scale()) / 100.0); }
                        resources.persisted_world_scale_loaded = true;
                    }
                    Ok(())
                })();
                if let Err(error) = apply {
                    // Discard the acquired frame; it must not show a partial startup.
                    hp2_wgpu::unlock_frame(created, &mut resources.loop_state, false);
                    return Err(error);
                }
            }
            Ok(outcome)
        })
    }
    pub(super) fn unlock_frame(&self) -> RuntimeResult<bool> {
        self.with_resources(|resources| {
            let Some(created) = resources.created.as_ref() else {
                return Err(RuntimeError::new("Canonical WGPU device is unavailable"));
            };
            Ok(hp2_wgpu::unlock_frame(created, &mut resources.loop_state, self.blit))
        })
    }
}
