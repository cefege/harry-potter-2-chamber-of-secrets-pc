//! XI2 supplies transformed and untransformed valuators in the same report.

use x11_dl::{xinput2 as xi, xlib};

pub(super) struct Mouse {
    xlib: xlib::Xlib,
    display: *mut xlib::Display,
    opcode: i32,
}

impl Mouse {
    pub(super) fn new(existing_display: *mut std::ffi::c_void) -> Result<Self, String> {
        let xlib = xlib::Xlib::open().map_err(|e| e.to_string())?;
        let xi = xi::XInput2::open().map_err(|e| e.to_string())?;
        let name = unsafe { (xlib.XDisplayString)(existing_display.cast()) };
        let display = unsafe { (xlib.XOpenDisplay)(name) };
        if display.is_null() {
            return Err("could not open X11 display for relative mouse".into());
        }
        let mut mouse = Self { xlib, display, opcode: 0 };
        let mut event = 0;
        let mut error = 0;
        if unsafe {
            (mouse.xlib.XQueryExtension)(
                display,
                c"XInputExtension".as_ptr(),
                &mut mouse.opcode,
                &mut event,
                &mut error,
            )
        } == 0
        {
            return Err("XInput extension unavailable".into());
        }
        let (mut major, mut minor) = (2, 1);
        if unsafe { (xi.XIQueryVersion)(display, &mut major, &mut minor) } != xlib::Success as i32
            || (major, minor) < (2, 1)
        {
            return Err("XInput 2.1 is required for relative mouse while grabbed".into());
        }
        let mut bits = [0u8; (xi::XI_LASTEVENT as usize / 8) + 1];
        xi::XISetMask(&mut bits, xi::XI_RawMotion);
        let mut mask = xi::XIEventMask {
            deviceid: xi::XIAllMasterDevices,
            mask_len: bits.len() as i32,
            mask: bits.as_mut_ptr(),
        };
        let root = unsafe { (mouse.xlib.XDefaultRootWindow)(display) };
        if unsafe { (xi.XISelectEvents)(display, root, &mut mask, 1) } != xlib::Success as i32 {
            return Err("could not select XInput relative motion".into());
        }
        unsafe {
            (mouse.xlib.XSync)(display, xlib::False);
        }
        Ok(mouse)
    }

    pub(super) fn sample(&mut self) -> ((f64, f64), (f64, f64)) {
        let mut raw = (0.0, 0.0);
        let mut accelerated = (0.0, 0.0);
        unsafe {
            while (self.xlib.XPending)(self.display) > 0 {
                let mut event: xlib::XEvent = std::mem::zeroed();
                (self.xlib.XNextEvent)(self.display, &mut event);
                if event.get_type() != xlib::GenericEvent {
                    continue;
                }
                let cookie: &mut xlib::XGenericEventCookie = event.as_mut();
                if cookie.extension != self.opcode
                    || cookie.evtype != xi::XI_RawMotion
                    || (self.xlib.XGetEventData)(self.display, cookie) == 0
                {
                    continue;
                }
                let motion = &*(cookie.data.cast::<xi::XIRawEvent>());
                if motion.valuators.mask_len <= 0
                    || motion.valuators.mask.is_null()
                    || motion.valuators.values.is_null()
                    || motion.raw_values.is_null()
                {
                    (self.xlib.XFreeEventData)(self.display, cookie);
                    continue;
                }
                let mask =
                    std::slice::from_raw_parts(motion.valuators.mask, motion.valuators.mask_len as usize);
                let mut value = 0;
                for axis in 0..mask.len() * 8 {
                    if mask[axis / 8] & (1 << (axis % 8)) == 0 {
                        continue;
                    }
                    if axis < 2 {
                        let transformed = *motion.valuators.values.add(value);
                        let untransformed = *motion.raw_values.add(value);
                        if axis == 0 {
                            raw.0 += untransformed;
                            accelerated.0 += transformed;
                        } else {
                            raw.1 += untransformed;
                            accelerated.1 += transformed;
                        }
                    }
                    value += 1;
                }
                (self.xlib.XFreeEventData)(self.display, cookie);
            }
        }
        (raw, accelerated)
    }
}

impl Drop for Mouse {
    fn drop(&mut self) {
        unsafe {
            (self.xlib.XCloseDisplay)(self.display);
        }
    }
}
