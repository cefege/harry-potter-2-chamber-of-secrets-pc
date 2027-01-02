//! Actual frozen Core commandlets through reference and production call owners.
use hp2_abi::engine::generated::{TArrayRaw, UFunction, UObject};
use hp2_core::{
    core_access::{
        CompiledCallPhase, CoreAccess, CoreOptions, CoreProcessMode, RuntimeError, RuntimeResult,
        VmObservation,
    },
    name_owner::FindName,
    sha256::{self, Sha256Context},
};
use std::{
    cell::{Cell, RefCell},
    fs,
    path::PathBuf,
    ptr,
};

thread_local! {
    static OUTPUT: RefCell<Vec<(i32, Vec<u32>)>> = const { RefCell::new(Vec::new()) };
    static RECEIVER: Cell<*mut UObject> = const { Cell::new(ptr::null_mut()) };
    static MUTATE: Cell<bool> = const { Cell::new(false) };
    static FAIL_AT: Cell<usize> = const { Cell::new(0) };
    static TARGET: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static COUNTS: Cell<[u32; 2]> = const { Cell::new([0; 2]) };
}
fn output(_: CoreAccess<'_>, category: i32, text: &[u32]) -> RuntimeResult<()> {
    let count = OUTPUT.with(|output| {
        let mut output = output.borrow_mut();
        output.push((category, text.to_vec()));
        output.len()
    });
    if count == 1 && MUTATE.get() {
        // SAFETY: the active fixture owns a live HelloWorldCommandlet receiver.
        unsafe {
            RECEIVER.get().cast::<u8>().add(656).cast::<i32>().write_unaligned(-42);
        }
    }
    if count == FAIL_AT.get() {
        return Err(RuntimeError::new("fixture output failure"));
    }
    Ok(())
}
fn observe(_: CoreAccess<'_>, event: VmObservation) -> RuntimeResult<()> {
    let index = match event {
        VmObservation::FunctionEnter { function, .. } if function == TARGET.get() => Some(0),
        VmObservation::CompiledCall { phase: CompiledCallPhase::FunctionEnter, function, .. }
            if function == TARGET.get() =>
        {
            Some(1)
        }
        _ => None,
    };
    if let Some(index) = index {
        let mut counts = COUNTS.get();
        counts[index] += 1;
        COUNTS.set(counts);
    }
    Ok(())
}
fn wide(text: &str) -> Vec<u32> {
    text.chars().map(u32::from).chain([0]).collect()
}
fn stage(label: &str, compiled: bool) -> PathBuf {
    let data = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit frozen retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifacts"))
        .join(format!("commandlet-{label}-{compiled}-{}", std::process::id()));
    assert!(!root.exists(), "fresh fixture root");
    fs::create_dir_all(root.join("System")).unwrap();
    for entry in fs::read_dir(data.join("System")).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            fs::copy(entry.path(), root.join("System").join(entry.file_name())).unwrap();
        }
    }
    let bytes = fs::read(root.join("System/Core.u")).unwrap();
    let mut context = std::mem::MaybeUninit::<Sha256Context>::uninit();
    let mut digest = [0u8; 32];
    unsafe {
        sha256::init(context.as_mut_ptr());
        sha256::update(context.as_mut_ptr(), bytes.as_ptr(), bytes.len() as u32);
        sha256::final_digest(digest.as_mut_ptr(), context.as_mut_ptr());
    }
    assert_eq!(
        digest.iter().map(|b| format!("{b:02x}")).collect::<String>(),
        "c480e9a6d7afb8f300c581e79459e28d8611685b8327848898246b056d333d9b"
    );
    root
}
#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    output: Vec<(i32, Vec<u32>)>,
    result: i32,
    property: i32,
    failed: bool,
}
unsafe fn run(
    label: &str,
    compiled: bool,
    class_name: &str,
    function_name: &str,
    params: &str,
    int_value: i32,
    string_value: &str,
    mutate: bool,
    fail_at: usize,
) -> Outcome {
    let root = stage(label, compiled);
    let options = CoreOptions {
        content_profile: None,
        data_root: root.clone(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output,
        log_file: None,
    };
    let owner = if compiled {
        crate::EngineOwner::new(options)
    } else {
        unsafe { crate::EngineOwner::new_for_script_reference(options) }
    }
    .unwrap();
    let access = owner.access();
    access.set_process_mode(CoreProcessMode {
        is_client: true,
        is_scriptable: true,
        ..CoreProcessMode::default()
    });
    let class = unsafe {
        access
            .static_load_class(
                access.native_class("Commandlet").unwrap(),
                ptr::null_mut(),
                &wide(class_name),
                1,
            )
            .unwrap()
    };
    assert!(!class.is_null());
    let receiver =
        unsafe { access.construct_object(class, access.transient_package(), 0, 0, ptr::null_mut()).unwrap() };
    let function = unsafe {
        access
            .find_object_function_by_name(
                receiver,
                access.intern_str(function_name, FindName::Find).unwrap(),
                false,
            )
            .unwrap()
    };
    assert!(!function.is_null());
    if class_name == "Core.HelloWorldCommandlet" {
        unsafe {
            receiver.cast::<u8>().add(656).cast::<i32>().write_unaligned(int_value);
            access.assign_fstring(receiver.cast::<u8>().add(660).cast(), &wide(string_value)).unwrap();
        }
    }
    #[repr(C)]
    struct Args {
        text: TArrayRaw,
        result: i32,
    }
    let mut args = Args { text: TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 }, result: 0x12345678 };
    unsafe {
        access.assign_fstring(&raw mut args.text, &wide(params)).unwrap();
    }
    OUTPUT.with(|output| output.borrow_mut().clear());
    RECEIVER.set(receiver);
    MUTATE.set(mutate);
    FAIL_AT.set(fail_at);
    TARGET.set(function);
    COUNTS.set([0; 2]);
    access.set_vm_observer(Some(observe));
    let failed = if function_name == "TestFunction" {
        unsafe { access.execute_event(receiver, function, (&raw mut args.result).cast(), ptr::null_mut()) }
            .is_err()
    } else {
        unsafe { access.execute_event(receiver, function, (&raw mut args).cast(), ptr::null_mut()) }.is_err()
    };
    access.set_vm_observer(None);
    assert_eq!(COUNTS.get(), if compiled { [0, 1] } else { [1, 0] }, "actual body owner for {label}");
    let result = args.result;
    let property = if class_name == "Core.HelloWorldCommandlet" {
        unsafe { receiver.cast::<u8>().add(656).cast::<i32>().read_unaligned() }
    } else {
        0
    };
    unsafe {
        access.destroy_owned_fstring(&raw mut args.text).unwrap();
    }
    let output = OUTPUT.with(|output| output.borrow().clone());
    RECEIVER.set(ptr::null_mut());
    FAIL_AT.set(0);
    MUTATE.set(false);
    owner.shutdown().unwrap();
    Outcome { output, result, property, failed }
}
#[test]
#[ignore = "requires frozen retail Core.u and private artifacts"]
fn retail_commandlets_match_reference() {
    for (label, class, function, params, integer, string, mutate, failure) in [
        ("hello-empty", "Core.HelloWorldCommandlet", "Main", "", 0, "", false, 0),
        ("hello-full", "Core.HelloWorldCommandlet", "Main", "unicode λ", -17, "spell Ω", false, 0),
        ("hello-reentry", "Core.HelloWorldCommandlet", "Main", "x", 0, "y", true, 0),
        ("hello-error", "Core.HelloWorldCommandlet", "Main", "x", 1, "y", false, 2),
        ("simple", "Core.SimpleCommandlet", "Main", "unused", 0, "", false, 0),
        ("simple-error", "Core.SimpleCommandlet", "Main", "", 0, "", false, 4),
        ("test", "Core.SimpleCommandlet", "TestFunction", "", 0, "", false, 0),
    ] {
        let reference =
            unsafe { run(label, false, class, function, params, integer, string, mutate, failure) };
        let native = unsafe { run(label, true, class, function, params, integer, string, mutate, failure) };
        assert_eq!(native, reference, "retail VM versus compiled {label}");
        if function == "TestFunction" {
            assert_eq!(reference.result, 666);
        }
        if failure != 0 {
            assert!(reference.failed);
        }
    }
}
