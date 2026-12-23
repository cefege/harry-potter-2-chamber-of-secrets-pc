//! Viewport policy and checked service-table adapters. The canonical Engine
//! path uses `hp2-engine::platform_owner::set_mouse_capture` to call
//! `set_mouse_capture_with` when `sdl` is enabled. That owner supplies the
//! live viewport state, window-flags query, and mouse-grab update callbacks.
//! Other policies and adapters in this module have their own call contracts.
use crate::input_pump as pump;
use crate::viewport;
use std::ffi::c_void;

/// Runs the source focus-only mouse capture transition against live owner state.
/// A missing window does not suppress capture, matching USDLViewport.
pub fn set_mouse_capture_with<E>(
    capture: i32,
    focus_only: i32,
    mut set_lost_grab: impl FnMut(bool) -> Result<(), E>,
    mut window_flags: impl FnMut() -> Result<Option<u32>, E>,
    mut update_grab: impl FnMut(i32) -> Result<(), E>,
) -> Result<(), E> {
    let mut capture = capture;
    if capture == 0 {
        set_lost_grab(false)?;
    } else if focus_only != 0
        && window_flags()?.is_some_and(|flags| flags & pump::sdl_window_flags::INPUT_FOCUS == 0)
    {
        capture = 0;
        set_lost_grab(true)?;
    }
    update_grab(capture)
}

/// One live scalar access, not an offset. Client fields use the invocation's
/// saved C, established by BindClient; viewport fields always use this.
/// cbindgen:prefix-with-name
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Hp2PlatformViewportField {
    SizeX,
    SizeY,
    ColorBytes,
    BlitFlags,
    LostGrab,
    LostFullscreen,
    MouseIsGrabbed,
    WindowsMouseAvailable,
    LastJoyHat,
    SelectedCursor,
    MouseScaleX,
    MouseScaleY,
    WindowedViewportX,
    WindowedViewportY,
    WindowedColorBits,
    FullscreenViewportX,
    FullscreenViewportY,
    FullscreenColorBits,
    BorderlessWindow,
    StartupFullscreen,
    UseDesktopResolution,
    /// Readable via the client's existing CaptureMouse field (SDLClient.cpp).
    CaptureMouse,
    /// Readable via the client's existing JoyHatFoldsToButtons field.
    JoyHatFoldsToButtons,
    /// Readable via the client's existing JoystickDeadZone field.
    JoystickDeadZone,
    /// Readable via the client's existing ScaleJBX field.
    ScaleJBX,
    /// Readable via the client's existing ScaleJBY field.
    ScaleJBY,
}

/// Checked leaves never contain policy loops or substitute engine behavior.
/// Inputs and outputs name members of Hp2PlatformViewportValue. Unmentioned
/// inputs are zero; unmentioned outputs are ignored. Store output only on success.
/// cbindgen:prefix-with-name
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Hp2PlatformViewportLeaf {
    /// Save C = GetOuterUSDLClient() in this invocation's native frame.
    BindClient,
    /// Output.object = this->SdlWindow (live, including null).
    Window,
    /// Output.integer = this->RenDev != NULL.
    HasRenderDevice,
    /// Output.integer = this->Actor != NULL.
    HasActor,
    /// Output.integer = this->Input != NULL.
    HasInput,
    /// Output.object = GetOuterUSDLClient()->Engine; do not use saved C.
    Engine,
    /// RenDev->Exit(), reading RenDev at this call, not at HasRenderDevice.
    RenderExit,
    /// delete RenDev, reading it AFTER Exit or failure logging can replace it.
    RenderDelete,
    /// RenDev = NULL.
    RenderClear,
    /// RenDev->ConditionalShutdownAfterError(), not bare ShutdownAfterError.
    RenderShutdownAfterError,
    /// SdlWindow = NULL.
    WindowClear,
    /// Write-only: SystemCursors[input.cursor.slot] = input.cursor.object. No
    /// SDL call; stores the pointer Rust already created or cleared.
    CursorStore,
    /// Input.integer is slot; `output.object = SystemCursors[slot]`.
    CursorAt,
    /// Input.integer is slot; `SystemCursors[slot] = NULL`.
    CursorClear,
    /// Caps |= CC_RGB565; no other cap changes.
    AddRgb565Cap,
    /// Original NAME_Init compiled/linked SDL version debugf; input.version
    /// carries both triples (Rust computes/reads them; SDL_GetVersion and
    /// the pinned compiled-against constants are no longer native).
    LogVersion,
    /// Super::Destroy().
    SuperDestroy,
    /// Super::ShutdownAfterError().
    SuperShutdownAfterError,
    /// RenDev->Lock with original invocation's FPlanes/flags/hit pointers.
    RenderLock,
    /// CurrentTime = appSeconds(), preserving the native FTime assignment.
    StampCurrentTime,
    /// FrameCount++, live value.
    IncrementFrameCount,
    /// RenDev->Unlock(input.integer), retaining exact UBOOL value.
    RenderUnlock,
    /// LastUpdateTime = CurrentTime, native FTime assignment after Unlock.
    CopyLastUpdateTime,
    /// input.draw.engine is saved ClientEngine; Draw(this,input.draw.blit),
    /// not a fresh C->Engine read.
    EngineDraw,
    /// Exact native expression:
    /// RenDev->SetRes(SizeX,SizeY,ColorBytes,IsFullscreen()).
    /// Preserve compiler/platform argument evaluation and virtual IsFullscreen
    /// redispatch via an independent frame; catch override failures below Rust.
    /// Ignore the native result. Rust owns the surrounding presence condition.
    RenderSetRes,
    /// Write-only: SdlWindow = input.object. No SDL call; stores the pointer
    /// Rust already created (possibly null on failure).
    WindowStore,
    /// Original appErrorf("SDL_CreateWindow failed: %s", ANSI_TO_TCHAR(
    /// input.object)). input.object is SDL_GetError()'s NUL-terminated
    /// buffer, read by Rust (SDL_GetError is no longer native); only the
    /// appErrorf/ANSI_TO_TCHAR engine-string reporting stays native.
    WindowCreateError,
    /// ParseParam(appCmdLine(),TEXT("nohard")); output.integer.
    NoHardware,
    /// Original appErrorf("No render device could be initialized (see the
    /// WgpuDrv messages above for the failing reason)").
    NoRenderDeviceError,
    /// Native this->TryRenderDevice with input.render; candidate selects the
    /// original ClassName or the exact ini string. Preserves the native call's
    /// unwind label (now emitted by hp2-ffi's `native_guard::guarded` around
    /// this reentry's own action, not a C++ method guard).
    InvokeTryRenderDevice,
    /// Exact OpenWindow expression: this->TryRenderDevice(game ini,SizeX,
    /// SizeY,ColorBytes,IsFullscreen()). Keep native argument evaluation and
    /// virtual IsFullscreen reentry; Rust owns the nohard/presence conditions.
    InvokeOpenRenderDevice,
    /// Native this->ResizeViewport(input.resize...), output.integer is UBOOL.
    InvokeResize,
    /// Native this->UpdateMouseGrabState(input.integer); the unwind label is
    /// hp2-ffi's `native_guard::guarded`, not a C++ method guard.
    InvokeMouseGrab,
    /// Native this->ReleaseAllInput(); the unwind label is hp2-ffi's
    /// `native_guard::guarded`, not a C++ method guard.
    InvokeReleaseAll,
    /// Native this->CauseInputEvent(input.cause...), output.integer is UBOOL.
    InvokeCauseInput,
    /// Native this->ToggleFullscreen(); the unwind label is hp2-ffi's
    /// `native_guard::guarded`, not a C++ method guard.
    InvokeToggleFullscreen,
    /// Native this->EndFullscreen(); the unwind label is hp2-ffi's
    /// `native_guard::guarded`, not a C++ method guard.
    InvokeEndFullscreen,
    /// Native this->IsFullscreen(), retaining virtual dispatch; output.integer.
    InvokeIsFullscreen,
    /// saved C->Engine->Key(this,input.integer), live Engine, no new null gate.
    EngineKey,
    /// saved C->Engine->MousePosition(this,input.mouse...), no new null gate.
    EngineMousePosition,
    /// GetOuterUSDLClient()->Engine->InputEvent(this,input.cause...), live Engine
    /// after CauseInputEvent's checks; output.integer is exact native UBOOL.
    EngineInputEvent,
    /// Input->KeyDown(input.integer), live Input; output.integer. No new gate.
    KeyDown,
    /// `ConstructObject<UFont>(UFont::StaticClass(),GetOuter())`; output.object.
    ConstructFont,
    /// input.object is saved Font; Font->FontName = original FontName argument.
    SetFontName,
    /// input.object is saved Font; Font->FontHeight = original Height argument.
    SetFontHeight,
    /// input.object is saved Font; Font->NativeFont = NULL.
    ClearNativeFont,
    /// ParseCommand(&frame.Cmd, typed input.command's exact text), output.integer.
    /// Keep the possibly advanced Cmd pointer for every later parse/SuperExec.
    ParseCommand,
    /// Ar.Logf using input.log's original format and live native fields/global
    /// config (including its null ternary). Color bits use ColorBytes * 8.
    LogCommand,
    /// Super::Exec(frame.Cmd,frame.Ar), output.integer is original UBOOL.
    SuperExec,
    /// appStricmp(original ClassName, input.candidate ini text); output.integer
    /// is comparison result. Called once only for the applicable fallback.
    CompareRenderClass,
    /// StaticLoadClass(URenderDevice::StaticClass(),NULL,candidate,NULL,
    /// LOAD_NoFail,NULL); output.object. Native class pointer stays opaque.
    LoadRenderClass,
    /// `RenDev = ConstructObject<URenderDevice>((UClass*)input.object,this)`.
    ConstructRenderDevice,
    /// RenDev->Init(this,input.render.x,y,color,fullscreen), live RenDev;
    /// output.integer is exact UBOOL, not RenDev presence.
    RenderInit,
    /// Output.integer = GIsRunning (read only after successful Init).
    IsRunning,
    /// Actor->GetLevel()->DetailChange(RenDev->HighDetailActors), live fields.
    DetailChange,
    /// debugf(NAME_Log,"Render device %s failed to initialize",candidate).
    LogRenderFailure,
    /// GRenderDevice = RenDev, live pointer, even when null.
    PublishRenderDevice,
    /// Within TitleUtf8 scope: TextToUtf8(original Title,actual TArray Utf8),
    /// retaining its exact AddZeroed/appToUtf8InPlace behavior.
    ConvertTitle,
    /// output.bytes = {&Utf8(0),strlen(&Utf8(0))}, valid throughout TitleUtf8.
    TitleBytes,
}

/// cbindgen:prefix-with-name
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Hp2PlatformViewportCandidate {
    Primary,
    Windowed,
    Game,
}
/// Exact ParseCommand text, in source order.
/// cbindgen:prefix-with-name
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Hp2PlatformViewportCommand {
    GetRes,
    GetCurrentRes,
    GetCurrentColorDepth,
    GetCurrentBitDepth,
    ToggleFullscreen,
    DumpCapturedMouse,
    GetSystemIni,
    GetUserIni,
    RelaunchSupport,
}
/// cbindgen:prefix-with-name
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Hp2PlatformViewportLog {
    Resolution,
    ColorDepth,
    BitDepth,
    Mouse,
    SystemIni,
    UserIni,
}

/// Native scope callback constructs its actual typed local, then invokes the
/// matching Rust phase synchronously with a service table pointing at that
/// scope's native frame. It returns the nested status unchanged. Destruction
/// occurs on scope exit, never before the nested call. TitleUtf8 owns
/// `TArray<ANSICHAR>` from before conversion until after SDL title. Native
/// exceptions/signals must be contained at EVERY native callback and stored
/// in the original invocation; rethrow only after the Rust caller exits.
/// cbindgen:prefix-with-name
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Hp2PlatformViewportPhase {
    TitleUtf8,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Hp2PlatformViewportCursor {
    pub slot: i32,
    pub object: *mut c_void,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Hp2PlatformViewportVersion {
    pub compiled_major: i32,
    pub compiled_minor: i32,
    pub compiled_patch: i32,
    pub linked_major: i32,
    pub linked_minor: i32,
    pub linked_patch: i32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Hp2PlatformViewportOpen {
    pub temporary: i32,
    pub x: i32,
    pub y: i32,
    pub open_x: i32,
    pub open_y: i32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Hp2PlatformViewportResize {
    pub flags: u32,
    pub x: i32,
    pub y: i32,
    pub color: i32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Hp2PlatformViewportRender {
    pub candidate: Hp2PlatformViewportCandidate,
    pub x: i32,
    pub y: i32,
    pub color: i32,
    pub fullscreen: i32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Hp2PlatformViewportCause {
    pub key: i32,
    pub action: i32,
    pub delta: f32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Hp2PlatformViewportMouse {
    pub buttons: u32,
    pub x: f32,
    pub y: f32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Hp2PlatformViewportCapture {
    pub capture: i32,
    pub focus_only: i32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Hp2PlatformViewportDraw {
    pub engine: *mut c_void,
    pub blit: i32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Hp2PlatformViewportBytes {
    pub data: *const u8,
    pub len: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union Hp2PlatformViewportValue {
    pub integer: i32,
    pub object: *mut c_void,
    pub cursor: Hp2PlatformViewportCursor,
    pub version: Hp2PlatformViewportVersion,
    pub open: Hp2PlatformViewportOpen,
    pub resize: Hp2PlatformViewportResize,
    pub render: Hp2PlatformViewportRender,
    pub cause: Hp2PlatformViewportCause,
    pub mouse: Hp2PlatformViewportMouse,
    pub capture: Hp2PlatformViewportCapture,
    pub draw: Hp2PlatformViewportDraw,
    pub bytes: Hp2PlatformViewportBytes,
    pub candidate: Hp2PlatformViewportCandidate,
    pub command: Hp2PlatformViewportCommand,
    pub log: Hp2PlatformViewportLog,
}
impl Default for Hp2PlatformViewportValue {
    fn default() -> Self {
        Self { integer: 0 }
    }
}

/// All callbacks return zero or the exact first native failure status. No
/// exception may unwind through Rust. Scalar callbacks do one live access;
/// scope/call pointers and input/output storage must not be retained. Copy the
/// table before invoking Rust; callback reentry must not reuse invocation frames.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Hp2PlatformViewportServices {
    pub context: *mut c_void,
    pub call: unsafe extern "C" fn(
        *mut c_void,
        Hp2PlatformViewportLeaf,
        *const Hp2PlatformViewportValue,
        *mut Hp2PlatformViewportValue,
    ) -> i32,
    pub read_integer: unsafe extern "C" fn(*mut c_void, Hp2PlatformViewportField, *mut i32) -> i32,
    pub write_integer: unsafe extern "C" fn(*mut c_void, Hp2PlatformViewportField, i32) -> i32,
    pub read_float: unsafe extern "C" fn(*mut c_void, Hp2PlatformViewportField, *mut f32) -> i32,
    pub write_float: unsafe extern "C" fn(*mut c_void, Hp2PlatformViewportField, f32) -> i32,
    pub scope: unsafe extern "C" fn(*mut c_void, Hp2PlatformViewportPhase) -> i32,
}

/// Each action's unwind label is emitted by hp2-ffi's `native_guard::guarded`
/// around the matching export, replacing the native shell's original C++
/// method guard. Constructor follows unchanged native member initialization.
/// Native no-ops and speech stay native.
/// Inputs: Resize.resize, Open.open, TryRenderDevice.render, CauseInput.cause,
/// SetMouseCapture.capture; Unlock/Repaint/UpdateInput/UpdateMouseGrab.integer.
/// All other original arguments stay in the native invocation frame.
/// Outputs: Lock/Resize/CauseInput/Exec/IsFullscreen.integer; CreateNativeFont/
/// GetWindow.object; GetMouseState.mouse; GetViewportButtonFlags.integer (bits).
/// Other actions return integer zero. Clip and ParentWindow are intentionally
/// unused like the original; legacy ParentWindow widening has no side effect.
/// cbindgen:prefix-with-name
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Hp2PlatformViewportAction {
    Constructor,
    Destroy,
    ShutdownAfterError,
    Lock,
    Resize,
    Unlock,
    Repaint,
    SetModeCursor,
    UpdateWindowFrame,
    Open,
    UpdateInput,
    SetMouseCapture,
    CreateNativeFont,
    CauseInput,
    UpdateMouseGrab,
    ReleaseAllInput,
    Exec,
    TryRenderDevice,
    IsFullscreen,
    ToggleFullscreen,
    EndFullscreen,
    SetTitleBar,
    GetWindow,
    GetMouseState,
    GetViewportButtonFlags,
}

fn checked(status: i32) -> Result<(), i32> {
    if status == 0 { Ok(()) } else { Err(status) }
}
impl Hp2PlatformViewportServices {
    fn invoke(
        &self,
        leaf: Hp2PlatformViewportLeaf,
        input: Hp2PlatformViewportValue,
    ) -> Result<Hp2PlatformViewportValue, i32> {
        let mut output = Hp2PlatformViewportValue::default();
        checked(unsafe { (self.call)(self.context, leaf, &input, &mut output) })?;
        Ok(output)
    }
    fn simple(&self, leaf: Hp2PlatformViewportLeaf) -> Result<(), i32> {
        self.invoke(leaf, Hp2PlatformViewportValue::default())?;
        Ok(())
    }
    fn int_leaf(&self, leaf: Hp2PlatformViewportLeaf) -> Result<i32, i32> {
        Ok(unsafe {
            self.invoke(leaf, Hp2PlatformViewportValue::default())?
                .integer
        })
    }
    fn object(&self, leaf: Hp2PlatformViewportLeaf) -> Result<*mut c_void, i32> {
        Ok(unsafe {
            self.invoke(leaf, Hp2PlatformViewportValue::default())?
                .object
        })
    }
    fn int_call(&self, leaf: Hp2PlatformViewportLeaf, integer: i32) -> Result<(), i32> {
        self.invoke(leaf, Hp2PlatformViewportValue { integer })?;
        Ok(())
    }
    fn read(&self, field: Hp2PlatformViewportField) -> Result<i32, i32> {
        let mut value = 0;
        checked(unsafe { (self.read_integer)(self.context, field, &mut value) })?;
        Ok(value)
    }
    fn write(&self, field: Hp2PlatformViewportField, value: i32) -> Result<(), i32> {
        checked(unsafe { (self.write_integer)(self.context, field, value) })
    }
    fn real(&self, field: Hp2PlatformViewportField) -> Result<f32, i32> {
        let mut value = 0.0;
        checked(unsafe { (self.read_float)(self.context, field, &mut value) })?;
        Ok(value)
    }
    fn write_real(&self, field: Hp2PlatformViewportField, value: f32) -> Result<(), i32> {
        checked(unsafe { (self.write_float)(self.context, field, value) })
    }
    fn scope(&self, phase: Hp2PlatformViewportPhase) -> Result<(), i32> {
        checked(unsafe { (self.scope)(self.context, phase) })
    }
}


/// Shared SDL viewport native-font construction and non-null initialization gate.
pub fn create_native_font_with<E>(
    create: impl FnOnce() -> Result<*mut c_void, E>,
    initialize: impl FnOnce(*mut c_void) -> Result<(), E>,
) -> Result<*mut c_void, E> {
    let font = create()?;
    if !font.is_null() { initialize(font)?; }
    Ok(font)
}

#[cfg(test)]
mod viewport_capture_contracts;
