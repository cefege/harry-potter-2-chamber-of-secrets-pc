//! Native canvas text: font pages, layout creation and destruction, measurement
//! and drawing through the shared driver policy.

use super::*;

#[cfg(all(feature = "renderer-wgpu", hp2_native_text))]
pub(super) fn fstring_units(value: TArrayRaw) -> RuntimeResult<Vec<u32>> {
    if value.num < 0 || (value.num > 0 && value.data.is_null()) {
        return Err(RuntimeError::new("Invalid canonical font FString"));
    }
    let length = usize::try_from(value.num)
        .ok()
        .filter(|&length| {
            length.checked_mul(std::mem::size_of::<u32>()).is_some_and(|bytes| isize::try_from(bytes).is_ok())
        })
        .ok_or_else(|| RuntimeError::new("Canonical font FString is too large"))?;
    if length == 0 {
        return Ok(Vec::new());
    }
    let units = unsafe { std::slice::from_raw_parts(value.data.cast::<u32>(), length) };
    let count = units.len() - if units.last() == Some(&0) { 1 } else { 0 };
    Ok(units[..count].to_vec())
}

#[cfg(all(feature = "renderer-wgpu", hp2_text_coretext))]
pub(super) unsafe extern "C" fn font_page_height(font: *const c_void, page: i32) -> i32 {
    if font.is_null() || page < 0 {
        return 0;
    }
    unsafe {
        let pages = ptr::addr_of!((*font.cast::<UFont>()).pages).read_unaligned();
        if page >= pages.num || pages.data.is_null() {
            return 0;
        }
        let page = pages.data.cast::<hp2_abi::engine::generated::FFontPage>().add(page as usize);
        let characters = ptr::addr_of!((*page).characters).read_unaligned();
        if characters.num <= 0 || characters.data.is_null() {
            return 0;
        }
        let records = characters.data.cast::<hp2_abi::engine::generated::FFontCharacter>();
        let mut height = 0;
        for index in 0..characters.num as usize {
            height = height.max(ptr::addr_of!((*records.add(index)).v_size).read_unaligned());
        }
        height
    }
}
#[cfg(all(feature = "renderer-wgpu", feature = "text-freetype", not(hp2_text_coretext)))]
pub(super) fn freetype_font_pages(
    host: &mut hp2_render::native_text_layout_freetype_host::Hp2TextLayoutFreeTypeHost,
    font: *const c_void,
) -> RuntimeResult<()> {
    use hp2_abi::engine::generated::{FFontCharacter, FFontPage};
    if font.is_null() {
        return Err(RuntimeError::new("FreeType text request has no UFont"));
    }
    let pages = unsafe { ptr::addr_of!((*font.cast::<UFont>()).pages).read_unaligned() };
    if pages.num < 0 || (pages.num > 0 && pages.data.is_null()) {
        return Err(RuntimeError::new("Canonical UFont has invalid page array"));
    }
    let count =
        usize::try_from(pages.num).map_err(|_| RuntimeError::new("Canonical UFont page count is invalid"))?;
    for index in 0..count {
        let page = unsafe { pages.data.cast::<FFontPage>().add(index).read_unaligned() };
        let characters = page.characters;
        if characters.num < 0 || (characters.num > 0 && characters.data.is_null()) {
            return Err(RuntimeError::new("Canonical UFont page has invalid character array"));
        }
        let character_count = usize::try_from(characters.num)
            .map_err(|_| RuntimeError::new("Canonical UFont character count is invalid"))?;
        let stride = std::mem::size_of::<FFontCharacter>();
        let length = character_count
            .checked_mul(stride)
            .filter(|&length| isize::try_from(length).is_ok())
            .ok_or_else(|| RuntimeError::new("Canonical UFont character span is too large"))?;
        let bytes = if length == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(characters.data.cast::<u8>(), length) }.to_vec()
        };
        host.add_page(hp2_render::native_text_layout_freetype_host::Hp2TextLayoutFreeTypePage::new(
            bytes,
            character_count,
            stride,
            std::mem::offset_of!(FFontCharacter, v_size),
        ));
    }
    Ok(())
}

/// Creates a canonical text layout through the shared WGPU driver policy.
///
/// # Safety
/// `device`, `request`, and `out_layout` must be readable/writable for this call.
pub(crate) unsafe fn create_canvas_text_layout(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    request: *const FCanvasTextRequest,
    out_layout: *mut *mut FCanvasTextLayout,
) -> RuntimeResult<bool> {
    if device.is_null() || request.is_null() || out_layout.is_null() {
        return Err(RuntimeError::new("Invalid canonical CreateCanvasTextLayout arguments"));
    }
    unsafe {
        out_layout.write_unaligned(ptr::null_mut());
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        let adapter = policy(access, device.cast(), viewport, 1, 1)?;
        {
            let mut call = adapter.call.borrow_mut();
            call.text_request = request;
            call.text_layout_output = out_layout;
        }
        Ok(with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::CreateCanvasTextLayout)? != 0)
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, request);
        Ok(false)
    }
}

/// Releases a canonical provider-owned text layout.
///
/// # Safety
/// `device` must be live; `layout` may be null or a live layout created by this renderer.
pub(crate) unsafe fn destroy_canvas_text_layout(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    layout: *mut FCanvasTextLayout,
) -> RuntimeResult<()> {
    if device.is_null() {
        return Err(RuntimeError::new("Null canonical DestroyCanvasTextLayout device"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        let adapter = policy(access, device.cast(), viewport, 1, 1)?;
        adapter.call.borrow_mut().text_layout = layout;
        with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DestroyCanvasTextLayout)?;
        Ok(())
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, layout);
        Ok(())
    }
}

/// Measures a canonical provider-owned text layout.
///
/// # Safety
/// `device`, `width`, and `height` must be valid; `layout` may be null or a live text layout.
pub(crate) unsafe fn measure_canvas_text(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    layout: *mut FCanvasTextLayout,
    width: *mut i32,
    height: *mut i32,
) -> RuntimeResult<bool> {
    if device.is_null() || width.is_null() || height.is_null() {
        return Err(RuntimeError::new("Invalid canonical MeasureCanvasText arguments"));
    }
    unsafe {
        width.write_unaligned(0);
        height.write_unaligned(0);
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        let adapter = policy(access, device.cast(), viewport, 1, 1)?;
        {
            let mut call = adapter.call.borrow_mut();
            call.text_layout = layout;
            call.text_measure = width;
            call.text_measure_height = height;
        }
        Ok(with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::MeasureCanvasText)? != 0)
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, layout);
        Ok(false)
    }
}

/// Draws a canonical provider-owned text layout into the active WGPU frame.
///
/// # Safety
/// `device`, `frame`, and `layout` must belong to the current live render graph.
pub(crate) unsafe fn draw_canvas_text(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    frame: *mut FSceneNode,
    layout: *mut FCanvasTextLayout,
) -> RuntimeResult<bool> {
    if device.is_null() {
        return Err(RuntimeError::new("Null canonical DrawCanvasText device"));
    }
    #[cfg(feature = "renderer-wgpu")]
    {
        let viewport = unsafe { ptr::addr_of!((*device).viewport).read_unaligned().cast::<USDLViewport>() };
        let adapter = policy(access, device.cast(), viewport, 1, 1)?;
        {
            let mut call = adapter.call.borrow_mut();
            call.frame = frame;
            call.text_layout = layout;
        }
        Ok(with_policy(adapter, hp2_wgpu::driver_policy::Hp2WgpuDriverAction::DrawCanvasText)? != 0)
    }
    #[cfg(not(feature = "renderer-wgpu"))]
    {
        let _ = (access, frame, layout);
        Ok(false)
    }
}
/// Converts the shared Canvas UTF-16 request to the host TCHAR scalar units
/// consumed by the native text providers.
pub(super) fn canvas_text_tchar_units(text: &[u16]) -> Vec<u32> {
    let mut units = Vec::with_capacity(text.len() + 1);
    units.extend(
        char::decode_utf16(text.iter().copied())
            .map(|decoded| u32::from(decoded.unwrap_or(char::REPLACEMENT_CHARACTER))),
    );
    units
}

/// Attempts the source `TryNativeCanvasText` flow through the real provider,
/// with only typed Core client/viewport access and no C++ engine callback.
///
/// # Safety
/// `device`, `frame`, `font`, and any text units must stay live through this
/// synchronous attempt; `view` and `request` must describe the active Canvas.
pub(crate) unsafe fn try_native_canvas_text(
    access: CoreAccess<'_>,
    device: *mut URenderDevice,
    frame: *mut FSceneNode,
    view: &crate::canvas_text::Hp2CanvasView,
    request: &crate::canvas_text::Hp2NativeTextRequest,
    font: *mut UFont,
    text: &[u16],
    color: crate::canvas_text::Hp2Plane,
) -> RuntimeResult<Option<(i32, i32)>> {
    if device.is_null() || font.is_null() || text.is_empty() {
        return Ok(None);
    }
    let viewport = unsafe { ptr::read_unaligned(ptr::addr_of!((*device).viewport)).cast::<UViewport>() };
    if viewport.is_null() {
        return Ok(None);
    }
    let client = unsafe { ptr::read_unaligned(ptr::addr_of!((*viewport).outer)).cast::<UClient>() };
    if client.is_null() {
        return Ok(None);
    }
    let font_name = unsafe { ptr::read_unaligned(ptr::addr_of!((*font).font_name)) };
    if font_name.num < 0 || (font_name.num > 0 && font_name.data.is_null()) {
        return Err(RuntimeError::new("Canonical UFont has an invalid FontName"));
    }
    let name_len = usize::try_from(font_name.num)
        .map_err(|_| RuntimeError::new("Canonical UFont FontName is invalid"))?;
    let name_units = if name_len == 0 {
        &[][..]
    } else {
        let byte_len = name_len
            .checked_mul(4)
            .filter(|&bytes| isize::try_from(bytes).is_ok())
            .ok_or_else(|| RuntimeError::new("Canonical UFont FontName is too large"))?;
        let _ = byte_len;
        unsafe { std::slice::from_raw_parts(font_name.data.cast::<u32>(), name_len) }
    };
    let name_nonempty = name_units.len() > if name_units.last() == Some(&0) { 1 } else { 0 };
    let native_text = unsafe { (*client).native_text() };
    if !native_text && !name_nonempty {
        return Ok(None);
    }
    let client_scale = unsafe {
        ptr::read_unaligned(ptr::addr_of!(
            (*client.cast::<hp2_abi::engine::generated::USDLClient>()).ui_scale
        ))
    };
    // `GetCanvasTextScale(Canvas)` over the same view and client UI scale.
    let text_scale = crate::canvas_text::text_scale_from(view, client_scale);
    let utf16_length = text.iter().position(|unit| *unit == 0).unwrap_or(text.len());
    let mut terminated = canvas_text_tchar_units(&text[..utf16_length]);
    let text_length = i32::try_from(terminated.len())
        .map_err(|_| RuntimeError::new("Canonical Canvas text exceeds native length range"))?;
    if text_length == 0 {
        return Ok(None);
    }
    terminated.push(0);
    let visible = if request.visible > 0 {
        let visible_units = usize::try_from(request.visible).unwrap_or(usize::MAX).min(utf16_length);
        i32::try_from(char::decode_utf16(text[..visible_units].iter().copied()).count())
            .map_err(|_| RuntimeError::new("Canonical Canvas visible text exceeds native length range"))?
    } else {
        text_length
    };
    let native_request = FCanvasTextRequest {
        font: font.cast(),
        text: terminated.as_mut_ptr().cast(),
        text_length,
        text_scale,
        space_x: view.space_x * text_scale,
        space_y: view.space_y * text_scale,
        origin_x: view.org_x,
        origin_y: view.org_y,
        clip_x: view.clip_x,
        clip_y: view.clip_y,
        start_x: request.draw_x,
        start_y: request.draw_y,
        poly_flags: request.flags,
        color: FPlane { x: color.x, y: color.y, z: color.z, w: color.w },
        b_clip: if request.clip != 0 { 1 } else { 0 },
        b_center: if request.center != 0 { 1 } else { 0 },
        b_handle_ampersand: if request.amp != 0 { 1 } else { 0 },
        visible_source_characters: visible,
        mode: if request.wrap != 0 { 1 } else { 0 },
    };
    let mut layout = ptr::null_mut();
    let create = unsafe { create_canvas_text_layout(access, device, &native_request, &mut layout) };
    let create = match create {
        Ok(value) => value,
        Err(error) => {
            if !layout.is_null() {
                unsafe {
                    destroy_canvas_text_layout(access, device, layout)?;
                }
            }
            return Err(error);
        }
    };
    let attempt = (|| -> RuntimeResult<Option<(i32, i32)>> {
        if !create || layout.is_null() {
            return Ok(None);
        }
        let mut width = 0;
        let mut height = 0;
        let measured = unsafe { measure_canvas_text(access, device, layout, &mut width, &mut height)? };
        if !measured {
            Ok(None)
        } else if request.flags & crate::canvas_text::PF_INVISIBLE != 0 {
            Ok(Some((width, height)))
        } else {
            let drawn = unsafe { draw_canvas_text(access, device, frame, layout)? };
            Ok(drawn.then_some((width, height)))
        }
    })();
    let destroy =
        if layout.is_null() { Ok(()) } else { unsafe { destroy_canvas_text_layout(access, device, layout) } };
    match (attempt, destroy) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Ok(result), Ok(())) => Ok(result),
    }
}
