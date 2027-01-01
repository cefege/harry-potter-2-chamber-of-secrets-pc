use super::BootHost;
use hp2_core::core_access::{CoreAccess, CoreOptions, RuntimeError, RuntimeResult};
use hp2_engine::{EngineOwner, SpawnInstrumentation, SpawnInstrumentationEvent};
use std::{
    cell::RefCell,
    fs, panic,
    path::{Path, PathBuf},
    rc::Rc,
};

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}

fn fixture(name: &str) -> PathBuf {
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("boot-unwind-{name}-{}", std::process::id()));
    fs::create_dir(&root).expect("create new fixture without replacing evidence");
    fs::create_dir(root.join("System")).expect("create System directory");
    fs::write(root.join("System/Default.ini"), b"").expect("write system ini");
    fs::write(root.join("System/DefUser.ini"), b"").expect("write user ini");
    root
}

fn owner(root: &Path) -> EngineOwner {
    super::new_fixture_engine_owner(CoreOptions {
        content_profile: None,
        data_root: root.to_path_buf(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output,
        log_file: None,
    })
    .expect("create data-none EngineOwner")
}

fn attached(root: &Path) -> Box<BootHost> {
    let mut host = Box::new(BootHost::new(Vec::new()));
    host.owner = Some(owner(root));
    // SAFETY: the boxed host will not move its owner while reporters are attached;
    // its declaration order drops reporters before the owner on unwind.
    host.reporters = Some(
        unsafe {
            crate::reporters::RuntimeReporters::new(
                host.owner.as_ref().unwrap() as *const EngineOwner
            )
        }
        .expect("attach real runtime reporters"),
    );
    host
}

fn dirty(host: &BootHost) {
    let units = |s: &str| s.chars().map(u32::from).collect::<Vec<_>>();
    host.owner
        .as_ref()
        .unwrap()
        .access()
        .config_set_units(
            &units("UnwindContract"),
            &units("Marker"),
            &units("present"),
        )
        .expect("dirty real config cache");
}

/// Each drop-time read of the probed INI: its bytes, or the I/O error text.
type ProbeReads = Rc<RefCell<Vec<Result<Vec<u8>, String>>>>;

struct Probe {
    path: PathBuf,
    observed: ProbeReads,
}
impl SpawnInstrumentation for Probe {
    fn on_spawn_instrumentation(
        &self,
        _: CoreAccess<'_>,
        _: SpawnInstrumentationEvent,
    ) -> RuntimeResult<()> {
        Ok(())
    }
}
impl Drop for Probe {
    fn drop(&mut self) {
        self.observed
            .borrow_mut()
            .push(fs::read(&self.path).map_err(|e| e.to_string()));
    }
}

fn probe(host: &BootHost, root: &Path, observed: &ProbeReads) {
    host.owner
        .as_ref()
        .unwrap()
        .publish_spawn_instrumentation(Rc::new(Probe {
            path: root.join("System/Default.ini"),
            observed: Rc::clone(observed),
        }))
        .expect("install owner-local drop probe");
}

fn assert_flushed(root: &Path) {
    let bytes = fs::read(root.join("System/Default.ini")).expect("read flushed ini");
    assert!(
        bytes
            .windows(b"Marker=present".len())
            .any(|w| w == b"Marker=present"),
        "the ASCII fixture key must be flushed: {bytes:?}"
    );
}

fn assert_probe(observed: &ProbeReads) {
    assert_eq!(
        &*observed.borrow(),
        &[Ok(Vec::new())],
        "probe must drop exactly once before config flush"
    );
}


#[derive(Debug, PartialEq, Eq)]
enum ExpectedPanic {
    Empty,
    OwnerOnly,
    Attached,
}

fn expect_panic(result: std::thread::Result<()>, expected: ExpectedPanic) {
    match result {
        Err(payload) if payload.downcast_ref::<ExpectedPanic>() == Some(&expected) => {}
        Err(payload) => panic::resume_unwind(payload),
        Ok(()) => panic!("expected deliberate {expected:?} unwind"),
    }
}

#[test]
fn boot_unwind_real_owner_and_finish_contracts() {
    let empty = panic::catch_unwind(|| {
        let _host = Box::new(BootHost::new(Vec::new()));
        panic::panic_any(ExpectedPanic::Empty);
    });
    expect_panic(empty, ExpectedPanic::Empty);
    let partial_root = fixture("partial");
    let partial = panic::catch_unwind(|| {
        let mut host = Box::new(BootHost::new(Vec::new()));
        host.owner = Some(owner(&partial_root));
        panic::panic_any(ExpectedPanic::OwnerOnly);
    });
    expect_panic(partial, ExpectedPanic::OwnerOnly);

    let root = fixture("attached");
    let observed = Rc::new(RefCell::new(Vec::new()));
    let caught = panic::catch_unwind(panic::AssertUnwindSafe(|| {
        let host = attached(&root);
        dirty(&host);
        assert_eq!(fs::read(root.join("System/Default.ini")).unwrap(), b"");
        probe(&host, &root, &observed);
        panic::panic_any(ExpectedPanic::Attached);
    }));
    expect_panic(caught, ExpectedPanic::Attached);
    assert_probe(&observed);
    assert_flushed(&root);

    let reuse = fixture("reuse");
    let mut host = attached(&reuse);
    let other_root = fixture("occupied");
    let other = owner(&other_root);
    // SAFETY: `other` remains live and unmoved; the already active context rejects attachment.
    let result = unsafe { crate::reporters::RuntimeReporters::new(&other as *const EngineOwner) };
    match result {
        Err(error) => assert_eq!(
            error.to_string(),
            "A canonical reporter owner is already attached"
        ),
        Ok(reporters) => {
            drop(reporters);
            panic!("a second active reporter must be rejected");
        }
    }
    other.shutdown().expect("shutdown rejected owner");
    dirty(&host);
    let observed = Rc::new(RefCell::new(Vec::new()));
    probe(&host, &reuse, &observed);
    assert!(!host.finish(), "normal finish succeeds");
    assert!(host.owner.is_none() && host.reporters.is_none());
    assert_probe(&observed);
    assert_flushed(&reuse);

    for (name, prior) in [("reporter-error", false), ("first-error", true)] {
        let root = fixture(name);
        let mut host = attached(&root);
        dirty(&host);
        let observed = Rc::new(RefCell::new(Vec::new()));
        probe(&host, &root, &observed);
        if prior {
            host.retain(RuntimeError::new("first failure"));
        }
        crate::reporters::with_owner((), |_| Err(RuntimeError::new("injected reporter failure")));
        assert!(host.finish(), "finish must report a retained error");
        assert_eq!(
            host.first_error.as_ref().unwrap().to_string(),
            if prior {
                "first failure"
            } else {
                "injected reporter failure"
            }
        );
        assert!(host.owner.is_none() && host.reporters.is_none());
        assert_probe(&observed);
        assert_flushed(&root);
    }
    let root = fixture("final-reuse");
    let mut host = attached(&root);
    assert!(
        !host.finish(),
        "reporters can attach again after error cleanup"
    );
}
