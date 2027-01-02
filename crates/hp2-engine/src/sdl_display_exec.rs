//! Stock menu display commands on the canonical SDL viewport.
//!
//! Windowed choices use native logical bounds and are reconciled with the
//! window system's applied size. They do not imply exclusive fullscreen.
#[cfg(feature = "native-window")]
use hp2_abi::engine::generated::USDLViewport;
use hp2_abi::engine::generated::UViewport;
use hp2_core::core_access::{CoreAccess, RuntimeError, RuntimeResult};

#[cfg(any(test, feature = "native-window"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mode {
    width: i32,
    height: i32,
    bits: i32,
}

/// Physical output modes, not fullscreen-desktop sizes.
#[cfg(any(test, feature = "native-window"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PhysicalDisplayMode {
    pub width_px: i32,
    pub height_px: i32,
    pub bits_per_pixel: i32,
    pub refresh_hz: i32,
}
/// Source of the logical bounds used for window-size suggestions.
#[cfg(any(test, feature = "native-window"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(feature = "native-window"),
    expect(
        dead_code,
        reason = "only the native-window display provider reports Output and RenderTarget bounds; unit tests build without it"
    )
)]
pub(crate) enum WindowBoundsSource {
    WorkArea,
    Output,
    RenderTarget,
}

/// Physical display information and conservative logical-window suggestions.
/// Window sizes are logical coordinates, not exclusive physical modes.
#[cfg(any(test, feature = "native-window"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DisplayCapabilities {
    pub display_index: i32,
    pub physical_modes: Vec<PhysicalDisplayMode>,
    pub window_bound_width: i32,
    pub window_bound_height: i32,
    pub window_bounds_source: WindowBoundsSource,
    pub max_texture_dimension: u32,
    pub windowed_presets: Vec<(i32, i32)>,
}

#[cfg(any(test, feature = "native-window"))]
const STANDARD_LOGICAL_SIZES: &[(i32, i32)] = &[
    (640, 480),
    (800, 600),
    (1024, 768),
    (1280, 720),
    (1280, 800),
    (1280, 1024),
    (1366, 768),
    (1440, 900),
    (1600, 900),
    (1680, 1050),
    (1920, 1080),
    (1920, 1200),
    (2560, 1440),
    (2560, 1600),
    (3440, 1440),
    (3840, 2160),
];

#[cfg(any(test, feature = "native-window"))]
fn windowed_presets(
    usable: (i32, i32),
    min: (i32, i32),
    max: (i32, i32),
    renderer_max: u32,
) -> Vec<(i32, i32)> {
    STANDARD_LOGICAL_SIZES
        .iter()
        .copied()
        .filter(|&(w, h)| {
            w <= usable.0
                && h <= usable.1
                && w >= min.0.max(1)
                && h >= min.1.max(1)
                && (max.0 <= 0 || w <= max.0)
                && (max.1 <= 0 || h <= max.1)
                && w as u32 <= renderer_max
                && h as u32 <= renderer_max
        })
        .collect()
}

/// Physical output modes are used only as candidate dimensions. Fullscreen uses
/// them as logical scene sizes, not requests for exclusive display switches.
#[cfg(any(test, feature = "native-window"))]
fn logical_choices(
    caps: &DisplayCapabilities,
    current: Mode,
    fullscreen: bool,
    window_allowed: impl Fn(i32, i32) -> bool,
) -> Vec<Mode> {
    let mut choices = vec![current];
    let allowed = |w: i32, h: i32| {
        w > 0
            && h > 0
            && (w as u32) <= caps.max_texture_dimension
            && (h as u32) <= caps.max_texture_dimension
            && (fullscreen
                || (w <= caps.window_bound_width && h <= caps.window_bound_height && window_allowed(w, h)))
    };
    let candidates = STANDARD_LOGICAL_SIZES
        .iter()
        .copied()
        .chain(caps.physical_modes.iter().map(|m| (m.width_px, m.height_px)));
    for (width, height) in candidates {
        if allowed(width, height) {
            let mode = Mode { width, height, bits: current.bits };
            if !choices.contains(&mode) {
                choices.push(mode);
            }
        }
    }
    choices
}
#[cfg(any(test, feature = "native-window"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SetOutcome {
    Applied,
    Pending,
    Adjusted(Mode),
}

#[cfg(any(test, feature = "native-window"))]
trait Display {
    fn modes(&mut self) -> Result<Vec<Mode>, &'static str>;
    fn color_depths(&mut self) -> Result<Vec<i32>, &'static str> {
        Ok(self.modes()?.into_iter().map(|mode| mode.bits).collect())
    }
    fn current(&mut self) -> Result<Mode, &'static str>;
    fn set(&mut self, mode: Mode) -> Result<SetOutcome, &'static str>;
}

#[cfg(any(test, feature = "native-window"))]
fn response(display: &mut impl Display, command: &str) -> Option<String> {
    let (verb, _args) = command.trim().split_once(char::is_whitespace).unwrap_or((command.trim(), ""));
    if verb.eq_ignore_ascii_case("GETRES") {
        Some(match display.modes() {
            Ok(modes) => {
                let mut values = Vec::new();
                for mode in modes {
                    if mode.width > 0 && mode.height > 0 {
                        let value = format!("{}x{}", mode.width, mode.height);
                        if !values.contains(&value) {
                            values.push(value);
                        }
                    }
                }
                values.join(" ")
            }
            Err(e) => e.into(),
        })
    } else if verb.eq_ignore_ascii_case("GETCOLORDEPTHS") {
        Some(match display.color_depths() {
            Ok(depths) => {
                let mut values = Vec::new();
                for depth in depths {
                    if depth > 0 && !values.contains(&depth) {
                        values.push(depth);
                    }
                }
                values.sort_unstable();
                values.iter().map(i32::to_string).collect::<Vec<_>>().join(" ")
            }
            Err(e) => e.into(),
        })
    } else if verb.eq_ignore_ascii_case("GETCURRENTRES") {
        Some(match display.current() {
            Ok(m) => format!("{}x{}", m.width, m.height),
            Err(e) => e.into(),
        })
    } else if verb.eq_ignore_ascii_case("GETCURRENTCOLORDEPTH") {
        Some(match display.current() {
            Ok(m) => m.bits.to_string(),
            Err(e) => e.into(),
        })
    } else if verb.eq_ignore_ascii_case("SETRES") {
        let parsed: Vec<_> = _args.trim().split(['x', 'X']).collect();
        let mode = if parsed.len() == 3 {
            parsed[0]
                .parse::<i32>()
                .ok()
                .zip(parsed[1].parse::<i32>().ok())
                .zip(parsed[2].parse::<i32>().ok())
                .map(|((width, height), bits)| Mode { width, height, bits })
        } else {
            None
        };
        Some(match mode {
            Some(mode) if mode.width > 0 && mode.height > 0 && mode.bits > 0 => match display.set(mode) {
                Ok(SetOutcome::Pending) => "SetRes pending".into(),
                Ok(SetOutcome::Applied) => String::new(),
                Ok(SetOutcome::Adjusted(actual)) => format!(
                    "SetRes applied {}x{}x{} instead of {}x{}x{}",
                    actual.width, actual.height, actual.bits, mode.width, mode.height, mode.bits
                ),
                Err(e) => format!("SetRes failed: {e}"),
            },
            _ => "SetRes failed: expected WIDTHxHEIGHTxDEPTH".into(),
        })
    } else {
        None
    }
}

#[cfg(feature = "native-window")]
mod sdl {
    use super::*;
    use hp2_abi::engine::generated::{UClient, UObject};
    use std::{cell::RefCell, ffi::c_void};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum PreviewPhase {
        AwaitApply,
        Applying,
        Applied,
        RollbackArmed,
        RollingBack,
    }
    #[derive(Clone, Copy)]
    struct Preview {
        viewport: *mut USDLViewport,
        viewport_index: i32,
        client: *mut UClient,
        client_index: i32,
        owner: usize,
        window: *mut c_void,
        old: Mode,
        requested: Mode,
        fullscreen: bool,
        display_mode: hp2_platform::live_display_mode::DisplayMode,
        confirmed: (i32, i32),
        applied: Option<Mode>,
        phase: PreviewPhase,
    }
    thread_local! { static PREVIEWS: RefCell<Vec<Preview>> = const { RefCell::new(Vec::new()) }; }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Intent {
        None,
        Confirm,
        Rollback,
    }
    #[derive(Clone, Copy)]
    struct PendingResize {
        viewport: *mut USDLViewport,
        viewport_index: i32,
        owner: usize,
        window: *mut c_void,
        old: Mode,
        requested: Mode,
        persist: bool,
        rollback: bool,
        intent: Intent,
        client: *mut UClient,
        client_index: i32,
    }
    thread_local! { static PENDING_RESIZES: RefCell<Vec<PendingResize>> = const { RefCell::new(Vec::new()) }; }
    fn pending(viewport: *mut USDLViewport) -> Option<PendingResize> {
        PENDING_RESIZES.with(|items| items.borrow().iter().find(|p| p.viewport == viewport).copied())
    }
    fn set_intent(viewport: *mut USDLViewport, intent: Intent) {
        PENDING_RESIZES.with(|items| {
            if let Some(p) = items.borrow_mut().iter_mut().find(|p| p.viewport == viewport) {
                p.intent = intent;
            }
        });
    }
    fn take_pending(viewport: *mut USDLViewport) -> Option<PendingResize> {
        PENDING_RESIZES.with(|items| {
            let mut items = items.borrow_mut();
            items.iter().position(|p| p.viewport == viewport).map(|index| items.remove(index))
        })
    }
    #[cfg(test)]
    mod pending_tests {
        use super::*;

        #[test]
        fn rollback_supersedes_a_deferred_confirmation() {
            let viewport = std::ptr::null_mut();
            let mode = Mode { width: 800, height: 600, bits: 32 };
            PENDING_RESIZES.with(|items| {
                items.borrow_mut().push(PendingResize {
                    viewport,
                    viewport_index: 1,
                    owner: 1,
                    window: std::ptr::null_mut(),
                    old: mode,
                    requested: mode,
                    persist: false,
                    rollback: false,
                    intent: Intent::None,
                    client: std::ptr::null_mut(),
                    client_index: 2,
                })
            });
            set_intent(viewport, Intent::Confirm);
            assert_eq!(pending(viewport).map(|p| p.intent), Some(Intent::Confirm));
            set_intent(viewport, Intent::Rollback);
            assert_eq!(take_pending(viewport).map(|p| p.intent), Some(Intent::Rollback));
            assert!(pending(viewport).is_none());
        }
        #[test]
        fn preview_tracks_applied_size_separately_from_requested_size() {
            let viewport = std::ptr::null_mut();
            let requested = Mode { width: 800, height: 600, bits: 32 };
            let actual = Mode { width: 750, height: 550, bits: 32 };
            PREVIEWS.with(|items| {
                items.borrow_mut().push(Preview {
                    viewport,
                    viewport_index: 1,
                    client: std::ptr::null_mut(),
                    client_index: 2,
                    owner: 1,
                    window: std::ptr::null_mut(),
                    old: requested,
                    requested,
                    fullscreen: false,
                    display_mode: hp2_platform::live_display_mode::DisplayMode::Windowed,
                    confirmed: (640, 480),
                    applied: None,
                    phase: PreviewPhase::Applying,
                })
            });
            set_applied(viewport, actual);
            let preview = snapshot_for(viewport).expect("preview retained");
            assert_eq!(preview.requested, requested);
            assert_eq!(preview.applied, Some(actual));
            assert_eq!(preview.phase, PreviewPhase::Applied);
            clear(viewport);
        }
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Applied {
        Now(Mode),
        Pending,
    }
    fn set_applied(viewport: *mut USDLViewport, mode: Mode) {
        PREVIEWS.with(|previews| {
            if let Some(p) = previews.borrow_mut().iter_mut().find(|p| p.viewport == viewport) {
                p.applied = Some(mode);
                p.phase = PreviewPhase::Applied;
            }
        });
    }
    #[cfg(all(feature = "native-window-test-support", feature = "compiled-script-catalog"))]
    pub(super) fn mark_requested_applied(viewport: *mut USDLViewport) {
        if let Some(p) = snapshot_for(viewport) {
            set_applied(viewport, p.requested);
        }
    }
    pub(super) fn has_preview(viewport: *mut USDLViewport) -> bool {
        snapshot_for(viewport).is_some() || pending(viewport).is_some()
    }
    pub(super) fn resize_pending(viewport: *mut USDLViewport) -> bool {
        pending(viewport).is_some()
    }
    fn snapshot_for(viewport: *mut USDLViewport) -> Option<Preview> {
        PREVIEWS.with(|previews| previews.borrow().iter().find(|p| p.viewport == viewport).copied())
    }
    pub(super) fn clear(viewport: *mut USDLViewport) {
        PREVIEWS.with(|previews| previews.borrow_mut().retain(|p| p.viewport != viewport));
    }
    pub(super) fn cancel(viewport: *mut USDLViewport) {
        take_pending(viewport);
        clear(viewport);
    }
    pub(super) fn set_phase(viewport: *mut USDLViewport, phase: PreviewPhase) {
        PREVIEWS.with(|previews| {
            if let Some(p) = previews.borrow_mut().iter_mut().find(|p| p.viewport == viewport) {
                p.phase = phase;
            }
        });
    }
    fn owner_id(access: CoreAccess<'_>) -> Result<usize, &'static str> {
        access
            .owner_context::<crate::core_owner::EngineState>()
            .map(|owner| owner as *const _ as usize)
            .ok_or("resolution engine owner unavailable")
    }
    fn validate_snapshot(access: CoreAccess<'_>, p: Preview) -> Result<(), &'static str> {
        if owner_id(access)? != p.owner
            || p.viewport_index < 0
            || p.client_index < 0
            || access.object_at(p.viewport_index) != p.viewport.cast()
            || access.object_at(p.client_index) != p.client.cast()
        {
            return Err("resolution transaction owner disappeared");
        }
        unsafe {
            if (*p.viewport.cast::<UObject>()).object_flags & hp2_core::object_lifecycle::RF_DESTROYED != 0
                || (*p.client.cast::<UObject>()).object_flags & hp2_core::object_lifecycle::RF_DESTROYED != 0
                || (*p.viewport).base.outer.cast::<UClient>() != p.client
                || (*p.viewport).sdl_window.cast::<c_void>() != p.window
            {
                return Err("resolution transaction owner disappeared");
            }
        }
        Ok(())
    }
    /// Display index, usable logical bounds, their source, and the physical modes.
    pub(super) type PhysicalDisplayInfo = (i32, (i32, i32), WindowBoundsSource, Vec<PhysicalDisplayMode>);
    pub(super) fn physical_display_info(window: *mut c_void) -> Result<PhysicalDisplayInfo, &'static str> {
        let (usable, source) = hp2_platform::display_workarea::window_bounds(window)
            .map_err(|_| "display bounds unavailable")?;
        let source = match source {
            hp2_platform::display_workarea::BoundsSource::WorkArea => WindowBoundsSource::WorkArea,
            hp2_platform::display_workarea::BoundsSource::Output => WindowBoundsSource::Output,
        };
        let (display_index, modes) = hp2_platform::display_workarea::physical_modes(window)
            .map_err(|_| "display modes unavailable")?;
        let physical_modes = modes
            .into_iter()
            .map(|(width_px, height_px, bits_per_pixel, refresh_hz)| PhysicalDisplayMode {
                width_px,
                height_px,
                bits_per_pixel,
                refresh_hz,
            })
            .collect();
        Ok((display_index, usable, source, physical_modes))
    }
    pub(super) struct Backend<'a> {
        pub window: *mut c_void,
        pub access: CoreAccess<'a>,
        pub viewport: *mut USDLViewport,
    }
    impl Backend<'_> {
        pub(super) fn capabilities(&self) -> Result<DisplayCapabilities, &'static str> {
            if self.window.is_null() {
                // Windowless rendering has GPU limits, not a physical monitor.
                let max_texture_dimension = self.max_dimension()?;
                let limit = max_texture_dimension.min(i32::MAX as u32) as i32;
                return Ok(DisplayCapabilities {
                    display_index: -1,
                    physical_modes: Vec::new(),
                    window_bound_width: limit,
                    window_bound_height: limit,
                    window_bounds_source: WindowBoundsSource::RenderTarget,
                    max_texture_dimension,
                    windowed_presets: windowed_presets((limit, limit), (0, 0), (0, 0), max_texture_dimension),
                });
            }
            let (display_index, usable, window_bounds_source, physical_modes) =
                physical_display_info(self.window)?;
            // No minimum or maximum window constraints are configured by this owner.
            let (min_w, min_h, max_w, max_h) = (0, 0, 0, 0);
            let max_texture_dimension = self.max_dimension()?;
            Ok(DisplayCapabilities {
                display_index,
                physical_modes,
                window_bound_width: usable.0,
                window_bound_height: usable.1,
                window_bounds_source,
                max_texture_dimension,
                windowed_presets: windowed_presets(
                    usable,
                    (min_w, min_h),
                    (max_w, max_h),
                    max_texture_dimension,
                ),
            })
        }
        fn display_mode(&self) -> hp2_platform::live_display_mode::DisplayMode {
            hp2_platform::live_display_mode::DisplayMode::from_sdl_flags(unsafe {
                hp2_platform::window_lifecycle::get_window_flags(self.window.cast())
            })
        }
        fn fullscreen(&self) -> bool {
            if self.window.is_null() {
                unsafe { hp2_platform::viewport::is_fullscreen((*self.viewport).blit_flags) }
            } else {
                self.display_mode() != hp2_platform::live_display_mode::DisplayMode::Windowed
            }
        }
        fn window_size_allowed(&self, width: i32, height: i32) -> bool {
            width > 0 && height > 0
        }
        fn max_dimension(&self) -> Result<u32, &'static str> {
            let device = unsafe { (*self.viewport).base.ren_dev };
            unsafe {
                crate::render_device_owner::max_texture_dimension_2d(
                    self.access,
                    device.cast(),
                    &raw mut (*self.viewport).base,
                )
            }
            .map_err(|_| "renderer limits unavailable")
        }
        unsafe fn resize(&self, mode: Mode, window_size: (i32, i32)) -> Result<(), &'static str> {
            let fullscreen = self.fullscreen();
            let (w, h) = window_size;
            let vp = self.viewport;
            let device = unsafe { (*vp).base.ren_dev };
            if device.is_null() {
                return Err("renderer unavailable");
            }
            let scale = if fullscreen {
                hp2_platform::viewport::fullscreen_mouse_mapping(w, h, mode.width, mode.height)
                    .map(|(x, y, _, _)| (x, y))
                    .ok_or("window dimensions unavailable")?
            } else {
                hp2_platform::viewport::mouse_scale(w, h, mode.width, mode.height)
            };
            let previous =
                unsafe { ((*vp).base.size_x, (*vp).base.size_y, (*vp).mouse_scale_x, (*vp).mouse_scale_y) };
            unsafe {
                (*vp).base.size_x = mode.width;
                (*vp).base.size_y = mode.height;
                ((*vp).mouse_scale_x, (*vp).mouse_scale_y) = scale;
            }
            let color = unsafe { (*vp).base.color_bytes };
            let result = unsafe {
                crate::render_device_owner::set_res(
                    self.access,
                    device.cast(),
                    &raw mut (*vp).base,
                    mode.width,
                    mode.height,
                    color,
                    fullscreen,
                )
            };
            match result {
                Ok(true) => Ok(()),
                _ => {
                    unsafe {
                        (*vp).base.size_x = previous.0;
                        (*vp).base.size_y = previous.1;
                        (*vp).mouse_scale_x = previous.2;
                        (*vp).mouse_scale_y = previous.3;
                    }
                    Err("renderer resize failed")
                }
            }
        }
    }
    impl Display for Backend<'_> {
        fn modes(&mut self) -> Result<Vec<Mode>, &'static str> {
            let current = self.current()?;
            let caps = match self.capabilities() {
                Ok(caps) => caps,
                Err(error) => {
                    // The current live size is known even when discovery fails.
                    // Report the failure and expose no unverified alternatives.
                    let category = self
                        .access
                        .intern_str("Warning", hp2_core::name_owner::FindName::Add)
                        .map_err(|_| "cannot report display capability failure")?;
                    let message: Vec<u32> =
                        format!("GetRes capability discovery failed: {error}; showing only current size")
                            .chars()
                            .map(u32::from)
                            .collect();
                    self.access
                        .emit_log(category, &message)
                        .map_err(|_| "cannot report display capability failure")?;
                    return Ok(vec![current]);
                }
            };
            Ok(logical_choices(&caps, current, self.fullscreen(), |width, height| {
                self.window_size_allowed(width, height)
            }))
        }
        fn color_depths(&mut self) -> Result<Vec<i32>, &'static str> {
            Ok(vec![self.current()?.bits])
        }
        fn current(&mut self) -> Result<Mode, &'static str> {
            let (width, height, depth) = if self.window.is_null() {
                let (width, height, color_bytes) = unsafe {
                    (
                        (*self.viewport).base.size_x,
                        (*self.viewport).base.size_y,
                        (*self.viewport).base.color_bytes,
                    )
                };
                (width, height, color_bytes.checked_mul(8).ok_or("window color depth unavailable")?)
            } else {
                let (width, height) = if self.fullscreen() {
                    unsafe { ((*self.viewport).base.size_x, (*self.viewport).base.size_y) }
                } else {
                    unsafe { hp2_platform::window_lifecycle::get_window_size(self.window.cast()) }
                };
                let depth = hp2_platform::display_workarea::current_depth(self.window)
                    .map_err(|_| "window color depth unavailable")?;
                (width, height, depth)
            };
            if width <= 0 || height <= 0 || depth <= 0 {
                return Err("window mode unavailable");
            }
            Ok(Mode { width, height, bits: depth })
        }
        fn set(&mut self, mode: Mode) -> Result<SetOutcome, &'static str> {
            let preview = snapshot_for(self.viewport);
            if pending(self.viewport).is_some() {
                if let Some(p) = preview
                    && matches!(p.phase, PreviewPhase::RollbackArmed | PreviewPhase::RollingBack)
                    && mode == p.old
                {
                    set_intent(self.viewport, Intent::Rollback);
                    set_phase(self.viewport, PreviewPhase::RollingBack);
                    return Ok(SetOutcome::Pending);
                }
                return Err("window resize already pending");
            }
            if let Some(p) = preview {
                if validate_snapshot(self.access, p).is_err() {
                    clear(self.viewport);
                    return Err("resolution transaction owner disappeared");
                }
                if self.display_mode() != p.display_mode {
                    if !matches!(p.phase, PreviewPhase::RollbackArmed | PreviewPhase::RollingBack) {
                        return Err("display mode changed during resolution confirmation");
                    }
                    set_phase(self.viewport, PreviewPhase::RollingBack);
                    if unsafe {
                        hp2_platform::live_display_mode::set_mode(self.window.cast(), p.display_mode)
                    }
                    .is_err()
                    {
                        let settings = format!("{}x{}x{}", p.old.width, p.old.height, p.old.bits);
                        if unsafe {
                            crate::stock_resolution_deferred::queue_failed_rollback(
                                self.access,
                                self.viewport.cast(),
                                &settings,
                                "could not restore the previous display mode",
                            )
                        }
                        .is_err()
                        {
                            return Err("display mode rollback failed and retry could not be queued");
                        }
                        return Err("could not restore the previous display mode");
                    }
                    unsafe {
                        if p.fullscreen {
                            (*self.viewport).blit_flags |= hp2_platform::viewport::BLIT_FULLSCREEN;
                        } else {
                            (*self.viewport).blit_flags &= !hp2_platform::viewport::BLIT_FULLSCREEN;
                        }
                    }
                }
                match p.phase {
                    PreviewPhase::AwaitApply if mode == p.requested => {}
                    PreviewPhase::RollbackArmed | PreviewPhase::RollingBack if mode == p.old => {}
                    _ => return Err("resolution confirmation already pending"),
                }
            }
            let result = self.set_inner(mode, preview.is_none());
            match (preview, result) {
                (Some(p), Ok(Applied::Now(actual)))
                    if matches!(p.phase, PreviewPhase::RollbackArmed | PreviewPhase::RollingBack) =>
                {
                    if actual != p.old {
                        let settings = format!("{}x{}x{}", p.old.width, p.old.height, p.old.bits);
                        if unsafe {
                            crate::stock_resolution_deferred::queue_failed_rollback(
                                self.access,
                                self.viewport.cast(),
                                &settings,
                                "window manager could not restore the previous size",
                            )
                        }
                        .is_err()
                        {
                            return Err("resolution rollback failed and retry could not be queued");
                        }
                        return Err("window manager could not restore the previous size");
                    }
                    clear(self.viewport);
                    Ok(SetOutcome::Applied)
                }
                (Some(_), Ok(Applied::Now(actual))) => {
                    set_applied(self.viewport, actual);
                    Ok(if actual == mode { SetOutcome::Applied } else { SetOutcome::Adjusted(actual) })
                }
                (Some(p), Ok(Applied::Pending)) => {
                    if matches!(p.phase, PreviewPhase::RollbackArmed | PreviewPhase::RollingBack) {
                        set_phase(self.viewport, PreviewPhase::RollingBack);
                    } else {
                        set_phase(self.viewport, PreviewPhase::Applying);
                    }
                    Ok(SetOutcome::Pending)
                }
                (Some(p), Err(error)) => {
                    set_phase(self.viewport, PreviewPhase::RollingBack);
                    if !matches!(p.phase, PreviewPhase::RollbackArmed | PreviewPhase::RollingBack) {
                        match self.set_inner(p.old, false) {
                            Ok(Applied::Now(actual)) if actual == p.old => {
                                clear(self.viewport);
                                return Err(error);
                            }
                            Ok(Applied::Pending) => return Err(error),
                            _ => {}
                        }
                    }
                    let settings = format!("{}x{}x{}", p.old.width, p.old.height, p.old.bits);
                    if unsafe {
                        crate::stock_resolution_deferred::queue_failed_rollback(
                            self.access,
                            self.viewport.cast(),
                            &settings,
                            error,
                        )
                    }
                    .is_err()
                    {
                        return Err("resolution rollback failed and retry could not be queued");
                    }
                    Err(error)
                }
                (None, Ok(Applied::Now(actual))) => {
                    Ok(if actual == mode { SetOutcome::Applied } else { SetOutcome::Adjusted(actual) })
                }
                (None, Ok(Applied::Pending)) => Ok(SetOutcome::Pending),
                (None, Err(error)) => Err(error),
            }
        }
    }
    impl Backend<'_> {
        fn set_inner(&mut self, mut mode: Mode, persist: bool) -> Result<Applied, &'static str> {
            let requested = mode;
            let fullscreen = self.fullscreen();
            if fullscreen != unsafe { hp2_platform::viewport::is_fullscreen((*self.viewport).blit_flags) } {
                return Err("fullscreen state is inconsistent");
            }
            let old = self.current()?;
            if mode.bits != old.bits {
                return Err("window color depth cannot be changed");
            }
            let max = self.max_dimension()?;
            if mode.width as u32 > max || mode.height as u32 > max {
                return Err("unsupported renderer size");
            }
            if !fullscreen && !self.window_size_allowed(mode.width, mode.height) {
                return Err("unsupported window size");
            }
            let staged = if fullscreen {
                let vp = self.viewport;
                let device = unsafe { (*vp).base.ren_dev };
                Some(
                    unsafe {
                        crate::render_device_owner::prepare_fullscreen_targets(
                            self.access,
                            device.cast(),
                            &raw mut (*vp).base,
                            mode.width as u32,
                            mode.height as u32,
                        )
                    }
                    .map_err(|_| "renderer target allocation failed")?,
                )
            } else {
                None
            };
            let viewport_index = unsafe { (*self.viewport.cast::<UObject>()).index };
            let client = unsafe { (*self.viewport).base.outer.cast::<UClient>() };
            if viewport_index < 0
                || self.access.object_at(viewport_index) != self.viewport.cast()
                || client.is_null()
            {
                return Err("resolution transaction owner disappeared");
            }
            let client_index = unsafe { (*client.cast::<UObject>()).index };
            if client_index < 0 || self.access.object_at(client_index) != client.cast() {
                return Err("resolution transaction owner disappeared");
            }
            let owner = owner_id(self.access)?;
            let window_size = if self.window.is_null() {
                // Offscreen targets resize directly; no compositor acknowledgement.
                (mode.width, mode.height)
            } else if fullscreen {
                unsafe { hp2_platform::window_lifecycle::get_window_size(self.window.cast()) }
            } else if (old.width, old.height) == (mode.width, mode.height) {
                // An unchanged native size needs no compositor acknowledgement.
                (old.width, old.height)
            } else {
                match unsafe {
                    hp2_platform::window_lifecycle::request_window_size(
                        self.window.cast(),
                        mode.width,
                        mode.height,
                    )
                }? {
                    Some(size) => {
                        mode.width = size.0;
                        mode.height = size.1;
                        size
                    }
                    None => {
                        let rollback = snapshot_for(self.viewport).is_some_and(|p| {
                            matches!(p.phase, PreviewPhase::RollbackArmed | PreviewPhase::RollingBack)
                        });
                        let request = PendingResize {
                            viewport: self.viewport,
                            viewport_index,
                            owner,
                            window: self.window,
                            old,
                            requested: mode,
                            persist,
                            rollback,
                            intent: Intent::None,
                            client,
                            client_index,
                        };
                        PENDING_RESIZES.with(|items| items.borrow_mut().push(request));
                        return Ok(Applied::Pending);
                    }
                }
            };
            if let Err(error) = unsafe { self.resize(mode, window_size) } {
                if persist && self.restore(old).is_err() {
                    return Err("resize failed and rollback failed");
                }
                return Err(error);
            }
            if persist && crate::stock_resolution_deferred::retry_active() && mode != requested {
                return Err("window manager could not restore the previous size");
            }
            if !persist {
                if let Some(staged) = staged {
                    let vp = self.viewport;
                    let device = unsafe { (*vp).base.ren_dev };
                    if unsafe {
                        crate::render_device_owner::commit_fullscreen_targets(
                            self.access,
                            device.cast(),
                            &raw mut (*vp).base,
                            staged,
                        )
                    }
                    .is_err()
                    {
                        if unsafe { self.resize(old, window_size) }.is_err() {
                            return Err("renderer commit failed and rollback incomplete");
                        }
                        return Err("renderer commit failed");
                    }
                }
                return Ok(Applied::Now(mode));
            }
            let previous_config = unsafe {
                if fullscreen {
                    ((*client).fullscreen_viewport_x, (*client).fullscreen_viewport_y)
                } else {
                    ((*client).windowed_viewport_x, (*client).windowed_viewport_y)
                }
            };
            if let Err(error) = self.persist(mode, fullscreen) {
                if self.restore(old).is_err() {
                    return Err("config save failed and rollback incomplete");
                }
                return Err(error);
            }
            if let Some(staged) = staged {
                let vp = self.viewport;
                let device = unsafe { (*vp).base.ren_dev };
                if unsafe {
                    crate::render_device_owner::commit_fullscreen_targets(
                        self.access,
                        device.cast(),
                        &raw mut (*vp).base,
                        staged,
                    )
                }
                .is_err()
                {
                    unsafe {
                        (*client).fullscreen_viewport_x = previous_config.0;
                        (*client).fullscreen_viewport_y = previous_config.1;
                    }
                    let config_restored =
                        unsafe { self.access.save_config(client.cast(), 0x4000, None) }.is_ok();
                    let renderer_restored = self.restore(old).is_ok();
                    if !config_restored || !renderer_restored {
                        return Err("renderer commit failed and rollback incomplete");
                    }
                    return Err("renderer commit failed");
                }
            }
            Ok(Applied::Now(mode))
        }
        fn restore(&mut self, old: Mode) -> Result<(), &'static str> {
            let error = match self.set_inner(old, false) {
                Ok(Applied::Now(actual)) if actual == old => return Ok(()),
                Ok(Applied::Now(_)) => "window manager could not restore the previous size",
                Ok(Applied::Pending) => {
                    PENDING_RESIZES.with(|items| {
                        if let Some(p) = items.borrow_mut().iter_mut().find(|p| p.viewport == self.viewport) {
                            p.rollback = true;
                        }
                    });
                    return Ok(());
                }
                Err(error) => error,
            };
            let settings = format!("{}x{}x{}", old.width, old.height, old.bits);
            if unsafe {
                crate::stock_resolution_deferred::queue_failed_rollback(
                    self.access,
                    self.viewport.cast(),
                    &settings,
                    error,
                )
            }
            .is_err()
            {
                return Err("resolution rollback failed and retry could not be queued");
            }
            Err(error)
        }
        fn persist(&mut self, mode: Mode, fullscreen: bool) -> Result<(), &'static str> {
            let client = unsafe { (*self.viewport).base.outer.cast::<hp2_abi::engine::generated::UClient>() };
            if client.is_null() {
                return Err("client unavailable");
            }
            let (config_x, config_y) = unsafe {
                if fullscreen {
                    (&raw mut (*client).fullscreen_viewport_x, &raw mut (*client).fullscreen_viewport_y)
                } else {
                    (&raw mut (*client).windowed_viewport_x, &raw mut (*client).windowed_viewport_y)
                }
            };
            let old_config = unsafe { (*config_x, *config_y) };
            unsafe {
                *config_x = mode.width;
                *config_y = mode.height;
            }
            if unsafe { self.access.save_config(client.cast(), 0x4000, None) }.is_err() {
                unsafe {
                    *config_x = old_config.0;
                    *config_y = old_config.1;
                }
                // A failed save may have partially updated the config cache.
                if unsafe { self.access.save_config(client.cast(), 0x4000, None) }.is_err() {
                    return Err("config save failed and rollback incomplete");
                }
                return Err("config save failed");
            }
            Ok(())
        }
    }

    pub(super) unsafe fn begin_preview(
        access: CoreAccess<'_>,
        viewport: *mut USDLViewport,
        width: i32,
        height: i32,
    ) -> RuntimeResult<()> {
        if viewport.is_null() || width <= 0 || height <= 0 {
            return Err(RuntimeError::new("Invalid resolution preview"));
        }
        if crate::stock_display_control::display_transition_pending() {
            return Err(RuntimeError::new("Finish display mode confirmation before changing resolution"));
        }
        if pending(viewport).is_some() {
            return Err(RuntimeError::new("Window resize already pending"));
        }
        if let Some(p) = snapshot_for(viewport) {
            if validate_snapshot(access, p).is_ok() {
                return Err(RuntimeError::new("Resolution confirmation already pending"));
            }
            clear(viewport);
        }
        let vp_index = unsafe { (*viewport.cast::<UObject>()).index };
        let client = unsafe { (*viewport).base.outer.cast::<UClient>() };
        let window = unsafe { (*viewport).sdl_window.cast::<c_void>() };
        if vp_index < 0
            || access.object_at(vp_index) != viewport.cast()
            || client.is_null()
            || window.is_null()
        {
            return Err(RuntimeError::new("Resolution preview viewport unavailable"));
        }
        let client_index = unsafe { (*client.cast::<UObject>()).index };
        if client_index < 0 || access.object_at(client_index) != client.cast() {
            return Err(RuntimeError::new("Resolution preview client unavailable"));
        }
        let mut backend = Backend { window, access, viewport };
        let old = backend.current().map_err(RuntimeError::new)?;
        let fullscreen = backend.fullscreen();
        let confirmed = unsafe {
            if fullscreen {
                ((*client).fullscreen_viewport_x, (*client).fullscreen_viewport_y)
            } else {
                ((*client).windowed_viewport_x, (*client).windowed_viewport_y)
            }
        };
        let p = Preview {
            viewport,
            viewport_index: vp_index,
            client,
            client_index,
            owner: owner_id(access).map_err(RuntimeError::new)?,
            window,
            old,
            requested: Mode { width, height, bits: old.bits },
            fullscreen,
            display_mode: backend.display_mode(),
            confirmed,
            applied: None,
            phase: PreviewPhase::AwaitApply,
        };
        validate_snapshot(access, p).map_err(RuntimeError::new)?;
        PREVIEWS.with(|previews| previews.borrow_mut().push(p));
        Ok(())
    }
    pub(super) unsafe fn confirm_preview(
        access: CoreAccess<'_>,
        viewport: *mut USDLViewport,
    ) -> RuntimeResult<()> {
        let p =
            snapshot_for(viewport).ok_or_else(|| RuntimeError::new("No resolution confirmation pending"))?;
        if let Err(error) = validate_snapshot(access, p) {
            clear(viewport);
            return Err(RuntimeError::new(error));
        }
        if p.phase == PreviewPhase::Applying {
            set_intent(viewport, Intent::Confirm);
            return Ok(());
        }
        let mut backend = Backend { window: p.window, access, viewport };
        let failure = if p.phase != PreviewPhase::Applied || backend.display_mode() != p.display_mode {
            Some("Resolution changed before confirmation".to_owned())
        } else {
            match backend.current() {
                Ok(current) if Some(current) == p.applied => None,
                Ok(_) => Some("Resolution changed before confirmation".to_owned()),
                Err(error) => Some(format!("Resolution could not be verified before confirmation: {error}")),
            }
        };
        let client_dims = unsafe {
            if p.fullscreen {
                ((*p.client).fullscreen_viewport_x, (*p.client).fullscreen_viewport_y)
            } else {
                ((*p.client).windowed_viewport_x, (*p.client).windowed_viewport_y)
            }
        };
        let failure = failure.or_else(|| {
            (client_dims != p.confirmed).then(|| "Confirmed resolution changed during preview".to_owned())
        });
        if let Some(error) = failure {
            return Err(rollback_after_confirmation_error(&mut backend, p, &error));
        }
        let applied = p.applied.ok_or_else(|| RuntimeError::new("Resolution was not applied"))?;
        let units = |s: &str| s.chars().map(u32::from).collect::<Vec<_>>();
        let (x, y) = if p.fullscreen {
            ("FullscreenViewportX", "FullscreenViewportY")
        } else {
            ("WindowedViewportX", "WindowedViewportY")
        };
        let section = units("SDLDrv.SDLClient");
        let updates = [
            (section.clone(), units(x), units(&applied.width.to_string())),
            (section, units(y), units(&applied.height.to_string())),
        ];
        if let Err(error) = access.config_update_system_staged(&updates) {
            return Err(rollback_after_confirmation_error(
                &mut backend,
                p,
                &format!("Resolution save failed: {error}"),
            ));
        }
        unsafe {
            if p.fullscreen {
                (*p.client).fullscreen_viewport_x = applied.width;
                (*p.client).fullscreen_viewport_y = applied.height;
            } else {
                (*p.client).windowed_viewport_x = applied.width;
                (*p.client).windowed_viewport_y = applied.height;
            }
        }
        clear(viewport);
        Ok(())
    }
    fn rollback_after_confirmation_error(
        backend: &mut Backend<'_>,
        p: Preview,
        reason: &str,
    ) -> RuntimeError {
        if p.phase == PreviewPhase::RollingBack {
            return RuntimeError::new(&format!("{reason}; previous resolution restore remains pending"));
        }
        set_phase(p.viewport, PreviewPhase::RollingBack);
        match backend.set(p.old) {
            Ok(SetOutcome::Pending) => {
                RuntimeError::new(&format!("{reason}; previous resolution restore pending"))
            }
            Ok(SetOutcome::Applied) => RuntimeError::new(&format!("{reason}; previous resolution restored")),
            Ok(SetOutcome::Adjusted(_)) => {
                RuntimeError::new(&format!("{reason}; previous resolution restore was adjusted"))
            }
            Err(error) => {
                RuntimeError::new(&format!("{reason}; previous resolution restore failed: {error}"))
            }
        }
    }
    pub(super) unsafe fn arm_rollback(
        access: CoreAccess<'_>,
        viewport: *mut USDLViewport,
    ) -> RuntimeResult<()> {
        let p =
            snapshot_for(viewport).ok_or_else(|| RuntimeError::new("No resolution confirmation pending"))?;
        if let Err(error) = validate_snapshot(access, p) {
            clear(viewport);
            return Err(RuntimeError::new(error));
        }
        if !matches!(p.phase, PreviewPhase::Applied | PreviewPhase::Applying) {
            return Err(RuntimeError::new("Resolution rollback is not ready"));
        }
        set_phase(viewport, PreviewPhase::RollbackArmed);
        Ok(())
    }
    pub(super) unsafe fn finish_rollback(
        access: CoreAccess<'_>,
        viewport: *mut USDLViewport,
    ) -> RuntimeResult<()> {
        let Some(p) = snapshot_for(viewport) else { return Ok(()) };
        if let Err(error) = validate_snapshot(access, p) {
            clear(viewport);
            return Err(RuntimeError::new(error));
        }
        match p.phase {
            PreviewPhase::RollbackArmed => unsafe { rollback_preview(access, viewport) },
            PreviewPhase::RollingBack if pending(viewport).is_some() => Ok(()),
            PreviewPhase::RollingBack => {
                Err(RuntimeError::new("Resolution rollback failed and is queued for retry"))
            }
            _ => Err(RuntimeError::new("Resolution rollback was not armed")),
        }
    }
    pub(super) unsafe fn rollback_preview(
        access: CoreAccess<'_>,
        viewport: *mut USDLViewport,
    ) -> RuntimeResult<()> {
        let p =
            snapshot_for(viewport).ok_or_else(|| RuntimeError::new("No resolution confirmation pending"))?;
        if let Err(error) = validate_snapshot(access, p) {
            clear(viewport);
            return Err(RuntimeError::new(error));
        }
        set_phase(viewport, PreviewPhase::RollingBack);
        Backend { window: p.window, access, viewport }.set(p.old).map(|_| ()).map_err(RuntimeError::new)
    }
    pub(super) unsafe fn resized(
        access: CoreAccess<'_>,
        viewport: *mut USDLViewport,
        width: i32,
        height: i32,
        rendered: bool,
    ) -> RuntimeResult<()> {
        let Some(p) = pending(viewport) else { return Ok(()) };
        if owner_id(access).ok() != Some(p.owner)
            || p.viewport_index < 0
            || access.object_at(p.viewport_index) != viewport.cast()
            || p.client_index < 0
            || access.object_at(p.client_index) != p.client.cast()
            || unsafe { (*viewport).base.outer.cast::<UClient>() } != p.client
            || unsafe { (*viewport).sdl_window.cast::<c_void>() } != p.window
            || unsafe {
                (*viewport.cast::<UObject>()).object_flags & hp2_core::object_lifecycle::RF_DESTROYED != 0
                    || (*p.client.cast::<UObject>()).object_flags & hp2_core::object_lifecycle::RF_DESTROYED
                        != 0
            }
        {
            take_pending(viewport);
            clear(viewport);
            return Err(RuntimeError::new("Resolution transaction owner disappeared"));
        }
        // A queued event from an earlier configuration must not complete a
        // newer request after the window has already changed again.
        if unsafe { hp2_platform::window_lifecycle::get_window_size(p.window.cast()) } != (width, height) {
            return Ok(());
        }
        take_pending(viewport);
        let actual = Mode { width, height, bits: p.requested.bits };
        let mut backend = Backend { window: p.window, access, viewport };
        let rendered = rendered && !backend.fullscreen();
        if !rendered {
            crate::stock_resolution_deferred::complete_resize(viewport.cast(), false);
            if p.rollback {
                let settings = format!("{}x{}x{}", p.requested.width, p.requested.height, p.requested.bits);
                unsafe {
                    crate::stock_resolution_deferred::queue_failed_rollback(
                        access,
                        viewport.cast(),
                        &settings,
                        "renderer failed to restore the previous size",
                    )?;
                }
                return Err(RuntimeError::new("Renderer failed to restore the previous size"));
            }
            if snapshot_for(viewport).is_some() {
                unsafe {
                    rollback_preview(access, viewport)?;
                }
            } else if !backend.fullscreen() {
                backend.restore(p.old).map_err(RuntimeError::new)?;
            }
            return Err(RuntimeError::new("Renderer failed to apply window resize"));
        }
        if p.rollback {
            if actual == p.requested {
                crate::stock_resolution_deferred::complete_resize(viewport.cast(), true);
                clear(viewport);
                return Ok(());
            }
            crate::stock_resolution_deferred::complete_resize(viewport.cast(), false);
            let settings = format!("{}x{}x{}", p.requested.width, p.requested.height, p.requested.bits);
            unsafe {
                crate::stock_resolution_deferred::queue_failed_rollback(
                    access,
                    viewport.cast(),
                    &settings,
                    "window manager could not restore the previous size",
                )?;
            }
            return Err(RuntimeError::new("Window manager could not restore the previous size"));
        }
        if p.intent == Intent::Rollback {
            return unsafe { rollback_preview(access, viewport) };
        }
        if snapshot_for(viewport).is_some() {
            set_applied(viewport, actual);
            if p.intent == Intent::Confirm {
                if actual != p.requested {
                    unsafe {
                        rollback_preview(access, viewport)?;
                    }
                    return Err(RuntimeError::new(
                        "Window manager changed the requested size before confirmation",
                    ));
                }
                return unsafe { confirm_preview(access, viewport) };
            }
        } else if p.persist {
            if crate::stock_resolution_deferred::resize_in_flight(viewport.cast()) && actual != p.requested {
                crate::stock_resolution_deferred::complete_resize(viewport.cast(), false);
                return Err(RuntimeError::new("Window manager could not restore the previous size"));
            }
            if let Err(error) = backend.persist(actual, false) {
                crate::stock_resolution_deferred::complete_resize(viewport.cast(), false);
                backend.restore(p.old).map_err(RuntimeError::new)?;
                return Err(RuntimeError::new(error));
            }
            crate::stock_resolution_deferred::complete_resize(viewport.cast(), actual == p.requested);
        }
        Ok(())
    }
}
/// Forget outstanding resize transactions when their native window is destroyed.
#[cfg(feature = "native-window")]
pub(crate) fn cancel_resize(viewport: *mut USDLViewport) {
    sdl::cancel(viewport);
}
/// Whether an asynchronous native resize is awaiting its event.
#[cfg(feature = "native-window")]
pub(crate) fn resize_pending(viewport: *mut USDLViewport) -> bool {
    sdl::resize_pending(viewport)
}

/// Reconcile a native resize event after the renderer has handled its geometry.
#[cfg(feature = "native-window")]
pub(crate) unsafe fn resized(
    access: CoreAccess<'_>,
    viewport: *mut USDLViewport,
    width: i32,
    height: i32,
    rendered: bool,
) -> RuntimeResult<()> {
    unsafe { sdl::resized(access, viewport, width, height, rendered) }
}

/// Whether a resolution transaction owns this viewport. The display-mode
/// selector must not change fullscreen state while this is true.
#[cfg(feature = "native-window")]
pub(crate) fn preview_pending(viewport: *mut UViewport) -> bool {
    sdl::has_preview(viewport.cast())
}

/// Start before the stock preview SetRes. Only the requested size is allowed
/// until confirmation; neither client config fields nor the INI are changed.
/// The caller must pass a live SDL viewport and must pair every successful
/// begin with confirm or rollback on the video thread.
#[cfg(feature = "native-window")]
pub(crate) unsafe fn begin_preview(
    access: CoreAccess<'_>,
    viewport: *mut UViewport,
    width: i32,
    height: i32,
) -> RuntimeResult<()> {
    unsafe { sdl::begin_preview(access, viewport.cast(), width, height) }
}
/// Commit only on the stock Yes result.
#[cfg(feature = "native-window")]
pub(crate) unsafe fn confirm_preview(access: CoreAccess<'_>, viewport: *mut UViewport) -> RuntimeResult<()> {
    unsafe { sdl::confirm_preview(access, viewport.cast()) }
}
/// Before stock No, permit only its SetRes to the original live resolution.
/// Follow with finish_rollback after the script returns, even if it errors.
#[cfg(feature = "native-window")]
pub(crate) unsafe fn arm_rollback(access: CoreAccess<'_>, viewport: *mut UViewport) -> RuntimeResult<()> {
    unsafe { sdl::arm_rollback(access, viewport.cast()) }
}
/// Finish stock No: restore if the script skipped SetRes, and retain failures.
#[cfg(feature = "native-window")]
pub(crate) unsafe fn finish_rollback(access: CoreAccess<'_>, viewport: *mut UViewport) -> RuntimeResult<()> {
    unsafe { sdl::finish_rollback(access, viewport.cast()) }
}
/// Restore on No or timeout; a failed restore remains pending and is queued.
#[cfg(feature = "native-window")]
pub(crate) unsafe fn rollback_preview(access: CoreAccess<'_>, viewport: *mut UViewport) -> RuntimeResult<()> {
    unsafe { sdl::rollback_preview(access, viewport.cast()) }
}

/// Read the same live dimensions exposed by GetCurrentRes.
pub(crate) unsafe fn current_resolution(
    access: CoreAccess<'_>,
    viewport: *mut UViewport,
) -> RuntimeResult<Option<(i32, i32)>> {
    let class = access.native_class("SDLDrv.SDLViewport")?;
    if viewport.is_null() || !unsafe { hp2_core::object_model::is_a(viewport.cast(), class.cast()) } {
        return Ok(None);
    }
    #[cfg(feature = "native-window")]
    {
        let window = unsafe { (*viewport.cast::<USDLViewport>()).sdl_window };
        if window.is_null() && !hp2_platform::background_mode() {
            return Ok(None);
        }
        let mut backend = sdl::Backend { window: window.cast(), access, viewport: viewport.cast() };
        Ok(backend.current().ok().map(|mode| (mode.width, mode.height)))
    }
    #[cfg(not(feature = "native-window"))]
    {
        Ok(None)
    }
}

/// Dispatch only for actual SDL viewports. The command and viewport must be live.
pub(super) unsafe fn exec(
    access: CoreAccess<'_>,
    viewport: *mut UViewport,
    command: *const u32,
    output: &mut crate::exec_output::ExecOutput<'_>,
) -> RuntimeResult<bool> {
    let class = access.native_class("SDLDrv.SDLViewport")?;
    if !unsafe { hp2_core::object_model::is_a(viewport.cast(), class.cast()) } {
        return Ok(false);
    }
    let mut len = 0usize;
    while unsafe { *command.add(len) } != 0 {
        len += 1;
        if len > 4096 {
            return Err(RuntimeError::new("SDL display command too long"));
        }
    }
    let units = unsafe { std::slice::from_raw_parts(command, len) };
    let text: String = units.iter().filter_map(|&c| char::from_u32(c)).collect();
    #[cfg(feature = "native-window")]
    {
        let window = unsafe { (*viewport.cast::<USDLViewport>()).sdl_window };
        if window.is_null() && !hp2_platform::background_mode() {
            return Ok(false);
        }
        let verb = text.split_whitespace().next().unwrap_or("");
        if (verb.eq_ignore_ascii_case("TOGGLEFULLSCREEN") || verb.eq_ignore_ascii_case("ENDFULLSCREEN"))
            && (preview_pending(viewport) || crate::stock_display_control::display_transition_pending())
        {
            output(
                &"Finish the display confirmation before changing fullscreen mode"
                    .chars()
                    .map(u32::from)
                    .collect::<Vec<_>>(),
            )?;
            return Ok(true);
        }
        if let Some(reply) =
            response(&mut sdl::Backend { window: window.cast(), access, viewport: viewport.cast() }, &text)
        {
            output(&reply.chars().map(u32::from).collect::<Vec<_>>())?;
            return Ok(true);
        }
    }
    #[cfg(not(feature = "native-window"))]
    {
        let _ = (text, output);
    }
    Ok(false)
}

#[cfg(any(test, feature = "native-window-test-support"))]
pub mod tests {
    #[cfg(any(test, feature = "compiled-script-catalog"))]
    use super::*;
    #[cfg(all(feature = "native-window-test-support", feature = "compiled-script-catalog"))]
    fn native_test_window() -> *mut std::ffi::c_void {
        hp2_platform::native_window::initialize().expect("native event loop");
        let window = hp2_platform::window_lifecycle::create_window(777, 555, 0x8);
        assert!(!window.is_null(), "native test window");
        window.cast()
    }

    #[cfg(all(feature = "native-window-test-support", feature = "compiled-script-catalog"))]
    unsafe fn resize_test_window(window: *mut std::ffi::c_void, width: i32, height: i32) {
        unsafe { hp2_platform::window_lifecycle::set_window_size(window.cast(), width, height) };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            hp2_platform::native_window::pump_events();
            if unsafe { hp2_platform::window_lifecycle::get_window_size(window.cast()) } == (width, height) {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "window manager did not apply {width}x{height}");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[cfg(all(feature = "native-window-test-support", feature = "compiled-script-catalog"))]
    unsafe fn fullscreen_test_window(window: *mut std::ffi::c_void, enabled: bool) {
        let mode = if enabled {
            hp2_platform::live_display_mode::DisplayMode::BorderlessFullscreen
        } else {
            hp2_platform::live_display_mode::DisplayMode::Windowed
        };
        unsafe { hp2_platform::live_display_mode::set_mode(window.cast(), mode) }
            .expect("changing native fullscreen mode");
        hp2_platform::native_window::pump_events();
    }

    #[cfg(all(feature = "native-window-test-support", feature = "compiled-script-catalog"))]
    unsafe fn destroy_test_window(window: *mut std::ffi::c_void) {
        unsafe { hp2_platform::window_lifecycle::destroy_window(window.cast()) };
    }
    #[cfg(test)]
    struct Mock {
        current: Mode,
    }
    #[cfg(test)]
    impl Display for Mock {
        fn modes(&mut self) -> Result<Vec<Mode>, &'static str> {
            Ok(vec![
                Mode { width: 800, height: 600, bits: 32 },
                Mode { width: 800, height: 600, bits: 32 },
                Mode { width: 1920, height: 1080, bits: 24 },
            ])
        }
        fn current(&mut self) -> Result<Mode, &'static str> {
            Ok(self.current)
        }
        fn set(&mut self, mode: Mode) -> Result<SetOutcome, &'static str> {
            if mode.width > 2000 || mode.bits != 32 {
                return Err("unsupported mode");
            }
            self.current = mode;
            Ok(SetOutcome::Applied)
        }
    }
    #[cfg(test)]
    fn mock() -> Mock {
        Mock { current: Mode { width: 777, height: 555, bits: 32 } }
    }
    #[test]
    fn setres_reports_pending_and_applied_clamped_size() {
        struct ResultDisplay(SetOutcome);
        impl Display for ResultDisplay {
            fn modes(&mut self) -> Result<Vec<Mode>, &'static str> {
                Ok(Vec::new())
            }
            fn current(&mut self) -> Result<Mode, &'static str> {
                Err("unavailable")
            }
            fn set(&mut self, _: Mode) -> Result<SetOutcome, &'static str> {
                Ok(self.0)
            }
        }
        let mut display = ResultDisplay(SetOutcome::Pending);
        assert_eq!(response(&mut display, "SetRes 800x600x32").as_deref(), Some("SetRes pending"));
        display.0 = SetOutcome::Adjusted(Mode { width: 750, height: 550, bits: 32 });
        assert_eq!(
            response(&mut display, "SetRes 800x600x32").as_deref(),
            Some("SetRes applied 750x550x32 instead of 800x600x32")
        );
    }
    #[test]
    fn menu_queries_keep_modes_and_window_distinct() {
        let mut m = mock();
        assert_eq!(response(&mut m, "GetRes").unwrap(), "800x600 1920x1080");
        assert_eq!(response(&mut m, "GetColorDepths").unwrap(), "24 32");
        assert_eq!(response(&mut m, "GetCurrentRes").unwrap(), "777x555");
        assert_eq!(response(&mut m, "GetCurrentColorDepth").unwrap(), "32");
    }
    #[test]
    fn modern_windowed_presets_respect_workarea_window_and_renderer_limits() {
        let choices = windowed_presets((1920, 1080), (700, 500), (1600, 1000), 1500);
        assert!(choices.contains(&(1280, 720)));
        assert!(choices.contains(&(1440, 900)));
        assert!(!choices.contains(&(640, 480))); // below minimum
        assert!(!choices.contains(&(1600, 900))); // above renderer limit
        assert!(!choices.contains(&(1920, 1080))); // above window maximum
        assert!(windowed_presets((500, 400), (0, 0), (0, 0), 4096).is_empty());
    }
    #[test]
    fn logical_choices_include_current_and_real_display_dimensions_with_bounds() {
        let caps = DisplayCapabilities {
            display_index: 0,
            physical_modes: vec![
                PhysicalDisplayMode { width_px: 1500, height_px: 900, bits_per_pixel: 32, refresh_hz: 60 },
                PhysicalDisplayMode { width_px: 3840, height_px: 2160, bits_per_pixel: 32, refresh_hz: 60 },
            ],
            window_bound_width: 1920,
            window_bound_height: 1080,
            window_bounds_source: WindowBoundsSource::WorkArea,
            max_texture_dimension: 4096,
            windowed_presets: Vec::new(),
        };
        let current = Mode { width: 2222, height: 1111, bits: 32 };
        let window = logical_choices(&caps, current, false, |w, _| w <= 1600);
        assert_eq!(window[0], current); // retained even outside the work area
        assert!(window.iter().any(|m| (m.width, m.height) == (1500, 900)));
        assert!(window.iter().any(|m| (m.width, m.height) == (1280, 720)));
        assert!(!window.iter().any(|m| (m.width, m.height) == (3840, 2160)));
        assert!(!window.iter().any(|m| (m.width, m.height) == (1920, 1080)));
        let fullscreen = logical_choices(&caps, current, true, |_, _| false);
        assert!(fullscreen.iter().any(|m| (m.width, m.height) == (3840, 2160)));
        assert_eq!(fullscreen.iter().filter(|m| (m.width, m.height) == (3840, 2160)).count(), 1);
        assert!(fullscreen.iter().all(|m| m.bits == current.bits));
        let mut restricted = caps;
        restricted.max_texture_dimension = 1024;
        let fullscreen = logical_choices(&restricted, current, true, |_, _| true);
        assert_eq!(fullscreen[0], current);
        assert!(!fullscreen.iter().any(|m| (m.width, m.height) == (1500, 900)));
    }
    #[cfg(all(feature = "native-window-test-support", feature = "compiled-script-catalog"))]
    fn expect_restore_warning(action: impl FnOnce()) {
        let warnings = crate::stock_resolution_deferred::capture_warnings(action);
        assert_eq!(warnings.len(), 1, "failed restore must warn exactly once");
        assert!(warnings[0].contains("The previous resolution could not be restored"));
        assert!(warnings[0].contains("renderer limits unavailable"), "{}", warnings[0]);
        assert!(warnings[0].contains("The game will retry"));
    }

    #[cfg(feature = "compiled-script-catalog")]
    #[cfg(feature = "native-window-test-support")]
    pub fn player_console_command_reaches_sdl_menu_queries() {
        use hp2_abi::engine::generated::{APlayerPawn, TArrayRaw};
        use std::ptr;
        expect_restore_warning(|| unsafe {
            let window = native_test_window();
            let (display, usable, _, modes) = sdl::physical_display_info(window).unwrap_or_else(|error| {
                panic!("{error}: {:?}", hp2_platform::display_workarea::physical_modes(window))
            });
            assert!(display >= 0 && usable.0 > 0 && usable.1 > 0);
            assert!(!modes.is_empty());
            assert!(modes.iter().all(|m| m.width_px > 0 && m.height_px > 0));
            let owner = crate::render_owner::render_test_support::owner("menu-display-route");
            let access = owner.access();
            let actor = crate::render_owner::render_test_support::construct(access, "Engine.Camera")
                .cast::<APlayerPawn>();
            let client = crate::render_owner::render_test_support::construct(access, "SDLDrv.SDLClient");
            let class = access.native_class("SDLDrv.SDLViewport").unwrap();
            let vp = access
                .construct_object(class, client, 0, 0x4000, ptr::null_mut())
                .unwrap()
                .cast::<USDLViewport>();
            (*vp).sdl_window = window.cast();
            (*vp).base.actor = actor.cast();
            (*actor).player = vp.cast();
            let query = |text: &str| {
                let cmd: Vec<u32> = text.chars().map(u32::from).chain([0]).collect();
                let mut out = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
                crate::script_console_owner::player_console_command(
                    access,
                    actor,
                    cmd.as_ptr().cast(),
                    (&raw mut out).cast(),
                )
                .unwrap();
                let chars = if out.num > 0 {
                    std::slice::from_raw_parts(out.data.cast::<u32>(), out.num as usize - 1)
                } else {
                    &[]
                };
                let result: String = chars.iter().filter_map(|&c| char::from_u32(c)).collect();
                access.destroy_owned_fstring(&raw mut out).unwrap();
                result
            };
            // The compositor may round or clamp the requested logical size.
            let (width, height) = hp2_platform::window_lifecycle::get_window_size(window.cast());
            assert!(width > 0 && height > 0);
            let windowed_current = format!("{width}x{height}");
            assert_eq!(query("GetCurrentRes"), windowed_current);
            // With no renderer, discovery reports the failure and retains
            // only the known current size, not fabricated alternatives.
            let choices = query("GetRes");
            assert_eq!(choices, windowed_current);
            assert!(query("GetCurrentColorDepth").parse::<u32>().unwrap() > 0);
            fullscreen_test_window(window, true);
            (*vp).blit_flags |= hp2_platform::viewport::BLIT_FULLSCREEN;
            (*vp).base.size_x = 777;
            (*vp).base.size_y = 555;
            let fullscreen_current = query("GetCurrentRes");
            assert_eq!(fullscreen_current, "777x555");
            assert_eq!(query("GetRes"), fullscreen_current);
            let depth = query("GetCurrentColorDepth");
            assert!(query(&format!("SetRes 800x600x{depth}")).contains("renderer limits unavailable"));
            assert_eq!(query("GetCurrentRes"), fullscreen_current);
            // A timeout is processed after the tick even without another key event.
            // The renderer is deliberately absent, so a failed restoration
            // must remain available for the deferred retry path.
            let engine = crate::render_owner::render_test_support::construct(access, "Engine.GameEngine")
                .cast::<hp2_abi::engine::generated::UGameEngine>();
            let console = crate::render_owner::render_test_support::construct(access, "HGame.HPConsole")
                .cast::<hp2_abi::engine::generated::UConsole>();
            (*engine).client = client.cast();
            let mut list = [vp.cast::<UViewport>()];
            (*client.cast::<hp2_abi::engine::generated::UClient>()).viewports =
                TArrayRaw { data: list.as_mut_ptr().cast(), num: 1, max: 1 };
            (*vp).base.console = console.cast();
            (*console).viewport = vp.cast();
            let name = access.intern_str("ResTimeOutSettings", hp2_core::name_owner::FindName::Find).unwrap();
            let property = access.find_field(
                (*console.cast::<hp2_abi::engine::generated::UObject>()).class.cast(),
                name,
                access.native_class("Core.StrProperty").unwrap(),
            );
            assert!(!property.is_null());
            let pending =
                access.property_address(console.cast(), property.cast()).unwrap().cast::<TArrayRaw>();
            let old: Vec<hp2_core::ansi::Tchar> =
                format!("800x600x{depth}").chars().map(|ch| ch as hp2_core::ansi::Tchar).collect();
            let mut pending_value = pending.read_unaligned();
            access.write_vm_fstring_result(&mut pending_value, &old).unwrap();
            pending.write_unaligned(pending_value);
            crate::stock_resolution_deferred::process(access, engine).unwrap();
            let expected_pending = pending.read_unaligned();
            assert_eq!(expected_pending.num as usize, old.len() + 1, "failed restore must remain pending");
            let actual =
                std::slice::from_raw_parts(expected_pending.data.cast::<hp2_core::ansi::Tchar>(), old.len());
            assert_eq!(actual, old.as_slice(), "retry must retain the exact original settings");
            crate::stock_resolution_deferred::process(access, engine).unwrap();
            let still_pending = pending.read_unaligned();
            assert_eq!(
                still_pending.num as usize,
                old.len() + 1,
                "a throttled retry must not consume the failed restore"
            );
            assert_eq!(
                std::slice::from_raw_parts(still_pending.data.cast::<hp2_core::ansi::Tchar>(), old.len()),
                old.as_slice()
            );
            // A live stock page belongs to this viewport through Root.Console.
            // Its resolution display must follow current mode, not startup config.
            let construct = |name| crate::render_owner::render_test_support::construct(access, name);
            let page = construct("HGame.FESoundVideoPage");
            let root = construct("UWindow.UWindowRootWindow");
            let combo = construct("UWindow.UWindowComboControl");
            let edit = construct("UWindow.UWindowEditBox");
            let address = |obj: *mut hp2_abi::engine::generated::UObject, name: &str, kind: &str| {
                let n = access.intern_str(name, hp2_core::name_owner::FindName::Find).unwrap();
                let p = access.find_field((*obj).class.cast(), n, access.native_class(kind).unwrap());
                assert!(!p.is_null(), "missing {name}");
                access.property_address(obj, p.cast()).unwrap()
            };
            address(page, "Root", "Core.ObjectProperty")
                .cast::<*mut hp2_abi::engine::generated::UObject>()
                .write_unaligned(root);
            address(page, "ResolutionCombo", "Core.ObjectProperty")
                .cast::<*mut hp2_abi::engine::generated::UObject>()
                .write_unaligned(combo);
            address(root, "Console", "Core.ObjectProperty")
                .cast::<*mut hp2_abi::engine::generated::UObject>()
                .write_unaligned(console.cast());
            address(combo, "EditBox", "Core.ObjectProperty")
                .cast::<*mut hp2_abi::engine::generated::UObject>()
                .write_unaligned(edit);
            let shown = address(edit, "Value", "Core.StrProperty").cast::<TArrayRaw>();
            let mut shown_value = shown.read_unaligned();
            access.write_vm_fstring_result(&mut shown_value, &[54, 52, 48, 120, 52, 56, 48]).unwrap();
            shown.write_unaligned(shown_value);
            crate::stock_resolution_display::sync(access, engine).unwrap();
            let shown_value = shown.read_unaligned();
            let chars =
                std::slice::from_raw_parts(shown_value.data.cast::<u32>(), shown_value.num as usize - 1);
            assert_eq!(chars.iter().map(|&c| char::from_u32(c).unwrap()).collect::<String>(), "777x555");
            (*vp).base.size_x = 640;
            (*vp).base.size_y = 480;
            crate::stock_resolution_display::sync(access, engine).unwrap();
            let shown_value = shown.read_unaligned();
            let chars =
                std::slice::from_raw_parts(shown_value.data.cast::<u32>(), shown_value.num as usize - 1);
            assert_eq!(chars.iter().map(|&c| char::from_u32(c).unwrap()).collect::<String>(), "640x480");
            fullscreen_test_window(window, false);
            (*vp).blit_flags &= !hp2_platform::viewport::BLIT_FULLSCREEN;
            let windowed_current = query("GetCurrentRes");
            crate::stock_resolution_display::sync(access, engine).unwrap();
            let shown_value = shown.read_unaligned();
            let chars =
                std::slice::from_raw_parts(shown_value.data.cast::<u32>(), shown_value.num as usize - 1);
            assert_eq!(
                chars.iter().map(|&c| char::from_u32(c).unwrap()).collect::<String>(),
                windowed_current
            );
            (*vp).base.console = ptr::null_mut();
            (*console).viewport = ptr::null_mut();
            (*client.cast::<hp2_abi::engine::generated::UClient>()).viewports =
                TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
            (*engine).client = ptr::null_mut();
            (*actor).player = ptr::null_mut();
            (*vp).sdl_window = ptr::null_mut();
            destroy_test_window(window);
            drop(owner);
            hp2_platform::native_window::shutdown();
        });
    }
    #[cfg(feature = "compiled-script-catalog")]
    #[cfg(feature = "native-window-test-support")]
    pub fn preview_failure_keeps_confirmed_client_and_disk_and_queues_rollback() {
        use hp2_abi::engine::generated::{UClient, UConsole};
        use std::ptr;
        expect_restore_warning(|| unsafe {
            let window = native_test_window();
            let owner = crate::render_owner::render_test_support::owner("preview-failure");
            let access = owner.access();
            let client = crate::render_owner::render_test_support::construct(access, "SDLDrv.SDLClient")
                .cast::<UClient>();
            (*client).windowed_viewport_x = 1024;
            (*client).windowed_viewport_y = 768;
            let class = access.native_class("SDLDrv.SDLViewport").unwrap();
            let vp = access
                .construct_object(class, client.cast(), 0, 0x4000, ptr::null_mut())
                .unwrap()
                .cast::<USDLViewport>();
            (*vp).sdl_window = window.cast();
            let console = crate::render_owner::render_test_support::construct(access, "HGame.HPConsole")
                .cast::<UConsole>();
            (*console).viewport = vp.cast();
            (*vp).base.console = console.cast();
            let ini = std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").unwrap())
                .join(format!("render-preview-failure-{}/System/Default.ini", std::process::id()));
            let before = std::fs::read(&ini).unwrap();
            begin_preview(access, vp.cast(), 800, 600).unwrap();
            let mut backend = sdl::Backend { window, access, viewport: vp };
            let current = backend.current().unwrap();
            assert_eq!(
                backend.set(Mode { width: 900, height: 600, bits: current.bits }),
                Err("resolution confirmation already pending")
            );
            assert_eq!(
                backend.set(Mode { width: 800, height: 600, bits: current.bits }),
                Err("renderer limits unavailable")
            );
            assert!(
                begin_preview(access, vp.cast(), 640, 480).is_err(),
                "failed rollback must retain the transaction"
            );
            assert!(rollback_preview(access, vp.cast()).is_err(), "renderer remains unavailable");
            assert_eq!(((*client).windowed_viewport_x, (*client).windowed_viewport_y), (1024, 768));
            assert_eq!(
                std::fs::read(&ini).unwrap(),
                before,
                "failed preview or rollback must not write the INI"
            );
            sdl::clear(vp);
            (*vp).base.console = ptr::null_mut();
            (*console).viewport = ptr::null_mut();
            (*vp).sdl_window = ptr::null_mut();
            destroy_test_window(window);
            drop(owner);
            hp2_platform::native_window::shutdown();
        });
    }
    #[cfg(feature = "compiled-script-catalog")]
    #[cfg(feature = "native-window-test-support")]
    pub fn preview_confirmation_atomically_commits_config_only_on_yes() {
        use hp2_abi::engine::generated::{UClient, UConsole};
        use std::ptr;
        expect_restore_warning(|| unsafe {
            let window = native_test_window();
            let owner = crate::render_owner::render_test_support::owner("preview-confirm");
            let access = owner.access();
            let client = crate::render_owner::render_test_support::construct(access, "SDLDrv.SDLClient")
                .cast::<UClient>();
            (*client).windowed_viewport_x = 1024;
            (*client).windowed_viewport_y = 768;
            let vp = access
                .construct_object(
                    access.native_class("SDLDrv.SDLViewport").unwrap(),
                    client.cast(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<USDLViewport>();
            (*vp).sdl_window = window.cast();
            let console = crate::render_owner::render_test_support::construct(access, "HGame.HPConsole")
                .cast::<UConsole>();
            (*console).viewport = vp.cast();
            (*vp).base.console = console.cast();
            let ini = std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").unwrap())
                .join(format!("render-preview-confirm-{}/System/Default.ini", std::process::id()));
            let before = std::fs::read(&ini).unwrap();
            begin_preview(access, vp.cast(), 800, 600).unwrap();
            resize_test_window(window, 800, 600); // Successful preview without WGPU.
            sdl::mark_requested_applied(vp);
            assert_eq!(std::fs::read(&ini).unwrap(), before);
            assert_eq!(((*client).windowed_viewport_x, (*client).windowed_viewport_y), (1024, 768));
            confirm_preview(access, vp.cast()).unwrap();
            assert_eq!(((*client).windowed_viewport_x, (*client).windowed_viewport_y), (800, 600));
            let section: Vec<u32> = "SDLDrv.SDLClient".chars().map(u32::from).collect();
            let get = |key: &str| -> String {
                access
                    .config_get_units_from(None, &section, &key.chars().map(u32::from).collect::<Vec<_>>())
                    .unwrap()
                    .unwrap()
                    .into_iter()
                    .filter_map(char::from_u32)
                    .collect()
            };
            assert_eq!(get("WindowedViewportX"), "800");
            assert_eq!(get("WindowedViewportY"), "600");
            assert!(!preview_pending(vp.cast()));
            begin_preview(access, vp.cast(), 900, 600).unwrap();
            resize_test_window(window, 900, 600);
            sdl::mark_requested_applied(vp);
            let mut external = std::fs::read(&ini).unwrap();
            external.extend_from_slice(b"\n; external edit\n");
            std::fs::write(&ini, &external).unwrap();
            let error = confirm_preview(access, vp.cast()).unwrap_err().to_string();
            assert!(error.contains("Resolution save failed"), "{error}");
            assert_eq!(std::fs::read(&ini).unwrap(), external);
            assert_eq!(((*client).windowed_viewport_x, (*client).windowed_viewport_y), (800, 600));
            assert!(preview_pending(vp.cast()), "failed restore must remain queued");
            sdl::clear(vp);
            (*vp).base.console = ptr::null_mut();
            (*console).viewport = ptr::null_mut();
            (*vp).sdl_window = ptr::null_mut();
            destroy_test_window(window);
            drop(owner);
            hp2_platform::native_window::shutdown();
        });
    }
    #[cfg(feature = "compiled-script-catalog")]
    #[cfg(feature = "native-window-test-support")]
    pub fn resize_before_yes_schedules_restore_and_preserves_confirmed_settings() {
        use hp2_abi::engine::generated::{UClient, UConsole};
        use std::ptr;
        expect_restore_warning(|| unsafe {
            let window = native_test_window();
            let owner = crate::render_owner::render_test_support::owner("resized-confirm");
            let access = owner.access();
            let client = crate::render_owner::render_test_support::construct(access, "SDLDrv.SDLClient")
                .cast::<UClient>();
            (*client).windowed_viewport_x = 1024;
            (*client).windowed_viewport_y = 768;
            let vp = access
                .construct_object(
                    access.native_class("SDLDrv.SDLViewport").unwrap(),
                    client.cast(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<USDLViewport>();
            (*vp).sdl_window = window.cast();
            let console = crate::render_owner::render_test_support::construct(access, "HGame.HPConsole")
                .cast::<UConsole>();
            (*console).viewport = vp.cast();
            (*vp).base.console = console.cast();
            let ini = std::path::PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").unwrap())
                .join(format!("render-resized-confirm-{}/System/Default.ini", std::process::id()));
            let before = std::fs::read(&ini).unwrap();
            begin_preview(access, vp.cast(), 800, 600).unwrap();
            resize_test_window(window, 800, 600); // Successful preview without WGPU.
            sdl::mark_requested_applied(vp);
            resize_test_window(window, 850, 650); // Manual border resize before Yes.
            let error = confirm_preview(access, vp.cast()).unwrap_err().to_string();
            assert!(error.contains("Resolution changed before confirmation"), "{error}");
            assert!(error.contains("previous resolution restore failed"), "{error}");
            assert!(preview_pending(vp.cast()), "failed rollback must remain queued");
            assert_eq!(((*client).windowed_viewport_x, (*client).windowed_viewport_y), (1024, 768));
            assert_eq!(std::fs::read(&ini).unwrap(), before);
            let retry = confirm_preview(access, vp.cast()).unwrap_err().to_string();
            assert!(retry.contains("restore remains pending"), "{retry}");
            sdl::clear(vp);
            (*vp).base.console = ptr::null_mut();
            (*console).viewport = ptr::null_mut();
            (*vp).sdl_window = ptr::null_mut();
            destroy_test_window(window);
            drop(owner);
            hp2_platform::native_window::shutdown();
        });
    }
    #[cfg(feature = "compiled-script-catalog")]
    #[cfg(feature = "native-window-test-support")]
    pub fn fullscreen_conflict_is_blocked_and_external_change_restores_original_mode() {
        use hp2_abi::engine::generated::{UClient, UConsole};
        use std::ptr;
        expect_restore_warning(|| unsafe {
            let window = native_test_window();
            let owner = crate::render_owner::render_test_support::owner("fullscreen-preview-conflict");
            let access = owner.access();
            let client = crate::render_owner::render_test_support::construct(access, "SDLDrv.SDLClient")
                .cast::<UClient>();
            (*client).windowed_viewport_x = 1024;
            (*client).windowed_viewport_y = 768;
            let vp = access
                .construct_object(
                    access.native_class("SDLDrv.SDLViewport").unwrap(),
                    client.cast(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<USDLViewport>();
            (*vp).sdl_window = window.cast();
            let console = crate::render_owner::render_test_support::construct(access, "HGame.HPConsole")
                .cast::<UConsole>();
            (*console).viewport = vp.cast();
            (*vp).base.console = console.cast();
            begin_preview(access, vp.cast(), 800, 600).unwrap();
            let cmd: Vec<u32> = "TOGGLEFULLSCREEN\0".chars().map(u32::from).collect();
            let mut reply = Vec::new();
            assert!(
                exec(access, vp.cast(), cmd.as_ptr(), &mut |units| {
                    reply.extend_from_slice(units);
                    Ok(())
                })
                .unwrap()
            );
            assert!(
                reply
                    .iter()
                    .copied()
                    .filter_map(char::from_u32)
                    .collect::<String>()
                    .contains("Finish the display confirmation")
            );
            assert_eq!(hp2_platform::window_lifecycle::get_window_flags(window.cast()) & 0x1001, 0);
            // Simulate an independent window-system change that bypasses the command.
            sdl::mark_requested_applied(vp);
            fullscreen_test_window(window, true);
            (*vp).blit_flags |= hp2_platform::viewport::BLIT_FULLSCREEN;
            let error = confirm_preview(access, vp.cast()).unwrap_err().to_string();
            assert!(error.contains("Resolution changed before confirmation"), "{error}");
            assert_eq!(
                hp2_platform::window_lifecycle::get_window_flags(window.cast()) & 0x1001,
                0,
                "restore must first recover the original display mode"
            );
            assert!(!hp2_platform::viewport::is_fullscreen((*vp).blit_flags));
            assert!(
                preview_pending(vp.cast()),
                "missing renderer queues the remaining logical-size restoration"
            );
            assert_eq!(((*client).windowed_viewport_x, (*client).windowed_viewport_y), (1024, 768));
            sdl::clear(vp);
            (*vp).base.console = ptr::null_mut();
            (*console).viewport = ptr::null_mut();
            (*vp).sdl_window = ptr::null_mut();
            destroy_test_window(window);
            drop(owner);
            hp2_platform::native_window::shutdown();
        });
    }
    #[test]
    fn menu_apply_reject_and_revert() {
        let mut m = mock();
        let before = format!(
            "{}x{}",
            response(&mut m, "GetCurrentRes").unwrap(),
            response(&mut m, "GetCurrentColorDepth").unwrap()
        );
        assert_eq!(response(&mut m, "SetRes 800x600x32").unwrap(), "");
        assert_eq!(response(&mut m, "GetCurrentRes").unwrap(), "800x600");
        assert!(response(&mut m, "SetRes 3000x4000x32").unwrap().contains("unsupported"));
        assert!(response(&mut m, "SetRes 640x480x16").unwrap().contains("unsupported"));
        assert!(response(&mut m, "SetRes invalid").unwrap().contains("expected"));
        assert_eq!(response(&mut m, &format!("SetRes {before}")).unwrap(), "");
        assert_eq!(response(&mut m, "GetCurrentRes").unwrap(), "777x555");
        assert!(response(&mut m, "GetResExtra").is_none());
    }
}
