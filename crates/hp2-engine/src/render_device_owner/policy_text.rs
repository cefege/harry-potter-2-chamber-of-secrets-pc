//! `CorePolicy` native text: text resources, layouts, measurement and drawing.

use super::*;

impl CorePolicy<'_> {
    pub(super) fn create_text(&self) -> RuntimeResult<bool> {
        #[cfg(hp2_text_coretext)]
        {
            let state = CoreTextState::new();
            let ready = state.ready;
            let reason = match state.status {
                0 => "text.ready",
                2 => "text.rasterizer_unavailable",
                _ => "text.fonts_unavailable",
            };
            self.with_resources(|resources| {
                resources.text.coretext = Some(state);
                Ok(ready)
            })?;
            self.log(
                "Init",
                &format!(
                    "WgpuDrv: native text backend {} ({reason})",
                    if ready { "ready" } else { "unavailable" }
                ),
            )?;
            Ok(ready)
        }
        #[cfg(hp2_text_freetype)]
        {
            let mut host = hp2_render::native_text_layout_freetype_host::Hp2TextLayoutFreeTypeHost::new();
            let services = host.services();
            let status = hp2_render::native_text_layout_freetype::probe(&services).unwrap_or(u32::MAX);
            let ready = status == 0;
            let reason = match status {
                0 => "text.ready",
                1 => "text.fonts_unavailable",
                2 => "text.rasterizer_unavailable",
                _ => "text.internal_error",
            };
            let state = FreeTypeState { ready, layouts: HashMap::new() };
            self.with_resources(|resources| {
                resources.text.freetype = Some(state);
                Ok(())
            })?;
            self.log(
                "Init",
                &format!(
                    "WgpuDrv: native text backend {} ({reason})",
                    if ready { "ready" } else { "unavailable" },
                ),
            )?;
            Ok(ready)
        }
        #[cfg(not(any(hp2_text_coretext, hp2_text_freetype)))]
        {
            self.log("Init", "WgpuDrv: native text backend unavailable (capability.compile_time_disabled)")?;
            Ok(false)
        }
    }
    pub(super) fn destroy_text(&self) -> RuntimeResult<()> {
        self.with_resources(|resources| {
            #[cfg(not(hp2_native_text))]
            let _ = resources;
            #[cfg(hp2_text_coretext)]
            {
                resources.text.coretext = None;
            }
            #[cfg(hp2_text_freetype)]
            {
                resources.text.freetype = None;
            }
            Ok(())
        })
    }
    fn text_backend(&self) -> RuntimeResult<bool> {
        self.with_resources(|resources| {
            #[cfg(hp2_text_coretext)]
            {
                Ok(resources.text.coretext.as_ref().is_some_and(|state| state.ready))
            }
            #[cfg(hp2_text_freetype)]
            {
                return Ok(resources.text.freetype.as_ref().is_some_and(|state| state.ready));
            }
            #[cfg(not(any(hp2_text_coretext, hp2_text_freetype)))]
            {
                let _ = resources;
                Ok(false)
            }
        })
    }
    pub(super) fn text_leaf(
        &self,
        leaf: hp2_wgpu::driver_policy::Hp2WgpuDriverLeaf,
        a: i64,
        b: i64,
        x: f64,
    ) -> RuntimeResult<(i64, f64)> {
        use hp2_wgpu::driver_policy::{Hp2WgpuDriverAction as Action, Hp2WgpuDriverLeaf as Leaf};
        let value = match leaf {
            Leaf::ResetLayout => {
                let mut call = self.call.borrow_mut();
                call.text_layout = ptr::null_mut();
                if !call.text_layout_output.is_null() {
                    unsafe {
                        call.text_layout_output.write(ptr::null_mut());
                    }
                }
                0
            }
            Leaf::TextBackend => i64::from(self.text_backend()?),
            Leaf::SafeOriginX => self.safe_text_origin(true)?,
            Leaf::SafeOriginY => self.safe_text_origin(false)?,
            Leaf::TextCreateScope => {
                hp2_wgpu::driver_policy::run_with(self.clone(), Action::CreateCanvasTextLayoutBody)?
            }
            Leaf::ProjectRequest => self.project_text_request()?,
            Leaf::CreateLayout => self.create_text_layout()?,
            Leaf::LayoutExists => i64::from(!self.call.borrow().text_layout.is_null()),
            Leaf::LayoutOrigin => self.set_text_layout_origin()?,
            Leaf::DestroyLayout => self.destroy_text_layout()?,
            Leaf::ResetMeasure => {
                let call = self.call.borrow();
                if !call.text_measure.is_null() {
                    unsafe {
                        call.text_measure.write(0);
                    }
                }
                if !call.text_measure_height.is_null() {
                    unsafe {
                        call.text_measure_height.write(0);
                    }
                }
                0
            }
            Leaf::MeasureLayout => self.measure_text_layout()?,
            Leaf::DrawBridge => i64::from(self.text_draw_bridge()?),
            Leaf::PrepareDraw => self.prepare_text_draw()?,
            Leaf::TextFields => self.read_text_fields()?,
            Leaf::DrawText => self.draw_text()?,
            Leaf::TextLogged => i64::from(TEXT_DRAW_LOGGED.load(Ordering::Relaxed)),
            Leaf::TextMarkLogged => {
                TEXT_DRAW_LOGGED.store(a != 0, Ordering::Relaxed);
                0
            }
            Leaf::TextLog => {
                let (glyphs, underlines, drawn) = {
                    let call = self.call.borrow();
                    (call.text_glyph_count, call.text_underline_count, call.text_drawn)
                };
                self.log("Dev", &format!(
                    "WgpuDrv: DrawCanvasText first call: glyphs={glyphs} underlines={underlines} result={}",
                    i32::from(drawn),
                ))?;
                0
            }
            Leaf::Frame => i64::from(!self.call.borrow().frame.is_null()),
            Leaf::IsLayout => i64::from(self.text_layout_exists()?),
            Leaf::TextDrawScope => {
                hp2_wgpu::driver_policy::run_with(self.clone(), Action::DrawCanvasTextBody)?
            }
            _ => return Err(RuntimeError::new("Unexpected canonical render text policy leaf")),
        };
        let _ = (b, x);
        Ok((value, 0.0))
    }
    fn project_text_request(&self) -> RuntimeResult<i64> {
        #[cfg(hp2_text_coretext)]
        {
            let request = self.call.borrow().text_request;
            if request.is_null() {
                return Ok(0);
            }
            let projected = unsafe { &*request };
            if projected.font.is_null() || projected.text.is_null() || projected.text_length < 0 {
                return Ok(0);
            }
            let clip_safe = |value: f32| {
                value.is_finite()
                    && f64::from(value) >= f64::from(i32::MIN)
                    && f64::from(value) <= f64::from(i32::MAX)
            };
            if !clip_safe(projected.clip_x) || !clip_safe(projected.clip_y) {
                return Ok(0);
            }
            let font = unsafe { &*projected.font.cast::<UFont>() };
            if font.pages.num < 0 {
                return Ok(0);
            }
            let family = fstring_units(font.font_name)?;
            let name = self.access.name_text(i32::from_ne_bytes(font.base.name))?;
            let mut call = self.call.borrow_mut();
            call.text_name = name;
            call.text_family = family;
            call.text_core_request =
                Some(hp2_render::native_text_layout_coretext::Hp2TextLayoutCoreTextRequest {
                    text: projected.text,
                    length: projected.text_length,
                    unit_bytes: 4,
                    name: call.text_name.as_ptr().cast(),
                    name_length: call.text_name.len(),
                    family: call.text_family.as_ptr().cast(),
                    family_length: call.text_family.len(),
                    font: projected.font,
                    font_height: font.font_height,
                    page_count: font.pages.num,
                    scale: projected.text_scale,
                    space_x: projected.space_x,
                    space_y: projected.space_y,
                    clip_x: projected.clip_x,
                    clip_y: projected.clip_y,
                    color: [projected.color.x, projected.color.y, projected.color.z, projected.color.w],
                    start_x: projected.start_x,
                    start_y: projected.start_y,
                    visible: projected.visible_source_characters,
                    ampersand: u8::from(projected.b_handle_ampersand != 0),
                    center: u8::from(projected.b_center != 0),
                    wrapped: u8::from(projected.mode == 1),
                    poly_flags: projected.poly_flags,
                    clip: u8::from(projected.b_clip != 0),
                });
            Ok(1)
        }
        #[cfg(hp2_text_freetype)]
        {
            let request = self.call.borrow().text_request;
            if request.is_null() {
                return Ok(0);
            }
            let projected = unsafe { &*request };
            if projected.font.is_null() || projected.text.is_null() || projected.text_length < 0 {
                return Ok(0);
            }
            let clip_safe = |value: f32| {
                value.is_finite()
                    && f64::from(value) >= f64::from(i32::MIN)
                    && f64::from(value) <= f64::from(i32::MAX)
            };
            if !clip_safe(projected.clip_x) || !clip_safe(projected.clip_y) {
                return Ok(0);
            }
            let font = unsafe { &*projected.font.cast::<UFont>() };
            let page_count = match usize::try_from(font.pages.num) {
                Ok(count) => count,
                Err(_) => return Ok(0),
            };
            let family = fstring_units(font.font_name)?;
            let name = self.access.name_text(i32::from_ne_bytes(font.base.name))?;
            let mut call = self.call.borrow_mut();
            call.text_name = name;
            call.text_family = family;
            call.text_freetype_request =
                Some(hp2_render::native_text_layout_freetype::Hp2TextLayoutFreeTypeRequest {
                    text: projected.text,
                    length: projected.text_length,
                    unit_bytes: 4,
                    name: call.text_name.as_ptr().cast(),
                    name_length: call.text_name.len(),
                    family: call.text_family.as_ptr().cast(),
                    family_length: call.text_family.len(),
                    font_height: font.font_height,
                    page_count,
                    has_font: 1,
                    scale: projected.text_scale,
                    space_x: projected.space_x,
                    space_y: projected.space_y,
                    clip_x: projected.clip_x,
                    clip_y: projected.clip_y,
                    color: [projected.color.x, projected.color.y, projected.color.z, projected.color.w],
                    start_x: projected.start_x,
                    start_y: projected.start_y,
                    visible: projected.visible_source_characters,
                    amp: u32::from(projected.b_handle_ampersand != 0),
                    center: u32::from(projected.b_center != 0),
                    wrapped: u32::from(projected.mode == 1),
                    poly_flags: projected.poly_flags,
                    clip: u8::from(projected.b_clip != 0),
                });
            Ok(1)
        }
        #[cfg(not(any(hp2_text_coretext, hp2_text_freetype)))]
        {
            Ok(0)
        }
    }
    fn safe_text_origin(&self, x_axis: bool) -> RuntimeResult<i64> {
        let request = self.call.borrow().text_request;
        if request.is_null() {
            return Ok(0);
        }
        let origin = unsafe { if x_axis { (*request).origin_x } else { (*request).origin_y } };
        let safe = origin.is_finite()
            && f64::from(origin) >= f64::from(i32::MIN)
            && f64::from(origin) <= f64::from(i32::MAX);
        Ok(i64::from(safe))
    }
    fn create_text_layout(&self) -> RuntimeResult<i64> {
        #[cfg(hp2_text_coretext)]
        {
            let (request, output, index, key) = {
                let call = self.call.borrow();
                let probe = call.text_core_request.as_ref().and_then(|request| {
                    // SAFETY: the policy call retains the projected request and UFont.
                    unsafe { CoreTextMeasureKey::new(request, &call.text_name, &call.text_family) }
                });
                let index = self.with_resources(|resources| {
                    Ok(probe.as_ref().and_then(|key| {
                        resources.text.coretext.as_ref().filter(|state| state.ready).and_then(|state| {
                            state.measure_cache.iter().position(|(cached, _)| cached.matches(key))
                        })
                    }))
                })?;
                let key =
                    if index.is_none() { probe.as_ref().map(CoreTextMeasureKey::to_owned_key) } else { None };
                (call.text_core_request, call.text_layout_output, index, key)
            };
            let Some(request) = request else {
                return Ok(0);
            };
            self.with_resources(|resources| {
                let Some(state) = resources.text.coretext.as_mut().filter(|state| state.ready) else {
                    return Ok(0);
                };
                if let Some(index) = index {
                    let (key, mut owned) = state.measure_cache.swap_remove(index);
                    let pointer = (&mut *owned.record) as *mut FCanvasTextLayout;
                    owned.measure_key = Some(key);
                    state.layouts.insert(pointer as usize, owned);
                    if !output.is_null() {
                        unsafe {
                            output.write(pointer);
                        }
                    }
                    self.call.borrow_mut().text_layout = pointer;
                    return Ok(1);
                }
                let services = hp2_render::native_text_layout_coretext_host::services();
                let layout = unsafe {
                    hp2_render::native_text_layout_coretext::create(
                        &services,
                        std::ptr::from_mut(&mut state.scratch).cast(),
                        &request,
                        font_page_height,
                    )
                };
                let Some(layout) = layout else {
                    return Ok(0);
                };
                let mut layout = Box::new(layout);
                let mut record =
                    Box::new(unsafe { std::mem::MaybeUninit::<FCanvasTextLayout>::zeroed().assume_init() });
                record.magic = NATIVE_TEXT_LAYOUT_MAGIC;
                record.raw = (&mut *layout as *mut hp2_render::native_text_layout_coretext::Layout).cast();
                let address = (&mut *record as *mut FCanvasTextLayout) as usize;
                let owned = OwnedCanvasTextLayout { record, layout, measure_key: key, draw_cache: None };
                state.layouts.insert(address, owned);
                let pointer = address as *mut FCanvasTextLayout;
                if !output.is_null() {
                    unsafe {
                        output.write(pointer);
                    }
                }
                self.call.borrow_mut().text_layout = pointer;
                Ok(1)
            })
        }
        #[cfg(hp2_text_freetype)]
        {
            let (request, output) = {
                let call = self.call.borrow();
                (call.text_freetype_request, call.text_layout_output)
            };
            let Some(request) = request else {
                return Ok(0);
            };
            self.with_resources(|resources| {
                let Some(state) = resources.text.freetype.as_mut().filter(|state| state.ready) else {
                    return Ok(0);
                };
                let mut host =
                    Box::new(hp2_render::native_text_layout_freetype_host::Hp2TextLayoutFreeTypeHost::new());
                freetype_font_pages(&mut host, request.font)?;
                let services = host.services();
                let layout = unsafe { hp2_render::native_text_layout_freetype::create(&services, &request) };
                let Some(layout) = layout else {
                    return Ok(0);
                };
                let mut layout = Box::new(layout);
                let mut record =
                    Box::new(unsafe { std::mem::MaybeUninit::<FCanvasTextLayout>::zeroed().assume_init() });
                record.magic = NATIVE_TEXT_LAYOUT_MAGIC;
                record.raw = (&mut *layout as *mut hp2_render::native_text_layout_freetype::Layout).cast();
                let address = (&mut *record as *mut FCanvasTextLayout) as usize;
                let pointer = address as *mut FCanvasTextLayout;
                state.layouts.insert(
                    address,
                    OwnedFreeTypeCanvasTextLayout { record, layout, host, draw_cache: None },
                );
                if !output.is_null() {
                    unsafe {
                        output.write(pointer);
                    }
                }
                self.call.borrow_mut().text_layout = pointer;
                Ok(1)
            })
        }
        #[cfg(not(any(hp2_text_coretext, hp2_text_freetype)))]
        {
            Ok(0)
        }
    }
    fn set_text_layout_origin(&self) -> RuntimeResult<i64> {
        #[cfg(hp2_text_coretext)]
        {
            let (pointer, request) = {
                let call = self.call.borrow();
                (call.text_layout, call.text_request)
            };
            if pointer.is_null() || request.is_null() {
                return Ok(0);
            }
            let origin = unsafe { ((*request).origin_x, (*request).origin_y) };
            self.with_resources(|resources| {
                let Some(state) = resources.text.coretext.as_mut() else {
                    return Ok(0);
                };
                let Some(layout) = state.layouts.get_mut(&(pointer as usize)) else {
                    return Ok(0);
                };
                layout.layout.set_origin(origin.0, origin.1);
                Ok(1)
            })
        }
        #[cfg(hp2_text_freetype)]
        {
            let (pointer, request) = {
                let call = self.call.borrow();
                (call.text_layout, call.text_request)
            };
            if pointer.is_null() || request.is_null() {
                return Ok(0);
            }
            let origin = unsafe { ((*request).origin_x, (*request).origin_y) };
            self.with_resources(|resources| {
                let Some(state) = resources.text.freetype.as_mut() else {
                    return Ok(0);
                };
                let Some(layout) = state.layouts.get_mut(&(pointer as usize)) else {
                    return Ok(0);
                };
                layout.layout.set_origin(origin.0, origin.1);
                Ok(1)
            })
        }
        #[cfg(not(any(hp2_text_coretext, hp2_text_freetype)))]
        {
            Ok(0)
        }
    }
    fn destroy_text_layout(&self) -> RuntimeResult<i64> {
        let pointer = self.call.borrow().text_layout;
        if pointer.is_null() {
            return Ok(0);
        }
        #[cfg(hp2_text_coretext)]
        self.with_resources(|resources| {
            if let Some(state) = resources.text.coretext.as_mut()
                && let Some(mut owned) = state.layouts.remove(&(pointer as usize))
                && let Some(key) = owned.measure_key.take()
            {
                const MAX_IDLE_MEASUREMENTS: usize = 128;
                if state.measure_cache.len() == MAX_IDLE_MEASUREMENTS {
                    state.measure_cache.remove(0);
                }
                state.measure_cache.push((key, owned));
            }
            Ok(0)
        })?;
        #[cfg(hp2_text_freetype)]
        self.with_resources(|resources| {
            if let Some(state) = resources.text.freetype.as_mut() {
                state.layouts.remove(&(pointer as usize));
            }
            Ok(0)
        })?;
        self.call.borrow_mut().text_layout = ptr::null_mut();
        Ok(0)
    }
    fn measure_text_layout(&self) -> RuntimeResult<i64> {
        let pointer = self.call.borrow().text_layout;
        if pointer.is_null() {
            return Ok(0);
        }
        #[cfg(hp2_text_coretext)]
        return self.with_resources(|resources| {
            let Some(state) = resources.text.coretext.as_ref() else {
                return Ok(0);
            };
            let Some(layout) = state.layouts.get(&(pointer as usize)) else {
                return Ok(0);
            };
            let view = layout.layout.view();
            let call = self.call.borrow();
            if !call.text_measure.is_null() {
                unsafe {
                    call.text_measure.write(view.width);
                }
            }
            if !call.text_measure_height.is_null() {
                unsafe {
                    call.text_measure_height.write(view.height);
                }
            }
            Ok(1)
        });
        #[cfg(hp2_text_freetype)]
        return self.with_resources(|resources| {
            let Some(state) = resources.text.freetype.as_ref() else {
                return Ok(0);
            };
            let Some(layout) = state.layouts.get(&(pointer as usize)) else {
                return Ok(0);
            };
            if !layout.valid() {
                return Ok(0);
            }
            let view = layout.layout.view();
            let call = self.call.borrow();
            if !call.text_measure.is_null() {
                unsafe {
                    call.text_measure.write(view.width);
                }
            }
            if !call.text_measure_height.is_null() {
                unsafe {
                    call.text_measure_height.write(view.height);
                }
            }
            Ok(1)
        });
        #[cfg(not(any(hp2_text_coretext, hp2_text_freetype)))]
        {
            Ok(0)
        }
    }
    fn text_layout_exists(&self) -> RuntimeResult<bool> {
        let pointer = self.call.borrow().text_layout;
        if pointer.is_null() {
            return Ok(false);
        }
        #[cfg(hp2_text_coretext)]
        return self.with_resources(|resources| {
            Ok(resources
                .text
                .coretext
                .as_ref()
                .and_then(|state| state.layouts.get(&(pointer as usize)))
                .is_some_and(OwnedCanvasTextLayout::valid))
        });
        #[cfg(hp2_text_freetype)]
        return self.with_resources(|resources| {
            Ok(resources
                .text
                .freetype
                .as_ref()
                .and_then(|state| state.layouts.get(&(pointer as usize)))
                .is_some_and(OwnedFreeTypeCanvasTextLayout::valid))
        });
        #[cfg(not(any(hp2_text_coretext, hp2_text_freetype)))]
        {
            Ok(false)
        }
    }
    fn text_draw_bridge(&self) -> RuntimeResult<bool> {
        let pointer = self.call.borrow().text_layout;
        if pointer.is_null() {
            return Ok(false);
        }
        #[cfg(hp2_text_coretext)]
        return self.with_resources(|resources| {
            Ok(resources
                .text
                .coretext
                .as_ref()
                .and_then(|state| state.layouts.get(&(pointer as usize)))
                .is_some_and(|layout| !layout.layout.draw_bridge().is_null()))
        });
        #[cfg(hp2_text_freetype)]
        return self.with_resources(|resources| {
            Ok(resources
                .text
                .freetype
                .as_ref()
                .and_then(|state| state.layouts.get(&(pointer as usize)))
                .is_some_and(|layout| !layout.layout.draw_bridge().is_null()))
        });
        #[cfg(not(any(hp2_text_coretext, hp2_text_freetype)))]
        {
            Ok(false)
        }
    }
    fn prepare_text_draw(&self) -> RuntimeResult<i64> {
        let pointer = self.call.borrow().text_layout;
        if pointer.is_null() {
            return Ok(0);
        }
        #[cfg(hp2_text_coretext)]
        {
            let counts = self.with_resources(|resources| {
                let Some(state) = resources.text.coretext.as_mut() else {
                    return Ok(None);
                };
                let Some(owned) = state.layouts.get_mut(&(pointer as usize)) else {
                    return Ok(None);
                };
                if !owned.valid() {
                    return Ok(None);
                }
                let cache = Box::new(coretext_draw_cache(&owned.layout)?);
                let bridge = &*cache as *const NativeTextDrawCache as *mut c_void;
                owned.layout.set_draw_bridge(bridge);
                let view = owned.layout.view();
                owned.draw_cache = Some(cache);
                Ok(Some((view.glyph_count, view.underline_count)))
            })?;
            if let Some((glyphs, underlines)) = counts {
                let mut call = self.call.borrow_mut();
                call.text_glyph_count = glyphs;
                call.text_underline_count = underlines;
            }
        }
        #[cfg(hp2_text_freetype)]
        {
            let counts = self.with_resources(|resources| {
                let Some(state) = resources.text.freetype.as_mut() else {
                    return Ok(None);
                };
                let Some(owned) = state.layouts.get_mut(&(pointer as usize)) else {
                    return Ok(None);
                };
                if !owned.valid() {
                    return Ok(None);
                }
                let cache = Box::new(freetype_draw_cache(&owned.layout)?);
                let bridge = (&*cache as *const FreeTypeDrawCache as *mut c_void);
                owned.layout.set_draw_bridge(bridge);
                let counts = (owned.layout.glyphs.len(), owned.layout.underlines.len());
                owned.draw_cache = Some(cache);
                Ok(Some(counts))
            })?;
            if let Some((glyphs, underlines)) = counts {
                let mut call = self.call.borrow_mut();
                call.text_glyph_count = glyphs;
                call.text_underline_count = underlines;
            }
        }
        Ok(0)
    }
    fn read_text_fields(&self) -> RuntimeResult<i64> {
        let pointer = self.call.borrow().text_layout;
        if pointer.is_null() {
            return Ok(0);
        }
        #[cfg(hp2_text_coretext)]
        {
            let fields = self.with_resources(|resources| {
                let Some(state) = resources.text.coretext.as_ref() else {
                    return Ok(None);
                };
                let Some(owned) = state.layouts.get(&(pointer as usize)) else {
                    return Ok(None);
                };
                if !owned.valid() {
                    return Ok(None);
                }
                let fields = owned.layout.fields();
                let view = owned.layout.view();
                Ok(Some((
                    TextLayoutFields {
                        start_x: fields.start_x,
                        start_y: fields.start_y,
                        origin_x: fields.origin_x,
                        origin_y: fields.origin_y,
                        clip_x: fields.clip_x,
                        clip_y: fields.clip_y,
                        clip: fields.clip != 0,
                        poly_flags: fields.poly_flags,
                        color: fields.color,
                    },
                    view.glyph_count,
                    view.underline_count,
                )))
            })?;
            if let Some((fields, glyphs, underlines)) = fields {
                let mut call = self.call.borrow_mut();
                call.text_fields = Some(fields);
                call.text_glyph_count = glyphs;
                call.text_underline_count = underlines;
            }
        }
        #[cfg(hp2_text_freetype)]
        {
            let fields = self.with_resources(|resources| {
                let Some(state) = resources.text.freetype.as_ref() else {
                    return Ok(None);
                };
                let Some(owned) = state.layouts.get(&(pointer as usize)) else {
                    return Ok(None);
                };
                if !owned.valid() {
                    return Ok(None);
                }
                let fields = owned.layout.fields();
                let view = owned.layout.view();
                Ok(Some((
                    TextLayoutFields {
                        start_x: fields.start_x,
                        start_y: fields.start_y,
                        origin_x: fields.origin_x,
                        origin_y: fields.origin_y,
                        clip_x: fields.clip_x,
                        clip_y: fields.clip_y,
                        clip: fields.clip != 0,
                        poly_flags: fields.poly_flags,
                        color: fields.color,
                    },
                    view.glyph_count,
                    view.underline_count,
                )))
            })?;
            if let Some((fields, glyphs, underlines)) = fields {
                let mut call = self.call.borrow_mut();
                call.text_fields = Some(fields);
                call.text_glyph_count = glyphs;
                call.text_underline_count = underlines;
            }
        }
        Ok(0)
    }
    fn draw_text(&self) -> RuntimeResult<i64> {
        let (pointer, frame, fields) = {
            let call = self.call.borrow();
            (call.text_layout, call.frame, call.text_fields)
        };
        if pointer.is_null() || frame.is_null() || fields.is_none() {
            return Ok(0);
        }
        let fields = fields.unwrap();
        #[cfg(not(hp2_native_text))]
        let _ = fields;
        let (fx2, fy2) = unsafe { ((*frame).fx2, (*frame).fy2) };
        #[cfg(hp2_text_coretext)]
        {
            let drawn = self.with_resources(|resources| {
                let Some(created) = resources.created.as_ref() else {
                    return Err(RuntimeError::new("Canonical WGPU device is unavailable for native text"));
                };
                let Some(state) = resources.text.coretext.as_mut() else {
                    return Ok(false);
                };
                let scratch = std::ptr::from_mut(&mut state.scratch);
                let Some(owned) = state.layouts.get_mut(&(pointer as usize)) else {
                    return Ok(false);
                };
                let Some(cache) = owned.draw_cache.as_ref() else {
                    return Ok(false);
                };
                let layout = hp2_wgpu::native_text::NativeTextLayout {
                    start_x: fields.start_x,
                    start_y: fields.start_y,
                    origin_x: fields.origin_x,
                    origin_y: fields.origin_y,
                    clip_x: fields.clip_x,
                    clip_y: fields.clip_y,
                    clip: fields.clip,
                    poly_flags: fields.poly_flags,
                    color: fields.color,
                };
                let services = hp2_render::native_text_layout_coretext_host::services();
                let raster = &cache.raster;
                let mut rasterize = |index: usize| {
                    let glyph = *raster.get(index)?;
                    unsafe {
                        hp2_render::native_text_layout_coretext::raster(
                            &services,
                            scratch.cast(),
                            glyph.font,
                            glyph.glyph,
                            glyph.bounds,
                            glyph.drawable,
                            NATIVE_TEXT_PAGE_SIZE,
                        )
                        .map(|(_, _, coverage)| coverage)
                    }
                };
                Ok(resources.loop_state.draw_native_text(
                    created,
                    &layout,
                    &cache.glyphs,
                    &cache.underlines,
                    fx2,
                    fy2,
                    &mut rasterize,
                ))
            })?;
            self.call.borrow_mut().text_drawn = drawn;
            Ok(i64::from(drawn))
        }
        #[cfg(hp2_text_freetype)]
        {
            let drawn = self.with_resources(|resources| {
                let Some(created) = resources.created.as_ref() else {
                    return Err(RuntimeError::new("Canonical WGPU device is unavailable for native text"));
                };
                let Some(state) = resources.text.freetype.as_mut() else {
                    return Ok(false);
                };
                let Some(owned) = state.layouts.get_mut(&(pointer as usize)) else {
                    return Ok(false);
                };
                let OwnedFreeTypeCanvasTextLayout { host, draw_cache, .. } = owned;
                let Some(cache) = draw_cache.as_ref() else {
                    return Ok(false);
                };
                let layout = hp2_wgpu::native_text::NativeTextLayout {
                    start_x: fields.start_x,
                    start_y: fields.start_y,
                    origin_x: fields.origin_x,
                    origin_y: fields.origin_y,
                    clip_x: fields.clip_x,
                    clip_y: fields.clip_y,
                    clip: fields.clip,
                    poly_flags: fields.poly_flags,
                    color: fields.color,
                };
                let placements = &cache.raster;
                let mut rasterize = |index: usize| {
                    let placement = *placements.get(index)?;
                    let services = host.services();
                    hp2_render::native_text_layout_freetype::raster(
                        &services,
                        &placement,
                        NATIVE_TEXT_PAGE_SIZE,
                    )?;
                    let coverage = host.take_alpha_buffer();
                    (!coverage.is_empty()).then_some(coverage)
                };
                Ok(resources.loop_state.draw_native_text(
                    created,
                    &layout,
                    &cache.glyphs,
                    &cache.underlines,
                    fx2,
                    fy2,
                    &mut rasterize,
                ))
            })?;
            self.call.borrow_mut().text_drawn = drawn;
            return Ok(i64::from(drawn));
        }
        #[cfg(not(any(hp2_text_coretext, hp2_text_freetype)))]
        {
            let _ = (fx2, fy2);
            Ok(0)
        }
    }
}
