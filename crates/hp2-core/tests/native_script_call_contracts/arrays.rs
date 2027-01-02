//! Saved-package fixed FString arrays through VM/native callers, including errors.
use super::*;
use hp2_core::property_value::Hp2ValueOperation;

const PREFIX: &str = "FixedArrayCallFixture.Suite";
const INPUT: [u32; 4] = [0x03a9, 0, 0x732b, 0];
const SECOND: [u32; 3] = [0x732b, 0x03a9, 0];
const AFTER: [u32; 6] = [65, 70, 84, 69, 82, 0];
const EMPTY: TArrayRaw = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
static LEAF_FIELDS: OnceLock<[ScriptFieldDescriptor; 3]> = OnceLock::new();
static CALLER_FIELDS: OnceLock<[ScriptFieldDescriptor; 2]> = OnceLock::new();
static IGNORE_FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
static MANAGED_CATALOG: OnceLock<[ScriptBindingDescriptor; 3]> = OnceLock::new();
/// Scope label and the string elements observed at that scope.
type ScopeEvent = (&'static str, Vec<Vec<u32>>);

thread_local! {
    static LEAF: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static IGNORED: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static LEAF_SIGNATURE: Cell<Option<ScriptSignature>> = const { Cell::new(None) };
    static FAIL: Cell<bool> = const { Cell::new(false) };
    static COUNTS: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    static SCOPES: RefCell<Vec<ScopeEvent>> = const { RefCell::new(Vec::new()) };
}

unsafe fn string_function(
    access: CoreAccess<'_>,
    suite: *mut UStruct,
    name: &str,
    returns: bool,
    local: bool,
) -> *mut UFunction {
    // SAFETY: all newly constructed canonical records stay live through serialization.
    unsafe {
        let function = access
            .construct_object(
                access.native_class("Function").unwrap(),
                suite.cast(),
                access.intern_str(name, FindName::Add).unwrap(),
                4,
                ptr::null_mut(),
            )
            .unwrap()
            .cast::<UFunction>();
        let mut previous: *mut UProperty = ptr::null_mut();
        for (index, (name, flags)) in [("Input", 0x400180), ("ReturnValue", 0x400480), ("Saved", 0x400000)]
            .into_iter()
            .take(if local {
                3
            } else if returns {
                2
            } else {
                1
            })
            .enumerate()
        {
            let property = access
                .construct_object(
                    access.native_class("StrProperty").unwrap(),
                    function.cast(),
                    access.intern_str(name, FindName::Add).unwrap(),
                    4,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UProperty>();
            (*property).offset = i32::try_from(index * 32).unwrap();
            (*property).array_dim = 2;
            (*property).element_size = 16;
            (*property).property_flags = flags;
            if previous.is_null() {
                (*function.cast::<UStruct>()).children = property.cast();
                (*function.cast::<UStruct>()).constructor_link = property.cast();
            } else {
                (*previous.cast::<UField>()).next = property.cast();
                (*previous).constructor_link_next = property.cast();
            }
            previous = property;
        }
        (*function).function_flags = 2;
        (*function).num_parms = if returns { 2 } else { 1 };
        (*function).parms_size = if returns { 64 } else { 32 };
        (*function).return_value_offset = if returns { 32 } else { u16::MAX };
        (*function.cast::<UStruct>()).properties_size = if local {
            96
        } else if returns {
            64
        } else {
            32
        };
        (*function.cast::<UStruct>()).properties_align = 4;
        function
    }
}
fn variable(code: &mut Vec<u8>, property: *mut UProperty) {
    code.push(generated::EX_LocalVariable as u8);
    // SAFETY: source properties remain live until the package has been saved.
    code.extend(unsafe { (*property.cast::<UObject>()).index }.to_le_bytes());
}
fn indexed(code: &mut Vec<u8>, property: *mut UProperty, index: i32) {
    code.extend([generated::EX_ArrayElement as u8, generated::EX_IntConst as u8]);
    code.extend(index.to_le_bytes());
    variable(code, property);
}
fn save_managed_fixture(root: &Path) -> [[u8; 32]; 3] {
    let source = owner(root);
    let access = source.access();
    // SAFETY: canonical public source graph, retained through save and script detachment.
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("FixedArrayCallFixture", FindName::Add).unwrap(),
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
        let leaf = string_function(access, suite, "Leaf", true, true);
        let caller = string_function(access, suite, "Caller", true, false);
        let ignored = string_function(access, suite, "Ignored", false, false);
        (*suite).properties_align = 4;
        (*suite).children = leaf.cast();
        (*leaf.cast::<UField>()).next = caller.cast();
        (*caller.cast::<UField>()).next = ignored.cast();
        let input = (*leaf.cast::<UStruct>()).children.cast::<UProperty>();
        let saved = (*(*input.cast::<UField>()).next.cast::<UField>()).next.cast::<UProperty>();
        let mut leaf_code = vec![generated::EX_Let as u8];
        variable(&mut leaf_code, saved);
        variable(&mut leaf_code, input);
        leaf_code.push(generated::EX_Let as u8);
        indexed(&mut leaf_code, input, 0);
        leaf_code.extend([generated::EX_StringConst as u8, b'A', b'F', b'T', b'E', b'R', 0]);
        leaf_code.push(hp2_core::expression_archive::token::RETURN);
        variable(&mut leaf_code, saved);
        leaf_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
        let mut codes = vec![(leaf, leaf_code)];
        for (function, returning) in [(caller, true), (ignored, false)] {
            let mut code = Vec::new();
            if returning {
                code.push(hp2_core::expression_archive::token::RETURN);
            }
            code.push(generated::EX_FinalFunction as u8);
            code.extend((*leaf.cast::<UObject>()).index.to_le_bytes());
            variable(&mut code, (*function.cast::<UStruct>()).children.cast());
            code.extend([
                generated::EX_EndFunctionParms as u8,
                hp2_core::expression_archive::token::RETURN,
                generated::EX_Nothing as u8,
            ]);
            codes.push((function, code));
        }
        let hashes = std::array::from_fn(|index| hash(&codes[index].1));
        let mut scripts = Scripts(codes);
        for (function, code) in &mut scripts.0 {
            (*(*function).cast::<UStruct>()).script = TArrayRaw {
                data: code.as_mut_ptr().cast(),
                num: code.len().try_into().unwrap(),
                max: code.len().try_into().unwrap(),
            };
        }
        assert!(
            access
                .save_package(package, suite.cast(), 4, &root.join("System/FixedArrayCallFixture.u"), None)
                .unwrap()
        );
        drop(scripts);
        source.shutdown().unwrap();
        hashes
    }
}
fn load(access: CoreAccess<'_>, name: &str) -> *mut UFunction {
    // SAFETY: the saved Function export belongs to this fresh owner.
    unsafe {
        access
            .static_load_object(
                access.native_class("Function").unwrap(),
                ptr::null_mut(),
                &text(&format!("{PREFIX}.{name}")),
                1,
            )
            .unwrap()
            .cast()
    }
}
fn schema<const N: usize>(
    function: *mut UFunction,
    identities: [&'static str; N],
    storage: &'static OnceLock<[ScriptFieldDescriptor; N]>,
) -> ScriptSignature {
    // SAFETY: all metadata is canonical and postloaded before copying its layout.
    unsafe {
        let mut property = (*function.cast::<UStruct>()).children.cast::<UProperty>();
        let fields = identities.map(|identity| {
            assert!(!property.is_null());
            let field = ScriptFieldDescriptor {
                identity,
                kind: "Core.StrProperty",
                offset: (*property).offset.try_into().unwrap(),
                element_size: (*property).element_size.try_into().unwrap(),
                array_dim: (*property).array_dim.try_into().unwrap(),
                property_flags: (*property).property_flags.into(),
                bit_mask: 0,
                type_identity: None,
                inner: None,
                fixed_count: None,
            };
            property = (*property.cast::<UField>()).next.cast();
            field
        });
        assert!(property.is_null());
        let stored = storage.get_or_init(|| fields);
        assert_eq!(*stored, fields);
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
unsafe fn units(value: *const TArrayRaw) -> Vec<u32> {
    // SAFETY: the caller supplies a live initialized counted FString, possibly packed.
    let raw = unsafe { value.read_unaligned() };
    if raw.num == 0 {
        return Vec::new();
    }
    assert!(raw.num > 0 && raw.max >= raw.num && !raw.data.is_null());
    unsafe { std::slice::from_raw_parts(raw.data.cast::<u32>(), raw.num.try_into().unwrap()).to_vec() }
}
unsafe fn scope(
    _: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    params: *const u8,
    size: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    assert_eq!(size, 64);
    let label = match phase {
        ScriptScopePhase::Enter => "enter",
        ScriptScopePhase::Exit { succeeded: true } => "exit-ok",
        ScriptScopePhase::Exit { succeeded: false } => "exit-error",
    };
    // SAFETY: this leaf's complete canonical local allocation contains three initialized FStrings.
    let values = (0..6).map(|index| unsafe { units(params.add(index * 16).cast()) }).collect();
    SCOPES.with(|events| events.borrow_mut().push((label, values)));
    if label == "exit-ok" && FAIL.get() {
        return Err(RuntimeError::new("fixed-array fixture exit error"));
    }
    Ok(())
}
unsafe fn copy_array(
    access: CoreAccess<'_>,
    property: *mut UProperty,
    destination: *mut u8,
    source: *mut u8,
) -> RuntimeResult<()> {
    // SAFETY: both regions contain initialized values of this canonical fixed-dimension property.
    unsafe {
        access.property_value(
            Hp2ValueOperation::ValueCopyComplete,
            property,
            destination.cast(),
            source.cast(),
            0,
            None,
        )?;
    }
    Ok(())
}
unsafe fn leaf_body(
    access: CoreAccess<'_>,
    _: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let (leaf, caller) = COUNTS.get();
    COUNTS.set((leaf + 1, caller));
    let input = call.value_address(CallValue::Argument(0), 0)?.address;
    let saved = call.value_address(CallValue::Local(2), 0)?.address;
    let result = call.value_address(CallValue::Return, 0)?.address;
    // SAFETY: canonical function fields and all three two-element value regions remain live.
    unsafe {
        let property = (*function.cast::<UStruct>()).children.cast::<UProperty>();
        copy_array(access, property, saved, input)?;
        access.assign_fstring(input.cast(), &AFTER)?;
        if !call.return_is_initialized() {
            result.cast::<TArrayRaw>().write_unaligned(EMPTY);
            result.add(16).cast::<TArrayRaw>().write_unaligned(EMPTY);
        }
        copy_array(access, property, result, saved)?;
        call.mark_return_initialized();
    }
    Ok(())
}
unsafe fn caller_body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let (leaf, caller) = COUNTS.get();
    COUNTS.set((leaf, caller + 1));
    let mut parameters = [EMPTY; 4];
    let mut ignored_return = [EMPTY; 2];
    let signature = LEAF_SIGNATURE.get().expect("leaf schema installed");
    let input = call.value_address(CallValue::Argument(0), 0)?.address;
    let result = if function == IGNORED.get() {
        Some(CallStorage { address: ignored_return.as_mut_ptr().cast(), len: 32 })
    } else {
        let address = call.value_address(CallValue::Return, 0)?.address;
        // SAFETY: publish both elements of the output-only result before nested reentry.
        if !call.return_is_initialized() {
            unsafe {
                address.cast::<TArrayRaw>().write_unaligned(EMPTY);
                address.add(16).cast::<TArrayRaw>().write_unaligned(EMPTY);
                call.mark_return_initialized();
            }
        }
        Some(CallStorage { address, len: 32 })
    };
    // SAFETY: the callee's canonical property controls the deep copy of both strings.
    let property = unsafe { (*LEAF.get().cast::<UStruct>()).children.cast::<UProperty>() };
    unsafe {
        copy_array(access, property, parameters.as_mut_ptr().cast(), input)?;
    }
    let destinations =
        [OutDestination { argument: 0, storage: CallStorage { address: input, len: 32 }, bit_mask: 0 }];
    let execution = (|| {
        let mut nested = unsafe {
            NativeCall::new(
                &signature,
                CallStorage { address: parameters.as_mut_ptr().cast(), len: 64 },
                result,
                &[true],
                &destinations,
            )?
        };
        unsafe { access.execute_script_function(object, LEAF.get(), &mut nested) }
    })();
    // All initialized prefix and ignored-result elements are released on both paths.
    for value in parameters.iter_mut().chain(ignored_return.iter_mut()) {
        unsafe {
            access.destroy_owned_fstring(value)?;
        }
    }
    execution
}

#[derive(Clone, Copy, Debug)]
enum Route {
    LeafIgnored,
    LeafSeparate,
    Caller,
    Typed,
    TypedAlias,
}
#[derive(Debug, PartialEq)]
struct Outcome {
    error: Option<Vec<u32>>,
    events: Vec<&'static str>,
    values: Vec<Vec<u32>>,
    scopes: Vec<(&'static str, Vec<Vec<u32>>)>,
}

#[test]
fn fixed_string_arrays_match_vm_across_mixed_calls_and_errors() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("fixed-array-call-contract-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let body_hashes = save_managed_fixture(&root);
    let package_sha = hash(&fs::read(root.join("System/FixedArrayCallFixture.u")).unwrap());
    let mut reference = Vec::new();
    for mode in 0..4 {
        // VM, VM/native, native/native, native/VM.
        let owner = owner(&root);
        let access = owner.access();
        let leaf = load(access, "Leaf");
        let caller = load(access, "Caller");
        let ignored = load(access, "Ignored");
        let leaf_schema = schema(
            leaf,
            [
                "FixedArrayCallFixture.Suite.Leaf.Input",
                "FixedArrayCallFixture.Suite.Leaf.ReturnValue",
                "FixedArrayCallFixture.Suite.Leaf.Saved",
            ],
            &LEAF_FIELDS,
        );
        let caller_schema = schema(
            caller,
            ["FixedArrayCallFixture.Suite.Caller.Input", "FixedArrayCallFixture.Suite.Caller.ReturnValue"],
            &CALLER_FIELDS,
        );
        let ignored_schema = schema(ignored, ["FixedArrayCallFixture.Suite.Ignored.Input"], &IGNORE_FIELDS);
        assert_eq!((leaf_schema.properties_size, leaf_schema.properties_align), (96, 4));
        assert_eq!((caller_schema.properties_size, caller_schema.properties_align), (64, 4));
        assert_eq!((ignored_schema.properties_size, ignored_schema.properties_align), (32, 4));
        LEAF.set(leaf);
        IGNORED.set(ignored);
        LEAF_SIGNATURE.set(Some(leaf_schema));
        if mode != 0 {
            let descriptors = [
                ScriptBindingDescriptor {
                    identity: "FixedArrayCallFixture.Suite.Leaf",
                    package_sha256: package_sha,
                    body_sha256: body_hashes[0],
                    signature: leaf_schema,
                    receiver_fields: &[],
                    body: leaf_body,
                    entry: hp2_core::script_runtime::local_entry::<96, 4>,
                },
                ScriptBindingDescriptor {
                    identity: "FixedArrayCallFixture.Suite.Caller",
                    package_sha256: package_sha,
                    body_sha256: body_hashes[1],
                    signature: caller_schema,
                    receiver_fields: &[],
                    body: caller_body,
                    entry: hp2_core::script_runtime::local_entry::<64, 4>,
                },
                ScriptBindingDescriptor {
                    identity: "FixedArrayCallFixture.Suite.Ignored",
                    package_sha256: package_sha,
                    body_sha256: body_hashes[2],
                    signature: ignored_schema,
                    receiver_fields: &[],
                    body: caller_body,
                    entry: hp2_core::script_runtime::local_entry::<32, 4>,
                },
            ];
            let catalog = MANAGED_CATALOG.get_or_init(|| descriptors);
            access
                .install_compiled_scripts(match mode {
                    1 => &catalog[..1],
                    3 => &catalog[1..],
                    _ => catalog,
                })
                .unwrap();
        }
        // SAFETY: receiver and reflected metadata remain live until all calls and observers finish.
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
        let guard =
            unsafe { access.install_script_scope_observer("fixed-array-values", &[leaf], scope).unwrap() };
        let mut case = 0;
        for route in [Route::LeafIgnored, Route::LeafSeparate, Route::Caller, Route::Typed, Route::TypedAlias]
        {
            for fail in [false, true] {
                FAIL.set(fail);
                COUNTS.set((0, 0));
                SCOPES.with(|events| events.borrow_mut().clear());
                let mut parameters = [EMPTY; 4];
                let mut result = [EMPTY; 2];
                let mut destination = [EMPTY; 2];
                // Use a counted value containing embedded NUL and non-ASCII units.
                let source = TArrayRaw { data: INPUT.as_ptr().cast_mut().cast(), num: 4, max: 4 };
                unsafe {
                    access.copy_owned_fstring(&raw mut parameters[0], &source).unwrap();
                    access.assign_fstring(&raw mut parameters[1], &SECOND).unwrap();
                }
                if matches!(route, Route::LeafSeparate) {
                    unsafe {
                        access.assign_fstring(&raw mut parameters[2], &text("PREFIX")).unwrap();
                    }
                }
                if matches!(route, Route::Typed | Route::TypedAlias) {
                    unsafe {
                        access.assign_fstring(&raw mut result[0], &text("OLD")).unwrap();
                        access.assign_fstring(&raw mut destination[0], &text("DEST")).unwrap();
                    }
                }
                let outcome = unsafe {
                    if matches!(route, Route::Typed | Route::TypedAlias) {
                        let out = if matches!(route, Route::TypedAlias) {
                            parameters.as_mut_ptr()
                        } else {
                            destination.as_mut_ptr()
                        };
                        let destinations = [OutDestination {
                            argument: 0,
                            storage: CallStorage { address: out.cast(), len: 32 },
                            bit_mask: 0,
                        }];
                        let mut call = NativeCall::new(
                            &leaf_schema,
                            CallStorage { address: parameters.as_mut_ptr().cast(), len: 64 },
                            Some(CallStorage { address: result.as_mut_ptr().cast(), len: 32 }),
                            &[true],
                            &destinations,
                        )
                        .unwrap();
                        access.execute_script_function(object, leaf, &mut call)
                    } else {
                        let function = if matches!(route, Route::Caller) { caller } else { leaf };
                        let separate = !matches!(route, Route::LeafIgnored);
                        access.execute_event(
                            object,
                            function,
                            parameters.as_mut_ptr().cast(),
                            if separate { result.as_mut_ptr().cast() } else { ptr::null_mut() },
                        )
                    }
                };
                let events = outcome
                    .as_ref()
                    .err()
                    .map(|error| {
                        let history = error.to_string();
                        history
                            .lines()
                            .filter_map(|line| {
                                [(leaf, "leaf"), (caller, "caller"), (ignored, "ignored")]
                                    .into_iter()
                                    .find(|(function, _)| {
                                        line.contains(&format!("Core event {:#x}", *function as usize))
                                    })
                                    .map(|(_, identity)| identity)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let actual = Outcome {
                    error: outcome.err().map(|error| error.diagnostic().to_owned()),
                    events,
                    values: unsafe {
                        parameters
                            .iter()
                            .chain(result.iter())
                            .chain(destination.iter())
                            .map(|value| units(value))
                            .collect()
                    },
                    scopes: SCOPES.with(|events| events.borrow().clone()),
                };
                fs::write(
                    root.join(format!("mode-{mode}-case-{case}.txt")),
                    format!("{route:?} fail={fail}\n{actual:#?}\n"),
                )
                .unwrap();
                assert_eq!(actual.error.is_some(), fail, "{mode} {route:?}");
                assert_eq!(
                    COUNTS.get(),
                    (
                        usize::from(mode == 1 || mode == 2),
                        usize::from(mode >= 2 && matches!(route, Route::Caller))
                    )
                );
                assert_eq!(actual.scopes[0].1[0], INPUT, "callee receives all counted units");
                assert_eq!(
                    actual.scopes[1].1[4], INPUT,
                    "local retains its independent copy after argument replacement"
                );
                assert_eq!(actual.scopes[1].1[0], AFTER);
                assert_eq!(actual.scopes[0].1[1], SECOND);
                assert_eq!(actual.scopes[1].1[5], SECOND);
                if matches!(route, Route::Caller) {
                    assert_eq!(
                        actual.values[0].as_slice(),
                        if fail { INPUT.as_slice() } else { AFTER.as_slice() }
                    );
                    assert_eq!(actual.values[1], SECOND);
                }
                if matches!(route, Route::Typed) {
                    assert_eq!(actual.values[6], if fail { text("DEST") } else { AFTER.to_vec() });
                    assert_eq!(actual.values[7], if fail { Vec::new() } else { SECOND.to_vec() });
                }
                if mode == 0 {
                    reference.push(actual);
                } else {
                    assert_eq!(actual, reference[case], "mode={mode}, route={route:?}, fail={fail}");
                }
                // Every caller-owned managed slot is released exactly once, including failure paths.
                unsafe {
                    for value in &mut parameters {
                        access.destroy_owned_fstring(value).unwrap();
                    }
                    for value in result.iter_mut().chain(destination.iter_mut()) {
                        access.destroy_owned_fstring(value).unwrap();
                    }
                }
                case += 1;
            }
        }
        // The VM statement scratch initializes only one FString header. A nested
        // ignored fixed-array return would touch its uninitialized second header,
        // so this discard witness deliberately runs only native/native.
        if mode == 2 {
            for fail in [false, true] {
                FAIL.set(fail);
                COUNTS.set((0, 0));
                SCOPES.with(|events| events.borrow_mut().clear());
                let mut input = [EMPTY; 2];
                let source = TArrayRaw { data: INPUT.as_ptr().cast_mut().cast(), num: 4, max: 4 };
                unsafe {
                    access.copy_owned_fstring(&raw mut input[0], &source).unwrap();
                    access.assign_fstring(&raw mut input[1], &SECOND).unwrap();
                }
                let outcome = unsafe {
                    access.execute_event(object, ignored, input.as_mut_ptr().cast(), ptr::null_mut())
                };
                let values = unsafe { [units(&input[0]), units(&input[1])] };
                let scopes = SCOPES.with(|events| events.borrow().clone());
                fs::write(
                    root.join(format!("native-ignored-fail-{fail}.txt")),
                    format!(
                        "error={:?}\nvalues={values:?}\nscopes={scopes:?}\n",
                        outcome.as_ref().err().map(|e| e.diagnostic())
                    ),
                )
                .unwrap();
                assert_eq!(outcome.is_err(), fail);
                assert_eq!(COUNTS.get(), (1, 1));
                assert_eq!(values[0].as_slice(), if fail { INPUT.as_slice() } else { AFTER.as_slice() });
                assert_eq!(values[1], SECOND);
                assert_eq!(scopes[1].1[4], INPUT);
                assert_eq!(scopes[1].1[5], SECOND);
                unsafe {
                    for value in &mut input {
                        access.destroy_owned_fstring(value).unwrap();
                    }
                }
            }
        }
        FAIL.set(false);
        LEAF.set(ptr::null_mut());
        IGNORED.set(ptr::null_mut());
        LEAF_SIGNATURE.set(None);
        drop(guard);
        owner.shutdown().unwrap();
    }
}

mod dynamic {
    use super::*;
    use hp2_abi::engine::generated::{UArrayProperty, UStructProperty};

    static LEAF_FIELDS: OnceLock<[ScriptFieldDescriptor; 2]> = OnceLock::new();
    static CALLER_FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
    static LEAF_INNER: OnceLock<ScriptFieldDescriptor> = OnceLock::new();
    static SAVED_INNER: OnceLock<ScriptFieldDescriptor> = OnceLock::new();
    static CALLER_INNER: OnceLock<ScriptFieldDescriptor> = OnceLock::new();
    static CATALOG: OnceLock<[ScriptBindingDescriptor; 2]> = OnceLock::new();
    /// Scope label, then the input and saved vector components observed there.
    type VectorScopeEvent = (&'static str, Vec<f32>, Vec<f32>);
    thread_local! {
        static TARGET: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
        static SIGNATURE: Cell<Option<ScriptSignature>> = const { Cell::new(None) };
        static FAIL: Cell<bool> = const { Cell::new(false) };
        static COUNTS: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
        static SCOPES: RefCell<Vec<VectorScopeEvent>> = const { RefCell::new(Vec::new()) };
    }

    unsafe fn make_function(
        access: CoreAccess<'_>,
        suite: *mut UStruct,
        name: &str,
        local: bool,
    ) -> *mut UFunction {
        // SAFETY: constructed metadata remains in the source owner until serialization.
        unsafe {
            let function = access
                .construct_object(
                    access.native_class("Function").unwrap(),
                    suite.cast(),
                    access.intern_str(name, FindName::Add).unwrap(),
                    4,
                    ptr::null_mut(),
                )
                .unwrap()
                .cast::<UFunction>();
            let vector_name = access.intern_str("Vector", FindName::Find).unwrap();
            let vector = access.find_field(
                access.native_class("Object").unwrap().cast(),
                vector_name,
                access.native_class("Struct").unwrap(),
            );
            assert!(!vector.is_null());
            let mut previous: *mut UProperty = ptr::null_mut();
            for (index, name) in ["Input", "Saved"].into_iter().take(if local { 2 } else { 1 }).enumerate() {
                let property = access
                    .construct_object(
                        access.native_class("ArrayProperty").unwrap(),
                        function.cast(),
                        access.intern_str(name, FindName::Add).unwrap(),
                        4,
                        ptr::null_mut(),
                    )
                    .unwrap()
                    .cast::<UProperty>();
                let inner = access
                    .construct_object(
                        access.native_class("StructProperty").unwrap(),
                        property.cast(),
                        access.intern_str("Element", FindName::Add).unwrap(),
                        4,
                        ptr::null_mut(),
                    )
                    .unwrap()
                    .cast::<UProperty>();
                (*inner).offset = 0;
                (*inner).array_dim = 1;
                (*inner).element_size = 12;
                (*inner.cast::<UStructProperty>()).r#struct = vector.cast();
                (*property.cast::<UArrayProperty>()).inner = inner.cast();
                (*property).offset = (index * 16) as i32;
                (*property).array_dim = 1;
                (*property).element_size = 16;
                (*property).property_flags = if index == 0 { 0x400080 } else { 0x400000 };
                if previous.is_null() {
                    (*function.cast::<UStruct>()).children = property.cast();
                    (*function.cast::<UStruct>()).constructor_link = property.cast();
                } else {
                    (*previous.cast::<UField>()).next = property.cast();
                    (*previous).constructor_link_next = property.cast();
                }
                previous = property;
            }
            (*function).function_flags = 2;
            (*function).num_parms = 1;
            (*function).parms_size = 16;
            (*function).return_value_offset = u16::MAX;
            (*function.cast::<UStruct>()).properties_size = if local { 32 } else { 16 };
            (*function.cast::<UStruct>()).properties_align = 4;
            function
        }
    }

    fn save(root: &Path) -> [[u8; 32]; 2] {
        let source = owner(root);
        let access = source.access();
        // SAFETY: canonical graph and script buffers stay live until the package is saved.
        unsafe {
            let package = access
                .construct_object(
                    access.native_class("Package").unwrap(),
                    ptr::null_mut(),
                    access.intern_str("DynamicArrayCallFixture", FindName::Add).unwrap(),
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
            let leaf = make_function(access, suite, "Leaf", true);
            let caller = make_function(access, suite, "Caller", false);
            (*suite).properties_align = 4;
            (*suite).children = leaf.cast();
            (*leaf.cast::<UField>()).next = caller.cast();
            let input = (*leaf.cast::<UStruct>()).children.cast::<UProperty>();
            let saved = (*input.cast::<UField>()).next.cast::<UProperty>();
            let mut leaf_code = vec![generated::EX_Let as u8];
            variable(&mut leaf_code, saved);
            variable(&mut leaf_code, input);
            leaf_code.extend([
                generated::EX_Let as u8,
                generated::EX_DynArrayElement as u8,
                generated::EX_IntConst as u8,
            ]);
            leaf_code.extend(0_i32.to_le_bytes());
            variable(&mut leaf_code, input);
            leaf_code.push(hp2_core::expression_archive::token::VECTOR_CONST);
            for value in [77.0_f32, 78.0, 79.0] {
                leaf_code.extend(value.to_le_bytes());
            }
            leaf_code.extend([hp2_core::expression_archive::token::RETURN, generated::EX_Nothing as u8]);
            let mut caller_code = vec![generated::EX_FinalFunction as u8];
            caller_code.extend((*leaf.cast::<UObject>()).index.to_le_bytes());
            variable(&mut caller_code, (*caller.cast::<UStruct>()).children.cast());
            caller_code.extend([
                generated::EX_EndFunctionParms as u8,
                hp2_core::expression_archive::token::RETURN,
                generated::EX_Nothing as u8,
            ]);
            let mut scripts = Scripts(vec![(leaf, leaf_code), (caller, caller_code)]);
            let hashes = [hash(&scripts.0[0].1), hash(&scripts.0[1].1)];
            for (function, code) in &mut scripts.0 {
                (*(*function).cast::<UStruct>()).script = TArrayRaw {
                    data: code.as_mut_ptr().cast(),
                    num: code.len() as i32,
                    max: code.len() as i32,
                };
            }
            assert!(
                access
                    .save_package(
                        package,
                        suite.cast(),
                        4,
                        &root.join("System/DynamicArrayCallFixture.u"),
                        None
                    )
                    .unwrap()
            );
            drop(scripts);
            source.shutdown().unwrap();
            hashes
        }
    }

    unsafe fn descriptor(
        property: *mut UProperty,
        identity: &'static str,
        inner_identity: &'static str,
        inner_storage: &'static OnceLock<ScriptFieldDescriptor>,
    ) -> ScriptFieldDescriptor {
        // SAFETY: property and its inner are postloaded canonical metadata.
        unsafe {
            let inner = (*property.cast::<UArrayProperty>()).inner.cast::<UProperty>();
            let inner_field = ScriptFieldDescriptor {
                identity: inner_identity,
                kind: "Core.StructProperty",
                offset: (*inner).offset as usize,
                element_size: (*inner).element_size as usize,
                array_dim: (*inner).array_dim as usize,
                property_flags: (*inner).property_flags.into(),
                bit_mask: 0,
                type_identity: Some("Core.Object.Vector"),
                inner: None,
                fixed_count: None,
            };
            let stored = inner_storage.get_or_init(|| inner_field);
            assert_eq!(*stored, inner_field);
            ScriptFieldDescriptor {
                identity,
                kind: "Core.ArrayProperty",
                offset: (*property).offset as usize,
                element_size: (*property).element_size as usize,
                array_dim: (*property).array_dim as usize,
                property_flags: (*property).property_flags.into(),
                bit_mask: 0,
                type_identity: None,
                inner: Some(stored),
                fixed_count: None,
            }
        }
    }

    unsafe fn signature(function: *mut UFunction, local: bool) -> ScriptSignature {
        // SAFETY: the function and both property chains remain live in the loaded owner.
        unsafe {
            let first = (*function.cast::<UStruct>()).children.cast::<UProperty>();
            let input = descriptor(
                first,
                if local {
                    "DynamicArrayCallFixture.Suite.Leaf.Input"
                } else {
                    "DynamicArrayCallFixture.Suite.Caller.Input"
                },
                if local {
                    "DynamicArrayCallFixture.Suite.Leaf.Input.Element"
                } else {
                    "DynamicArrayCallFixture.Suite.Caller.Input.Element"
                },
                if local { &LEAF_INNER } else { &CALLER_INNER },
            );
            let fields: &'static [ScriptFieldDescriptor] = if local {
                let saved = (*first.cast::<UField>()).next.cast::<UProperty>();
                LEAF_FIELDS.get_or_init(|| {
                    [
                        input,
                        descriptor(
                            saved,
                            "DynamicArrayCallFixture.Suite.Leaf.Saved",
                            "DynamicArrayCallFixture.Suite.Leaf.Saved.Element",
                            &SAVED_INNER,
                        ),
                    ]
                })
            } else {
                CALLER_FIELDS.get_or_init(|| [input])
            };
            ScriptSignature {
                properties_size: (*function.cast::<UStruct>()).properties_size as usize,
                properties_align: (*function.cast::<UStruct>()).properties_align as usize,
                parms_size: (*function).parms_size,
                num_parms: (*function).num_parms,
                return_value_offset: (*function).return_value_offset,
                function_flags: (*function).function_flags,
                fields,
            }
        }
    }

    unsafe fn values(address: *const TArrayRaw) -> Vec<f32> {
        // SAFETY: the slot is an initialized dynamic array of three-float Vectors.
        let value = unsafe { address.read_unaligned() };
        if value.num == 0 {
            return Vec::new();
        }
        assert!(value.num > 0 && value.max >= value.num && !value.data.is_null());
        unsafe { std::slice::from_raw_parts(value.data.cast::<f32>(), value.num as usize * 3).to_vec() }
    }
    unsafe fn scope(
        _: CoreAccess<'_>,
        _: *mut UObject,
        _: *mut UFunction,
        params: *const u8,
        size: usize,
        phase: ScriptScopePhase,
    ) -> RuntimeResult<()> {
        assert_eq!(size, 16);
        let label = match phase {
            ScriptScopePhase::Enter => "enter",
            ScriptScopePhase::Exit { succeeded: true } => "exit-ok",
            ScriptScopePhase::Exit { succeeded: false } => "exit-error",
        };
        // SAFETY: the complete leaf allocation contains the two live array headers.
        let (input, saved) = unsafe { (values(params.cast()), values(params.add(16).cast())) };
        SCOPES.with(|events| events.borrow_mut().push((label, input, saved)));
        if label == "exit-ok" && FAIL.get() {
            return Err(RuntimeError::new("dynamic array fixture exit error"));
        }
        Ok(())
    }
    unsafe fn leaf(
        access: CoreAccess<'_>,
        _: *mut UObject,
        function: *mut UFunction,
        call: &mut NativeCall<'_>,
    ) -> RuntimeResult<()> {
        let (a, b) = COUNTS.get();
        COUNTS.set((a + 1, b));
        let input = call.value_address(CallValue::Argument(0), 0)?.address;
        let saved = call.value_address(CallValue::Local(1), 0)?.address;
        // SAFETY: the argument and local are canonical arrays, and input has two elements.
        unsafe {
            let property = (*function.cast::<UStruct>()).children.cast::<UProperty>();
            copy_array(access, property, saved, input)?;
            let header = input.cast::<TArrayRaw>().read_unaligned();
            assert!(header.num >= 2);
            std::ptr::copy_nonoverlapping([77.0_f32, 78.0, 79.0].as_ptr(), header.data.cast::<f32>(), 3);
        }
        Ok(())
    }
    unsafe fn caller(
        access: CoreAccess<'_>,
        object: *mut UObject,
        _: *mut UFunction,
        call: &mut NativeCall<'_>,
    ) -> RuntimeResult<()> {
        let (a, b) = COUNTS.get();
        COUNTS.set((a, b + 1));
        let input = call.value_address(CallValue::Argument(0), 0)?.address;
        let mut parameter = EMPTY;
        let signature = SIGNATURE.get().unwrap();
        // SAFETY: the callee metadata and both array regions are live.
        let property = unsafe { (*TARGET.get().cast::<UStruct>()).children.cast::<UProperty>() };
        unsafe {
            copy_array(access, property, (&raw mut parameter).cast(), input)?;
        }
        let outcome = (|| {
            let mut nested = unsafe {
                NativeCall::new(
                    &signature,
                    CallStorage { address: (&raw mut parameter).cast(), len: 16 },
                    None,
                    &[true],
                    &[],
                )?
            };
            unsafe { access.execute_script_function(object, TARGET.get(), &mut nested) }
        })();
        let cleanup = unsafe {
            access.property_value(
                Hp2ValueOperation::ValueDestroy,
                property,
                (&raw mut parameter).cast(),
                ptr::null_mut(),
                0,
                None,
            )
        };
        outcome?;
        cleanup?;
        Ok(())
    }

    #[test]
    fn dynamic_vector_array_inputs_and_locals_match_vm_across_mixed_calls() {
        let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
        let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
            .join(format!("dynamic-array-call-contract-{}", std::process::id()));
        assert!(!root.exists());
        fs::create_dir_all(root.join("System")).unwrap();
        let core = fs::read(retail.join("System/Core.u")).unwrap();
        assert_eq!(hash(&core), RETAIL_CORE_SHA);
        fs::write(root.join("System/Core.u"), core).unwrap();
        for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
            fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
        }
        let hashes = save(&root);
        let package_sha = hash(&fs::read(root.join("System/DynamicArrayCallFixture.u")).unwrap());
        let mut baseline = Vec::new();
        for mode in 0..4 {
            let owner = owner(&root);
            let access = owner.access();
            let load = |name| unsafe {
                access
                    .static_load_object(
                        access.native_class("Function").unwrap(),
                        ptr::null_mut(),
                        &text(&format!("DynamicArrayCallFixture.Suite.{name}")),
                        1,
                    )
                    .unwrap()
                    .cast::<UFunction>()
            };
            let leaf_fn = load("Leaf");
            let caller_fn = load("Caller");
            let leaf_schema = unsafe { signature(leaf_fn, true) };
            let caller_schema = unsafe { signature(caller_fn, false) };
            TARGET.set(leaf_fn);
            SIGNATURE.set(Some(leaf_schema));
            if mode != 0 {
                let descriptors = [
                    ScriptBindingDescriptor {
                        identity: "DynamicArrayCallFixture.Suite.Leaf",
                        package_sha256: package_sha,
                        body_sha256: hashes[0],
                        signature: leaf_schema,
                        receiver_fields: &[],
                        body: leaf,
                        entry: hp2_core::script_runtime::local_entry::<32, 4>,
                    },
                    ScriptBindingDescriptor {
                        identity: "DynamicArrayCallFixture.Suite.Caller",
                        package_sha256: package_sha,
                        body_sha256: hashes[1],
                        signature: caller_schema,
                        receiver_fields: &[],
                        body: caller,
                        entry: hp2_core::script_runtime::local_entry::<16, 4>,
                    },
                ];
                let catalog = CATALOG.get_or_init(|| descriptors);
                access
                    .install_compiled_scripts(match mode {
                        1 => &catalog[..1],
                        3 => &catalog[1..],
                        _ => catalog,
                    })
                    .unwrap();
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
            let guard = unsafe {
                access.install_script_scope_observer("dynamic-array-values", &[leaf_fn], scope).unwrap()
            };
            let property = unsafe { (*leaf_fn.cast::<UStruct>()).children.cast::<UProperty>() };
            let mut case = 0;
            for typed in [false, true] {
                for fail in [false, true] {
                    FAIL.set(fail);
                    COUNTS.set((0, 0));
                    SCOPES.with(|events| events.borrow_mut().clear());
                    let initial = [13.0_f32, 14.0, 15.0, 29.0, 30.0, 31.0];
                    let source = TArrayRaw { data: initial.as_ptr().cast_mut().cast(), num: 2, max: 2 };
                    let mut input = EMPTY;
                    unsafe {
                        copy_array(
                            access,
                            property,
                            (&raw mut input).cast(),
                            (&raw const source).cast_mut().cast(),
                        )
                        .unwrap();
                    }
                    let outcome = unsafe {
                        if typed {
                            let mut call = NativeCall::new(
                                &leaf_schema,
                                CallStorage { address: (&raw mut input).cast(), len: 16 },
                                None,
                                &[true],
                                &[],
                            )
                            .unwrap();
                            access.execute_script_function(object, leaf_fn, &mut call)
                        } else {
                            access.execute_event(object, caller_fn, (&raw mut input).cast(), ptr::null_mut())
                        }
                    };
                    let actual = (
                        outcome.err().map(|error| error.diagnostic().to_owned()),
                        unsafe { values(&input) },
                        SCOPES.with(|events| events.borrow().clone()),
                    );
                    fs::write(
                        root.join(format!("mode-{mode}-case-{case}.txt")),
                        format!("typed={typed} fail={fail}\n{actual:#?}\n"),
                    )
                    .unwrap();
                    assert_eq!(actual.0.is_some(), fail);
                    assert_eq!(
                        COUNTS.get(),
                        (usize::from(mode == 1 || mode == 2), usize::from(mode >= 2 && !typed))
                    );
                    assert_eq!(actual.2[0].1, [13.0, 14.0, 15.0, 29.0, 30.0, 31.0]);
                    assert_eq!(actual.2[1].1, [77.0, 78.0, 79.0, 29.0, 30.0, 31.0]);
                    assert_eq!(actual.2[1].2, [13.0, 14.0, 15.0, 29.0, 30.0, 31.0]);
                    assert_eq!(
                        actual.1,
                        if typed { vec![77.0, 78.0, 79.0, 29.0, 30.0, 31.0] } else { initial.to_vec() }
                    );
                    if mode == 0 {
                        baseline.push(actual);
                    } else {
                        assert_eq!(actual, baseline[case], "mode={mode} typed={typed} fail={fail}");
                    }
                    unsafe {
                        access
                            .property_value(
                                Hp2ValueOperation::ValueDestroy,
                                property,
                                (&raw mut input).cast(),
                                ptr::null_mut(),
                                0,
                                None,
                            )
                            .unwrap();
                    }
                    case += 1;
                }
            }
            FAIL.set(false);
            TARGET.set(ptr::null_mut());
            SIGNATURE.set(None);
            drop(guard);
            owner.shutdown().unwrap();
        }
    }
}
