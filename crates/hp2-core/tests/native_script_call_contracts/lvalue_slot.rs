//! The interpreter's `Accessed None` property slot across mixed interpreted/compiled call chains.
//!
//! The interpreter names, in `Accessed None: <property>`, the property it evaluated most recently,
//! and that may belong to a callee. Every chain shape must print what the pure interpreter prints:
//! an interpreted caller after a compiled callee, a compiled caller after an interpreted callee,
//! and a compiled caller after a compiled callee.
//!
//! The caller reads its own property `Other` before the call, so an unshared slot would print
//! `Other`; only a slot shared with the callee prints `Marker`. Three discrimination runs prove
//! the test can see that difference: the callee's update is withheld, or the callee is entered
//! through an event (a fresh slot by design), and the warning must then name `Other`.
use super::*;
use hp2_abi::engine::generated::UObjectProperty;
use hp2_core::script_aot::{Frame, rd};

const TOP: &str = "SavedSlotFixture.Suite.Top";
const LEAF: &str = "SavedSlotFixture.Suite.Leaf";

static TOP_FIELDS: OnceLock<[ScriptFieldDescriptor; 3]> = OnceLock::new();
static LEAF_FIELDS: OnceLock<[ScriptFieldDescriptor; 2]> = OnceLock::new();
/// One catalog per chain shape; each must outlive its owner, as `install_compiled_scripts` requires.
static CATALOGS: [OnceLock<Vec<ScriptBindingDescriptor>>; 7] = [const { OnceLock::new() }; 7];

thread_local! {
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static WARNING_OFFSET: Cell<u32> = const { Cell::new(0) };
    static TOP_RUNS: Cell<usize> = const { Cell::new(0) };
    static LEAF_RUNS: Cell<usize> = const { Cell::new(0) };
    /// The compiled `Top` enters `Leaf` through an event (fresh slot) instead of a nested call.
    static LEAF_VIA_EVENT: Cell<bool> = const { Cell::new(false) };
    /// The compiled `Leaf` withholds its slot update.
    static LEAF_QUIET: Cell<bool> = const { Cell::new(false) };
}

fn capture(_: CoreAccess<'_>, _: i32, text: &[u32]) -> RuntimeResult<()> {
    LOG.with(|log| log.borrow_mut().push(text.iter().filter_map(|unit| char::from_u32(*unit)).collect()));
    Ok(())
}

fn logging_owner(root: &Path) -> CoreOwner {
    // SAFETY: this fixture constructs trusted function metadata and bytecode.
    let owner = unsafe {
        CoreOwner::new_for_script_fixtures(
            CoreOptions {
                content_profile: None,
                data_root: root.to_owned(),
                system_ini: root.join("System/System.ini"),
                user_ini: root.join("System/User.ini"),
                command_line: Vec::new(),
                output: capture,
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
    // SAFETY: this initializes Core's real metadata before loading the fixture.
    unsafe {
        access
            .static_load_class(
                access.native_class("Commandlet").unwrap(),
                ptr::null_mut(),
                &text("Core.SimpleCommandlet"),
                1,
            )
            .unwrap();
    }
    owner
}

/// A function returning one property of `kind` followed by locals of the same kind.
unsafe fn function_with_locals(
    access: CoreAccess<'_>,
    container: *mut UStruct,
    name: &str,
    kind: &str,
    size: usize,
    locals: &[&str],
) -> (*mut UFunction, Vec<*mut UProperty>) {
    // SAFETY: the State outer and Core metadata classes belong to the live source owner.
    unsafe {
        let function = access
            .construct_object(
                access.native_class("Function").unwrap(),
                container.cast(),
                access.intern_str(name, FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UFunction>();
        let mut properties = Vec::new();
        for (slot, property_name) in std::iter::once("ReturnValue").chain(locals.iter().copied()).enumerate()
        {
            let property = access
                .construct_object(
                    access.native_class(kind).unwrap(),
                    function.cast(),
                    access.intern_str(property_name, FindName::Add).unwrap(),
                    4,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UProperty>();
            (*property).array_dim = 1;
            (*property).element_size = size as i32;
            (*property).offset = (slot * size) as i32;
            (*property).property_flags = if slot == 0 { 0x480 } else { 0 };
            if kind == "ObjectProperty" {
                (*property.cast::<UObjectProperty>()).property_class =
                    access.native_class("Object").unwrap().cast();
            }
            properties.push(property);
        }
        for pair in properties.windows(2) {
            (*pair[0].cast::<UField>()).next = pair[1].cast();
        }
        (*function).function_flags = 2;
        (*function).num_parms = 1;
        (*function).parms_size = size as u16;
        (*function).return_value_offset = 0;
        (*function.cast::<UStruct>()).properties_size = (properties.len() * size) as i32;
        (*function.cast::<UStruct>()).properties_align = size.min(8) as i32;
        (*function.cast::<UStruct>()).children = properties[0].cast();
        (function, properties[1..].to_vec())
    }
}

fn index(object: *mut UObject) -> [u8; 4] {
    unsafe { (*object).index }.to_le_bytes()
}

/// Writes the fixture package; returns the retained bytecode hashes of `Top` and `Leaf`.
fn build_fixture(root: &Path) -> ([u8; 32], [u8; 32]) {
    let source_owner = logging_owner(root);
    let access = source_owner.access();
    // SAFETY: all records are created in this owner and kept alive through save.
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("SavedSlotFixture", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap();
        let suite = access
            .construct_object(
                access.native_class("State").unwrap(),
                package,
                access.intern_str("Suite", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UStruct>();
        let (top, top_locals) =
            function_with_locals(access, suite, "Top", "IntProperty", 4, &["Sink", "Other"]);
        let (sink, other) = (top_locals[0], top_locals[1]);
        let (leaf, leaf_locals) = function_with_locals(
            access,
            suite,
            "Leaf",
            "ObjectProperty",
            std::mem::size_of::<*mut UObject>(),
            &["Marker"],
        );
        let marker = leaf_locals[0];
        (*suite).properties_align = 4;
        (*suite).children = top.cast();
        (*top.cast::<UField>()).next = leaf.cast();

        // Leaf: `return Marker;` evaluates the local, leaving it the interpreter's recorded property.
        let mut leaf_code =
            vec![hp2_core::expression_archive::token::RETURN, generated::EX_LocalVariable as u8];
        leaf_code.extend(index(marker.cast()));
        leaf_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        // Top: `Other; return Leaf().Sink;`. The first statement leaves `Other` as the caller's own
        // recorded property. Leaf() is None, so the context is skipped and warns.
        let mut top_code = vec![generated::EX_LocalVariable as u8];
        top_code.extend(index(other.cast()));
        top_code.extend([
            hp2_core::expression_archive::token::RETURN,
            generated::EX_Context as u8,
            generated::EX_FinalFunction as u8,
        ]);
        top_code.extend(index(leaf.cast()));
        top_code.push(generated::EX_EndFunctionParms as u8);
        top_code.extend(5_u16.to_le_bytes());
        top_code.push(4);
        top_code.push(generated::EX_LocalVariable as u8);
        top_code.extend(index(sink.cast()));
        top_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let hashes = (hash(&top_code), hash(&leaf_code));
        let mut scripts = Scripts(vec![(top, top_code), (leaf, leaf_code)]);
        for (function, code) in &mut scripts.0 {
            // SAFETY: Scripts keeps each Vec allocation pinned in place until detachment.
            (*(*function).cast::<UStruct>()).script = TArrayRaw {
                data: code.as_mut_ptr().cast(),
                num: code.len().try_into().unwrap(),
                max: code.len().try_into().unwrap(),
            };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/SavedSlotFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
        source_owner.shutdown().unwrap();
        hashes
    }
}

fn field_descriptors<const N: usize>(
    function: *mut UFunction,
    kind: &'static str,
    type_identity: Option<&'static str>,
    names: [&'static str; N],
    fields: &'static OnceLock<[ScriptFieldDescriptor; N]>,
) -> ScriptSignature {
    // SAFETY: the loaded function and its property chain belong to the live owner.
    unsafe {
        let mut property = (*function.cast::<UStruct>()).children.cast::<UProperty>();
        let descriptors = names.map(|identity| {
            assert!(!property.is_null(), "missing field {identity}");
            let descriptor = ScriptFieldDescriptor {
                identity,
                kind,
                offset: (*property).offset.try_into().unwrap(),
                element_size: (*property).element_size.try_into().unwrap(),
                array_dim: (*property).array_dim.try_into().unwrap(),
                property_flags: (*property).property_flags.into(),
                bit_mask: 0,
                type_identity,
                inner: None,
                fixed_count: None,
            };
            property = (*property.cast::<UField>()).next.cast();
            descriptor
        });
        assert!(property.is_null());
        let stored = fields.get_or_init(|| descriptors);
        assert_eq!(*stored, descriptors, "loaded fixture layouts must agree");
        ScriptSignature {
            properties_size: (*function.cast::<UStruct>()).properties_size.try_into().unwrap(),
            properties_align: (*function.cast::<UStruct>()).properties_align.try_into().unwrap(),
            parms_size: (*function).parms_size,
            num_parms: (*function).num_parms,
            return_value_offset: (*function).return_value_offset,
            function_flags: (*function).function_flags,
            fields: stored,
        }
    }
}

/// The compiled `Leaf`: records `Marker` as the interpreter's `return Marker;` does.
unsafe fn leaf_body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    LEAF_RUNS.set(LEAF_RUNS.get() + 1);
    // SAFETY: the owner validated the layout against the binding signature.
    unsafe {
        let mut f = Frame::enter(access, object, function, call);
        f.step()?;
        if !LEAF_QUIET.get() {
            f.note("Marker");
        }
        f.ret_object(ptr::null_mut())
    }
}

/// The compiled `Top`: `return Leaf().Sink;` as the translator lowers a context whose receiver is a call.
unsafe fn top_body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    TOP_RUNS.set(TOP_RUNS.get() + 1);
    // SAFETY: the owner validated the layout against the binding signature.
    unsafe {
        let mut f = Frame::enter(access, object, function, call);
        f.step()?;
        f.note("Other");
        let callee = f.resolve_exact(object, LEAF)?;
        let receiver = if LEAF_VIA_EVENT.get() {
            // An event entry gets a fresh slot by design; only the discrimination runs take it.
            let mut parameters = [0_u8; 16];
            let mut result: *mut UObject = std::ptr::dangling_mut::<UObject>();
            access.execute_event(
                object,
                callee.function,
                parameters.as_mut_ptr().cast(),
                (&raw mut result).cast(),
            )?;
            result
        } else {
            f.invoke::<_, 64, 8>(
                callee,
                object,
                6,
                11,
                None,
                |_| Ok(()),
                |result, _| rd::<*mut UObject>(result),
            )?
        };
        if receiver.is_null() {
            f.none_context(WARNING_OFFSET.get())?;
            f.note("");
            f.ret_int(0)
        } else {
            Err(RuntimeError::new("fixture Leaf returned an object"))
        }
    }
}

fn warnings(label: &str) -> Vec<String> {
    let lines = LOG.with(|log| std::mem::take(&mut *log.borrow_mut()));
    assert!(
        lines.iter().any(|line| line.contains("Accessed None")),
        "{label}: no Accessed None warning in {lines:?}"
    );
    lines
}

/// The offset the interpreter printed for the warning, so the compiled body reports the same one.
fn printed_offset(lines: &[String]) -> u32 {
    let line = lines.iter().find(|line| line.contains("Accessed None")).unwrap();
    let start = line.find("Suite.Top:").expect("warning names Top") + "Suite.Top:".len();
    let digits: String = line[start..].chars().take_while(char::is_ascii_hexdigit).collect();
    u32::from_str_radix(&digits, 16).unwrap()
}

#[test]
fn accessed_none_slot_is_one_chain_across_interpreted_and_compiled_frames() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("lvalue-slot-contract-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(core.len(), 61684);
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let (top_sha, leaf_sha) = build_fixture(&root);
    let package_sha = hash(&fs::read(root.join("System/SavedSlotFixture.u")).unwrap());
    let mut baseline: Option<Vec<String>> = None;
    // (label, Top compiled, Leaf compiled, Leaf entered by event, Leaf withholds its update).
    // The first four share the slot and must print what the interpreter prints; the last three are
    // discrimination runs in which the caller's own `Other` is the only property that can be named.
    for (run, (label, top_compiled, leaf_compiled, via_event, quiet)) in [
        ("interpreted -> interpreted", false, false, false, false),
        ("interpreted caller -> compiled callee", false, true, false, false),
        ("compiled caller -> interpreted callee", true, false, false, false),
        ("compiled -> compiled", true, true, false, false),
        (
            "discrimination: interpreted caller, compiled callee withholds its update",
            false,
            true,
            false,
            true,
        ),
        ("discrimination: compiled caller, interpreted callee entered by event", true, false, true, false),
        ("discrimination: compiled caller, compiled callee entered by event", true, true, true, false),
    ]
    .into_iter()
    .enumerate()
    {
        LEAF_VIA_EVENT.set(via_event);
        LEAF_QUIET.set(quiet);
        let owner = logging_owner(&root);
        let access = owner.access();
        // SAFETY: the fixture file is a canonical package just produced by Core's saver.
        let (top, leaf) = unsafe {
            let load = |path: &str| {
                access
                    .static_load_object(
                        access.native_class("Function").unwrap(),
                        ptr::null_mut(),
                        &text(path),
                        1,
                    )
                    .unwrap()
                    .cast::<UFunction>()
            };
            (load(TOP), load(LEAF))
        };
        assert!(!top.is_null() && !leaf.is_null());
        let mut descriptors = Vec::new();
        if top_compiled {
            let signature = field_descriptors(
                top,
                "Core.IntProperty",
                None,
                [
                    "SavedSlotFixture.Suite.Top.ReturnValue",
                    "SavedSlotFixture.Suite.Top.Sink",
                    "SavedSlotFixture.Suite.Top.Other",
                ],
                &TOP_FIELDS,
            );
            assert_eq!((signature.properties_size, signature.properties_align), (12, 4));
            descriptors.push(ScriptBindingDescriptor {
                identity: TOP,
                package_sha256: package_sha,
                body_sha256: top_sha,
                signature,
                receiver_fields: &[],
                body: top_body,
                entry: hp2_core::script_runtime::local_entry::<12, 4>,
            });
        }
        if leaf_compiled {
            let signature = field_descriptors(
                leaf,
                "Core.ObjectProperty",
                Some("Core.Object"),
                ["SavedSlotFixture.Suite.Leaf.ReturnValue", "SavedSlotFixture.Suite.Leaf.Marker"],
                &LEAF_FIELDS,
            );
            assert_eq!(
                (signature.properties_size, signature.properties_align),
                (16, 4),
                "postload recomputes the 4-byte script alignment"
            );
            descriptors.push(ScriptBindingDescriptor {
                identity: LEAF,
                package_sha256: package_sha,
                body_sha256: leaf_sha,
                signature,
                receiver_fields: &[],
                body: leaf_body,
                entry: hp2_core::script_runtime::local_entry::<16, 4>,
            });
        }
        access.install_compiled_scripts(CATALOGS[run].get_or_init(|| descriptors)).unwrap();
        TOP_RUNS.set(0);
        LEAF_RUNS.set(0);
        LOG.with(|log| log.borrow_mut().clear());
        // SAFETY: the object is a plain Object; Top's result slot is its initialized Int return.
        unsafe {
            let object = access
                .construct_object(
                    access.native_class("Object").unwrap(),
                    access.transient_package(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap();
            let mut parameters = 0_i32;
            let mut result = -1_i32;
            access
                .execute_event(object, top, (&raw mut parameters).cast(), (&raw mut result).cast())
                .unwrap();
            assert_eq!(result, 0, "{label}: null context clears the result");
        }
        assert_eq!(
            (TOP_RUNS.get() == 1, LEAF_RUNS.get() == 1),
            (top_compiled, leaf_compiled),
            "{label}: compiled bodies that ran"
        );
        let lines = warnings(label);
        match &baseline {
            None => {
                assert_eq!(
                    lines.iter().filter(|line| line.contains("Accessed None: Marker")).count(),
                    1,
                    "{label}: the interpreter names the callee's last evaluated property: {lines:?}"
                );
                assert!(
                    !lines.iter().any(|line| line.contains("Other")),
                    "{label}: the caller's own `Other` is what an unshared slot would print: {lines:?}"
                );
                WARNING_OFFSET.set(printed_offset(&lines));
                baseline = Some(lines);
            }
            Some(expected) if run < 4 => {
                assert_eq!(&lines, expected, "{label}: warning differs from the pure interpreter")
            }
            Some(expected) => {
                let unshared: Vec<String> = expected
                    .iter()
                    .map(|line| line.replace("Accessed None: Marker", "Accessed None: Other"))
                    .collect();
                assert_ne!(&unshared, expected, "the baseline must name Marker");
                assert_eq!(&lines, &unshared, "{label}: an unshared slot names the caller's own property");
                assert_ne!(&lines, expected, "{label}: the test must be able to tell the difference");
            }
        }
        owner.shutdown().unwrap();
    }
}

const ARRAY_TEST: &str = "SavedArrayHelperFixture.Suite.Read";
static ARRAY_FIELDS: OnceLock<[ScriptFieldDescriptor; 3]> = OnceLock::new();
static ARRAY_CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();
thread_local! {
    static ARRAY_READ_OFFSET: Cell<u32> = const { Cell::new(0) };
    static ARRAY_RUNS: Cell<usize> = const { Cell::new(0) };
    static STACK_LOW: Cell<usize> = const { Cell::new(usize::MAX) };
    static STACK_HIGH: Cell<usize> = const { Cell::new(0) };
    static STACK_DEPTH: Cell<usize> = const { Cell::new(0) };
    static STACK_MAX_DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// The AOT counterpart of the saved fixture, including the original bytecode warning PC.
unsafe fn array_body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    ARRAY_RUNS.set(ARRAY_RUNS.get() + 1);
    unsafe {
        let mut f = Frame::enter(access, object, function, call);
        f.step()?;
        f.local(8).cast::<i32>().write(11);
        f.step()?;
        f.local(16).cast::<i32>().write(33);
        f.step()?;
        let index = rd::<i32>(f.local(4));
        let array = f.lv(f.local(8), "Values", 0);
        let item = f.element(ARRAY_READ_OFFSET.get(), array, index, 3, 4)?;
        f.ret_int(rd::<i32>(item.addr))
    }
}

fn array_fixture(root: &Path) -> ([u8; 32], u32) {
    let owner = logging_owner(root);
    let access = owner.access();
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("SavedArrayHelperFixture", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap();
        let suite = access
            .construct_object(
                access.native_class("State").unwrap(),
                package,
                access.intern_str("Suite", FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UStruct>();
        let (function, locals) =
            function_with_locals(access, suite, "Read", "IntProperty", 4, &["Index", "Values"]);
        let (index_property, values) = (locals[0], locals[1]);
        (*index_property).property_flags = 0x80;
        (*values).array_dim = 3;
        (*function).num_parms = 2;
        (*function).parms_size = 8;
        (*function.cast::<UStruct>()).properties_size = 20;
        (*suite).properties_align = 4;
        (*suite).children = function.cast();

        let mut code = Vec::new();
        for (element, value) in [(0_i32, 11_i32), (2, 33)] {
            code.extend([
                generated::EX_Let as u8,
                generated::EX_ArrayElement as u8,
                generated::EX_IntConst as u8,
            ]);
            code.extend(element.to_le_bytes());
            code.push(generated::EX_LocalVariable as u8);
            code.extend(index(values.cast()));
            code.push(generated::EX_IntConst as u8);
            code.extend(value.to_le_bytes());
        }
        code.extend([
            hp2_core::expression_archive::token::RETURN,
            generated::EX_ArrayElement as u8,
            generated::EX_LocalVariable as u8,
        ]);
        code.extend(index(index_property.cast()));
        code.push(generated::EX_LocalVariable as u8);
        code.extend(index(values.cast()));
        let read_offset = u32::try_from(code.len()).unwrap();
        code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let digest = hash(&code);
        let mut scripts = Scripts(vec![(function, code)]);
        let bytes = &mut scripts.0[0].1;
        (*function.cast::<UStruct>()).script = TArrayRaw {
            data: bytes.as_mut_ptr().cast(),
            num: bytes.len().try_into().unwrap(),
            max: bytes.len().try_into().unwrap(),
        };
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/SavedArrayHelperFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
        owner.shutdown().unwrap();
        (digest, read_offset)
    }
}

#[test]
fn fixed_array_helper_matches_interpreter_values_and_warning_pcs() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("array-helper-contract-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(core.len(), 61684);
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let (body_sha, offset) = array_fixture(&root);
    ARRAY_READ_OFFSET.set(offset);
    let package_sha = hash(&fs::read(root.join("System/SavedArrayHelperFixture.u")).unwrap());
    let mut baseline = Vec::new();
    for compiled in [false, true] {
        let owner = logging_owner(&root);
        let access = owner.access();
        let function = unsafe {
            access
                .static_load_object(
                    access.native_class("Function").unwrap(),
                    ptr::null_mut(),
                    &text(ARRAY_TEST),
                    1,
                )
                .unwrap()
                .cast::<UFunction>()
        };
        if compiled {
            let signature = field_descriptors(
                function,
                "Core.IntProperty",
                None,
                [
                    "SavedArrayHelperFixture.Suite.Read.ReturnValue",
                    "SavedArrayHelperFixture.Suite.Read.Index",
                    "SavedArrayHelperFixture.Suite.Read.Values",
                ],
                &ARRAY_FIELDS,
            );
            assert_eq!(
                (signature.properties_size, signature.properties_align, signature.parms_size),
                (20, 4, 8)
            );
            let catalog = ARRAY_CATALOG.get_or_init(|| {
                [ScriptBindingDescriptor {
                    identity: ARRAY_TEST,
                    package_sha256: package_sha,
                    body_sha256: body_sha,
                    signature,
                    receiver_fields: &[],
                    body: array_body,
                    entry: hp2_core::script_runtime::local_entry::<20, 4>,
                }]
            });
            access.install_compiled_scripts(catalog).unwrap();
        }
        let object = unsafe {
            access
                .construct_object(
                    access.native_class("Object").unwrap(),
                    access.transient_package(),
                    0,
                    0x4000,
                    ptr::null_mut(),
                )
                .unwrap()
        };
        for (position, expected) in [(-1, 11), (0, 11), (1, 0), (2, 33), (3, 33)] {
            LOG.with(|log| log.borrow_mut().clear());
            ARRAY_RUNS.set(0);
            let mut parameters = [0_i32, position];
            let mut result = -1_i32;
            unsafe {
                access
                    .execute_event(object, function, parameters.as_mut_ptr().cast(), (&raw mut result).cast())
                    .unwrap();
            }
            assert_eq!(result, expected, "index {position}, compiled={compiled}");
            assert_eq!(ARRAY_RUNS.get(), usize::from(compiled));
            let warnings: Vec<_> = LOG.with(|log| {
                log.borrow()
                    .iter()
                    .filter(|line| line.contains("Accessed array out of bounds"))
                    .cloned()
                    .collect()
            });
            assert_eq!(warnings.len(), usize::from(!(0..3).contains(&position)));
            if compiled {
                assert_eq!(warnings, baseline.remove(0), "warning and original offset for index {position}");
            } else {
                baseline.push(warnings);
            }
        }
        owner.shutdown().unwrap();
    }
}

/// Synthetic compiled-to-compiled recursion, measured separately from VM equivalence.
/// Its scratch matches the largest current pilot call site; this does not bound all
/// generated retail bodies' stack frames.
unsafe fn recursion_body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let marker = 0_u8;
    let address = std::hint::black_box(&marker) as *const u8 as usize;
    STACK_LOW.set(STACK_LOW.get().min(address));
    STACK_HIGH.set(STACK_HIGH.get().max(address));
    STACK_DEPTH.set(STACK_DEPTH.get() + 1);
    STACK_MAX_DEPTH.set(STACK_MAX_DEPTH.get().max(STACK_DEPTH.get()));
    let result = unsafe {
        let mut f = Frame::enter(access, object, function, call);
        f.step()?;
        let remaining = rd::<i32>(f.local(4));
        let value = if remaining == 0 {
            0
        } else {
            let target = f.resolve_exact(object, ARRAY_TEST)?;
            1 + f.invoke::<_, 80, 16>(
                target,
                object,
                0,
                0,
                None,
                |args| args.int(remaining - 1),
                |result, _| rd::<i32>(result),
            )?
        };
        f.ret_int(value)
    };
    std::hint::black_box(&marker);
    STACK_DEPTH.set(STACK_DEPTH.get() - 1);
    result
}

static RECURSION_CATALOG: OnceLock<[ScriptBindingDescriptor; 1]> = OnceLock::new();

#[test]
fn compiled_call_recursion_measures_actual_stack_at_depth_240() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("aot-stack-contract-{}", std::process::id()));
    std::thread::Builder::new().name("aot-stack-measurement".into()).stack_size(8 * 1024 * 1024)
        .spawn(move || {
            assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
            fs::create_dir_all(root.join("System")).unwrap();
            let core = fs::read(retail.join("System/Core.u")).unwrap();
            assert_eq!(core.len(), 61684);
            assert_eq!(hash(&core), RETAIL_CORE_SHA);
            fs::write(root.join("System/Core.u"), core).unwrap();
            for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
                fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
            }
            let (body_sha, _) = array_fixture(&root);
            let package_sha = hash(&fs::read(root.join("System/SavedArrayHelperFixture.u")).unwrap());
            let owner = logging_owner(&root);
            let access = owner.access();
            let function = unsafe {
                access.static_load_object(access.native_class("Function").unwrap(), ptr::null_mut(), &text(ARRAY_TEST), 1)
                    .unwrap().cast::<UFunction>()
            };
            let signature = field_descriptors(function, "Core.IntProperty", None,
                ["SavedArrayHelperFixture.Suite.Read.ReturnValue", "SavedArrayHelperFixture.Suite.Read.Index",
                 "SavedArrayHelperFixture.Suite.Read.Values"], &ARRAY_FIELDS);
            let catalog = RECURSION_CATALOG.get_or_init(|| [ScriptBindingDescriptor {
                identity: ARRAY_TEST, package_sha256: package_sha, body_sha256: body_sha, signature,
                receiver_fields: &[], body: recursion_body, entry: hp2_core::script_runtime::local_entry::<20, 4>,
            }]);
            access.install_compiled_scripts(catalog).unwrap();
            let object = unsafe { access.construct_object(access.native_class("Object").unwrap(),
                access.transient_package(), 0, 0x4000, ptr::null_mut()).unwrap() };
            let mut parameters = [0_i32, 240];
            let mut result = -1_i32;
            unsafe { access.execute_event(object, function, parameters.as_mut_ptr().cast(), (&raw mut result).cast()).unwrap(); }
            assert_eq!(result, 240);
            assert_eq!(STACK_DEPTH.get(), 0);
            assert_eq!(STACK_MAX_DEPTH.get(), 241);
            let span = STACK_HIGH.get() - STACK_LOW.get();
            assert!(span > 0 && span < 8 * 1024 * 1024);
            let measurement = format!("compiled recursion: depth=241 stack_span={span} bytes thread_stack=8388608 bytes call_scratch=96 bytes\n");
            fs::write(root.join("stack-measurement.txt"), &measurement).unwrap();
            print!("{measurement}");
            owner.shutdown().unwrap();
        }).unwrap().join().unwrap();
}
