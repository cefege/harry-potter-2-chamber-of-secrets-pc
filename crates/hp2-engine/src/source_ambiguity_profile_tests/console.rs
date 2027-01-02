//! Original frozen HGame.HPConsole.KeyEvent control-flow witnesses.
use std::{
    cell::{Cell, RefCell},
    ptr,
};

use hp2_abi::engine::generated::{UConsole, UFunction, UObject, UViewport};
use hp2_core::{
    ScriptPreCallDecision,
    core_access::{CompiledCallPhase, CoreAccess, RuntimeResult, VmObservation},
};

use super::{Fixture, take_logs};

thread_local! {
    static TARGET: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static ENTRIES: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
    static CALLBACKS: Cell<[*mut UFunction; 4]> = const { Cell::new([ptr::null_mut(); 4]) };
    static EVENTS: RefCell<Vec<(usize, usize, Vec<u8>)>> = const { RefCell::new(Vec::new()) };
}

fn observe(_: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    let (function, backend) = match event {
        VmObservation::FunctionEnter { function, .. } => (function, 0),
        VmObservation::CompiledCall { phase: CompiledCallPhase::FunctionEnter, function, .. } => {
            (function, 1)
        }
        _ => return Ok(()),
    };
    if function == TARGET.get() {
        let mut counts = ENTRIES.get();
        counts[backend] += 1;
        ENTRIES.set(counts);
    }
    Ok(())
}

unsafe fn capture(
    _: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    params: *const u8,
    size: usize,
) -> RuntimeResult<ScriptPreCallDecision> {
    let index = CALLBACKS
        .get()
        .iter()
        .position(|candidate| *candidate == function)
        .expect("known downstream callback");
    let bytes = if size == 0 {
        Vec::new()
    } else {
        // SAFETY: the pre-observer borrows the canonical parameter prefix for this callback.
        unsafe { std::slice::from_raw_parts(params, size).to_vec() }
    };
    EVENTS.with(|events| events.borrow_mut().push((index, object as usize, bytes)));
    Ok(ScriptPreCallDecision::Consume)
}

// Parameters are the reflected Key, Action, Delta and packed bool return, not a Rust ABI struct.
unsafe fn key(
    f: &Fixture,
    console: *mut UObject,
    function: *mut UFunction,
    key: u8,
    action: u8,
    delta: f32,
) -> (bool, Vec<(usize, usize, Vec<u8>)>) {
    let mut args = [0u64; 2];
    let p = args.as_mut_ptr().cast::<u8>();
    let key_offset = unsafe { f.parameter_offset(function, "Key", "ByteProperty") };
    let action_offset = unsafe { f.parameter_offset(function, "Action", "ByteProperty") };
    let delta_offset = unsafe { f.parameter_offset(function, "Delta", "FloatProperty") };
    let result_offset = unsafe { f.parameter_offset(function, "ReturnValue", "BoolProperty") };
    assert_eq!((key_offset, action_offset, delta_offset, result_offset), (0, 1, 4, 8));
    unsafe {
        p.add(key_offset).write(key);
        p.add(action_offset).write(action);
        p.add(delta_offset).cast::<f32>().write_unaligned(delta);
        p.add(result_offset).cast::<u32>().write_unaligned(1);
    }
    ENTRIES.set([0, 0]);
    EVENTS.with(|events| events.borrow_mut().clear());
    take_logs();
    // SAFETY: receiver, function and aligned parameter storage belong to this live owner.
    unsafe { f.access().execute_event(console, function, p.cast(), ptr::null_mut()) }
        .expect("original KeyEvent execution");
    assert_eq!(ENTRIES.get(), [1, 0], "target must enter the original VM exactly once");
    assert_eq!(unsafe { p.add(key_offset).read() }, key);
    assert_eq!(unsafe { p.add(action_offset).read() }, action);
    assert_eq!(unsafe { p.add(delta_offset).cast::<f32>().read_unaligned() }.to_bits(), delta.to_bits());
    let result = unsafe { p.add(result_offset).cast::<u32>().read_unaligned() } & 1 != 0;
    (result, EVENTS.with(|events| std::mem::take(&mut *events.borrow_mut())))
}

#[test]
#[ignore = "requires authenticated frozen retail packages and private artifacts"]
fn retail_console_keyevent_original_cfg() {
    let f = Fixture::new("console");
    let a = f.access();
    // SAFETY: fixture constructs indexed objects and owns the real begun-play level.
    unsafe {
        let console = f.make("HGame.HPConsole");
        let harry = f.make("HGame.harry");
        let camera = f.make("HGame.BaseCam");
        let book = f.make("HGame.FEBook");
        let client = a
            .construct_object(
                a.native_class("SDLDrv.SDLClient").unwrap(),
                a.transient_package(),
                0,
                0,
                ptr::null_mut(),
            )
            .unwrap();
        let viewport = a
            .construct_object(a.native_class("SDLDrv.SDLViewport").unwrap(), client, 0, 0, ptr::null_mut())
            .unwrap()
            .cast::<UViewport>();
        (*viewport).actor = harry.cast();
        (*viewport).console = console.cast();
        (*console.cast::<UConsole>()).viewport = viewport.cast();
        f.write(harry, "Cam", "ObjectProperty", camera);
        f.write(console, "menuBook", "ObjectProperty", book);
        let target = f.function("HGame.HPConsole.KeyEvent");
        let callbacks = [
            f.function("HGame.harry.KeyDownEvent"),
            f.function("HGame.FEBook.EscFromConsole"),
            f.function("HGame.HPConsole.WarpHarryToCameraLocation"),
            f.function("HGame.BaseCam.SetCameraMode"),
        ];
        TARGET.set(target);
        CALLBACKS.set(callbacks);
        let guard =
            a.install_script_pre_observer("source-cfg-console-downstream", &callbacks, capture).unwrap();
        a.set_vm_observer(Some(observe));
        let down = |key_code, action, delta| key(&f, console, target, key_code, action, delta);

        // HGame export 9389, body SHA 67d59b2208a884607e1c366760206c8e6261cbcf930d0db7da6b2fe933cd6d5b:
        // memory 875 -> 888 sequential Case is a real fallthrough, not a second match.
        f.set_flag(console, "bDownKeyDown", true);
        f.set_flag(console, "bShiftDown", true);
        assert_eq!(down(105, 3, 0.0), (false, vec![]));
        assert!(!f.flag(console, "bDownKeyDown") && !f.flag(console, "bShiftDown"));
        f.set_flag(console, "bLeftKeyDown", true);
        f.set_flag(console, "bShiftDown", true);
        assert_eq!(down(37, 3, 0.0), (false, vec![]));
        assert!(!f.flag(console, "bLeftKeyDown") && f.flag(console, "bShiftDown"));

        // Outer case 910 axis exits at 1000 -> 1717; it cannot enter press case 1003.
        f.set_flag(console, "bVendorBar", true);
        f.write(console, "MouseScale", "FloatProperty", 2.5f32);
        f.write(console, "MouseX", "FloatProperty", 11.0f32);
        f.write(console, "MouseY", "FloatProperty", 17.0f32);
        assert_eq!(down(228, 4, 2.0), (false, vec![]));
        assert_eq!(f.read::<f32>(console, "MouseX", "FloatProperty"), 16.0);
        assert_eq!(f.read::<f32>(console, "MouseY", "FloatProperty"), 17.0);
        assert_eq!(down(229, 4, 2.0), (false, vec![]));
        assert_eq!(f.read::<f32>(console, "MouseX", "FloatProperty"), 16.0);
        assert_eq!(f.read::<f32>(console, "MouseY", "FloatProperty"), 12.0);
        assert_eq!(down(37, 4, 2.0), (false, vec![]));
        assert!(!f.flag(console, "bLeftKeyDown"));
        f.set_flag(console, "bVendorBar", false);
        assert_eq!(down(228, 4, 2.0), (false, vec![]));
        assert_eq!(f.read::<f32>(console, "MouseX", "FloatProperty"), 16.0);

        // KeyDownEvent precedes the press switch and receives the original integer key.
        let (result, events) = down(37, 1, 0.0);
        assert!(!result && f.flag(console, "bLeftKeyDown"));
        assert_eq!(events.len(), 1);
        assert_eq!((events[0].0, events[0].1), (0, harry as usize));
        let offset = f.parameter_offset(callbacks[0], "Key", "IntProperty");
        assert_eq!(i32::from_ne_bytes(events[0].2[offset..offset + 4].try_into().unwrap()), 37);
        let (result, events) = down(27, 1, 0.0);
        assert!(result);
        assert_eq!(
            events.iter().map(|e| (e.0, e.1)).collect::<Vec<_>>(),
            vec![(0, harry as usize), (1, book as usize)]
        );
        f.write(console, "ConsoleKey", "ByteProperty", 32u8);
        f.set_flag(console, "bLocked", true);
        f.set_flag(console, "bSpacePressed", false);
        let (result, events) = down(32, 1, 0.0);
        assert!(result && !f.flag(console, "bSpacePressed"));
        assert_eq!(events.iter().map(|e| e.0).collect::<Vec<_>>(), vec![0]);
        f.write(console, "ConsoleKey", "ByteProperty", 192u8);
        let (result, events) = down(32, 1, 0.0);
        assert!(!result && f.flag(console, "bSpacePressed"));
        assert_eq!(events.iter().map(|e| e.0).collect::<Vec<_>>(), vec![0]);

        // Camera's byte 9 is context-wrapped at memory 87/119 and 159/191.
        // Distinguish non-null 9 from the VM's skipped-null-context default, not literal 9 alone.
        f.set_flag(console, "bDebugMode", true);
        f.write(camera, "CameraMode", "ByteProperty", 0u8);
        let (result, events) = down(46, 3, 0.0);
        assert!(!result);
        assert_eq!(events.iter().map(|e| (e.0, e.1)).collect::<Vec<_>>(), vec![(3, camera as usize)]);
        let mode = f.parameter_offset(callbacks[3], "eMode", "ByteProperty");
        assert_eq!(events[0].2[mode], 9);
        f.write(camera, "CameraMode", "ByteProperty", 9u8);
        f.write(camera, "LastCamMode", "ByteProperty", 4u8);
        let (result, events) = down(46, 3, 0.0);
        assert!(!result);
        assert_eq!(
            events.iter().map(|e| (e.0, e.1)).collect::<Vec<_>>(),
            vec![(2, console as usize), (3, camera as usize)]
        );
        assert_eq!(events[1].2[mode], 4);
        f.write(harry, "Cam", "ObjectProperty", ptr::null_mut::<UObject>());
        let (result, events) = down(46, 3, 0.0);
        assert!(!result);
        assert_eq!(events.iter().map(|e| (e.0, e.1)).collect::<Vec<_>>(), vec![(2, console as usize)]);

        a.set_vm_observer(None);
        drop(guard);
        TARGET.set(ptr::null_mut());
        CALLBACKS.set([ptr::null_mut(); 4]);
    }
}
