//! Native splash window and its software-rendered BMP.

#[cfg(feature = "native-window")]
use crate::window_lifecycle::{self, NativeWindow};
#[cfg(feature = "native-window")]
use std::{cell::Cell, ffi::c_void, num::NonZeroU32, ptr, sync::Arc};
#[cfg(feature = "native-window")]
use winit::window::{Window, WindowId};

/// Opaque four-pointer layout retained for the launcher boundary.
#[cfg(feature = "native-window")]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SplashHandle {
    pub window: *mut NativeWindow,
    pub renderer: *mut c_void,
    pub texture: *mut c_void,
    pub surface: *mut c_void,
}

#[cfg(feature = "native-window")]
impl SplashHandle {
    const NULL: Self = Self {
        window: ptr::null_mut(),
        renderer: ptr::null_mut(),
        texture: ptr::null_mut(),
        surface: ptr::null_mut(),
    };
}

#[cfg(feature = "native-window")]
struct Splash {
    window: Arc<Window>,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    image: image::RgbImage,
}

#[cfg(feature = "native-window")]
thread_local! {
    static ACTIVE: Cell<*mut Splash> = const { Cell::new(ptr::null_mut()) };
}

#[cfg(feature = "native-window")]
impl Splash {
    fn present(&mut self) -> Result<(), softbuffer::SoftBufferError> {
        let size = self.window.inner_size();
        let (Some(width), Some(height)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return Ok(());
        };
        self.surface.resize(width, height)?;
        let mut buffer = self.surface.buffer_mut()?;
        let (image_width, image_height) = self.image.dimensions();
        for y in 0..size.height {
            let source_y = (u64::from(y) * u64::from(image_height) / u64::from(size.height)) as u32;
            for x in 0..size.width {
                let source_x = (u64::from(x) * u64::from(image_width) / u64::from(size.width)) as u32;
                let pixel = self.image.get_pixel(source_x, source_y).0;
                buffer[(y as usize) * size.width as usize + x as usize] =
                    u32::from(pixel[0]) << 16 | u32::from(pixel[1]) << 8 | u32::from(pixel[2]);
            }
        }
        buffer.present()
    }
}

#[cfg(feature = "native-window")]
fn redraw(id: WindowId) {
    ACTIVE.with(|active| {
        let splash = active.get();
        if !splash.is_null() {
            // SAFETY: the active pointer is installed from the owned handle and
            // removed before that handle is freed, all on the event-loop thread.
            let splash = unsafe { &mut *splash };
            if splash.window.id() == id {
                let _ = splash.present();
            }
        }
    });
}

/// Create and present a splash, returning an all-null handle on failure.
#[cfg(feature = "native-window")]
pub fn show_splash(bmp_bytes: &[u8]) -> SplashHandle {
    let Ok(image) = image::load_from_memory_with_format(bmp_bytes, image::ImageFormat::Bmp) else {
        return SplashHandle::NULL;
    };
    let image = image.to_rgb8();
    let (Ok(width), Ok(height)) = (i32::try_from(image.width()), i32::try_from(image.height())) else {
        return SplashHandle::NULL;
    };
    if width == 0 || height == 0 || ACTIVE.with(|active| !active.get().is_null()) {
        return SplashHandle::NULL;
    }
    let handle = window_lifecycle::create_window(width, height, 0);
    if handle.is_null() {
        return SplashHandle::NULL;
    }
    // Wayland must process the initial configure before a buffer is presented.
    crate::native_window::pump_events();
    let create = || {
        let window = crate::native_window::window(handle.cast())?;
        let context = softbuffer::Context::new(window.clone()).ok()?;
        let surface = softbuffer::Surface::new(&context, window.clone()).ok()?;
        Some(Box::new(Splash { window, surface, image }))
    };
    let Some(mut splash) = create() else {
        // SAFETY: this window was just created and has not been destroyed.
        unsafe { window_lifecycle::destroy_window(handle) };
        return SplashHandle::NULL;
    };
    if splash.present().is_err() {
        drop(splash);
        // SAFETY: the failed presentation still owns this live window.
        unsafe { window_lifecycle::destroy_window(handle) };
        return SplashHandle::NULL;
    }
    let texture = (&mut splash.surface as *mut softbuffer::Surface<Arc<Window>, Arc<Window>>).cast();
    let surface = (&mut splash.image as *mut image::RgbImage).cast();
    let renderer = Box::into_raw(splash);
    ACTIVE.with(|active| active.set(renderer));
    crate::native_window::set_redraw_callback(Some(redraw));
    crate::native_window::pump_events();
    SplashHandle { window: handle, renderer: renderer.cast(), texture, surface }
}

/// Destroy a splash returned by `show_splash`.
///
/// # Safety
/// The handle must be null or a live handle returned by `show_splash`, used once.
#[cfg(feature = "native-window")]
pub unsafe fn hide_splash(handle: SplashHandle) -> SplashHandle {
    if !handle.renderer.is_null() {
        ACTIVE.with(|active| active.set(ptr::null_mut()));
        crate::native_window::set_redraw_callback(None);
        // SAFETY: ownership of the allocation is transferred back exactly once.
        drop(unsafe { Box::from_raw(handle.renderer.cast::<Splash>()) });
    }
    if !handle.window.is_null() {
        // SAFETY: the caller guarantees this is the still-live splash window.
        unsafe { window_lifecycle::destroy_window(handle.window) };
    }
    SplashHandle::NULL
}
