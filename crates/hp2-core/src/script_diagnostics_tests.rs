//! Real VM and frame-free diagnostic equivalence; no retail body is accepted here.
use crate::core_access::{CoreAccess, CoreOptions, CoreOwner, CoreProcessMode, RuntimeResult};
use crate::name_owner::FindName;
use hp2_abi::engine::generated::{self, TArrayRaw, UFunction, UStruct};
use std::{cell::RefCell, path::PathBuf, ptr};

thread_local! { static OUTPUT: RefCell<Vec<(i32, Vec<u32>)>> = const { RefCell::new(Vec::new()) }; }
fn output(_: CoreAccess<'_>, category: i32, text: &[u32]) -> RuntimeResult<()> {
    OUTPUT.with(|output| output.borrow_mut().push((category, text.to_vec())));
    Ok(())
}
fn take_output() -> Vec<(i32, Vec<u32>)> {
    OUTPUT.with(|output| std::mem::take(&mut *output.borrow_mut()))
}
fn text(value: &str) -> Vec<u32> {
    value.chars().map(u32::from).collect()
}

struct Detach<'a>(CoreAccess<'a>, *mut UFunction);
impl Drop for Detach<'_> {
    fn drop(&mut self) {
        // SAFETY: function remains rooted and its script points into the fixture's live Vec.
        unsafe {
            (*self.1.cast::<UStruct>()).script = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
        }
        self.0.remove_root(self.1.cast());
    }
}

fn run(strict: bool) {
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("isolated artifacts"));
    // SAFETY: constructed diagnostic bytecode and native metadata are trusted fixtures.
    let owner = unsafe {
        CoreOwner::new_for_script_fixtures(
            CoreOptions {
                content_profile: None,
                data_root: root.clone(),
                system_ini: root.join("diagnostic-system.ini"),
                user_ini: root.join("diagnostic-user.ini"),
                command_line: if strict { text("-STRICT") } else { Vec::new() },
                output,
                log_file: None,
            },
            &[],
            None,
        )
    }
    .unwrap();
    let access = owner.access();
    access.set_process_mode(CoreProcessMode {
        is_client: true,
        is_scriptable: true,
        ..CoreProcessMode::default()
    });
    let class = access.native_class("Package").unwrap();
    // SAFETY: classes and outer objects are canonical records owned by this runtime.
    let object =
        unsafe { access.construct_object(class, access.transient_package(), 0, 0x4000, ptr::null_mut()) }
            .unwrap();
    let function = unsafe {
        access.construct_object(
            access.native_class("Function").unwrap(),
            class.cast(),
            access.intern_str("DiagnosticProbe", FindName::Add).unwrap(),
            0x4000,
            ptr::null_mut(),
        )
    }
    .unwrap()
    .cast::<UFunction>();
    // The warning occurs immediately after EX_NoObject, before the skip operands.
    let mut code = vec![
        generated::EX_ClassContext as u8,
        generated::EX_NoObject as u8,
        1,
        0,
        4,
        0x26,
        crate::expression_archive::token::RETURN,
        generated::EX_Nothing as u8,
    ];
    unsafe {
        access.add_root(function.cast());
        (*function).function_flags = 2;
        (*function).parms_size = 0;
        (*function).return_value_offset = u16::MAX;
        (*function.cast::<UStruct>()).properties_size = 0;
        (*function.cast::<UStruct>()).properties_align = 4;
        (*function.cast::<UStruct>()).script =
            TArrayRaw { data: code.as_mut_ptr().cast(), num: code.len() as i32, max: code.len() as i32 };
    }
    let detach = Detach(access, function);
    take_output();
    // SAFETY: event owns the real VM frame; receiver, function and script remain live.
    let vm = unsafe { access.execute_event(object, function, ptr::null_mut(), ptr::null_mut()) };
    let vm_output = take_output();
    let message = text("Accessed null class context");
    let native = unsafe { access.log_script(object, function.cast(), 2, "Log", &message) };
    let native_output = take_output();
    if strict {
        assert_eq!(vm.unwrap_err().diagnostic(), native.unwrap_err().diagnostic());
        assert!(vm_output.is_empty() && native_output.is_empty());
    } else {
        vm.unwrap();
        native.unwrap();
        assert_eq!(vm_output, native_output);
        assert_eq!(native_output.len(), 1);
        assert!(native_output[0].1.ends_with(&text(":0002) Accessed null class context")));
    }
    let critical =
        unsafe { access.log_script(object, function.cast(), 0x12345, "Critical", &message) }.unwrap_err();
    assert!(critical.diagnostic().ends_with(&text(":12345) Accessed null class context")));
    let log = access.intern_str("Log", FindName::Find).unwrap();
    let warning = access.intern_str("ScriptWarning", FindName::Find).unwrap();
    // SAFETY: these FName entries are live for the owner; restore flags before shutdown.
    unsafe {
        let entry = access.name_at(log);
        let flags = (*entry).flags;
        (*entry).flags |= 0x1000;
        assert!(access.log_script(ptr::null_mut(), ptr::null_mut(), 0, "Log", &message).is_ok());
        assert!(access.execute_event(object, function, ptr::null_mut(), ptr::null_mut()).is_ok());
        assert!(take_output().is_empty());
        (*entry).flags = flags;
    }
    if !strict {
        unsafe {
            let entry = access.name_at(warning);
            let flags = (*entry).flags;
            (*entry).flags |= 0x1000;
            access.log_script(object, function.cast(), 2, "Log", &message).unwrap();
            assert!(take_output().is_empty());
            (*entry).flags = flags;
            access.log_script(object, function.cast(), 2, "Log", &vec![u32::from(b'x'); 4096]).unwrap();
            let truncated = take_output();
            assert_eq!(truncated.len(), 1);
            assert!(truncated[0].1.ends_with(&text(":0002) ")));
            access
                .log_script_message(object, function.cast(), 2, "Log", &vec![u32::from(b'x'); 4096])
                .unwrap();
            assert_eq!(take_output()[0].1, Vec::<u32>::new());
            access.log_script(object, function.cast(), 2, "Log", &vec![u32::from(b'x'); 4095]).unwrap();
            assert_eq!(take_output()[0].1, Vec::<u32>::new());
        }
    }
    drop(detach);
    owner.shutdown().unwrap();
}

#[test]
fn vm_and_frame_free_diagnostics_match() {
    run(false);
    run(true);
}
