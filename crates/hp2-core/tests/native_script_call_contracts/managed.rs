//! Saved-package FString ownership through VM/native callers, including errors.
use super::*;

#[path = "managed/lvalue_return.rs"]
mod lvalue_return;
#[path = "managed/no_write_return.rs"]
mod no_write_return;
#[path = "managed/operand_forwarding.rs"]
mod operand_forwarding;
#[path = "managed/output_only_return.rs"]
mod output_only_return;
#[path = "return_forwarding.rs"]
mod return_forwarding;
#[path = "return_object.rs"]
mod return_object;
#[path = "return_vector.rs"]
mod return_vector;

const PREFIX: &str = "ManagedCallFixture.Suite";
const INPUT: [u32; 4] = [0x03a9, 0, 0x732b, 0];
const AFTER: [u32; 6] = [65, 70, 84, 69, 82, 0];
const EMPTY: TArrayRaw = TArrayRaw { data: ptr::null_mut(), num: 0, max: 0 };
static LEAF_FIELDS: OnceLock<[ScriptFieldDescriptor; 3]> = OnceLock::new();
static CALLER_FIELDS: OnceLock<[ScriptFieldDescriptor; 2]> = OnceLock::new();
static IGNORE_FIELDS: OnceLock<[ScriptFieldDescriptor; 1]> = OnceLock::new();
static MANAGED_CATALOG: OnceLock<[ScriptBindingDescriptor; 3]> = OnceLock::new();
static AOT_MANAGED_CATALOG: OnceLock<[ScriptBindingDescriptor; 3]> = OnceLock::new();
/// Scope label and the string elements observed at that scope.
type ScopeEvent = (&'static str, Vec<Vec<u32>>);

thread_local! {
    static LEAF: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static IGNORED: Cell<*mut UFunction> = const { Cell::new(ptr::null_mut()) };
    static SENTINEL: Cell<i32> = const { Cell::new(-1) };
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
            (*property).offset = i32::try_from(index * 16).unwrap();
            (*property).array_dim = 1;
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
        (*function).parms_size = if returns { 32 } else { 16 };
        (*function).return_value_offset = if returns { 16 } else { u16::MAX };
        (*function.cast::<UStruct>()).properties_size = if local {
            48
        } else if returns {
            32
        } else {
            16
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
fn save_managed_fixture(root: &Path) -> [[u8; 32]; 3] {
    let source = owner(root);
    let access = source.access();
    // SAFETY: canonical public source graph, retained through save and script detachment.
    unsafe {
        let package = access
            .construct_object(
                access.native_class("Package").unwrap(),
                ptr::null_mut(),
                access.intern_str("ManagedCallFixture", FindName::Add).unwrap(),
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
        variable(&mut leaf_code, input);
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
                .save_package(package, suite.cast(), 4, &root.join("System/ManagedCallFixture.u"), None)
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
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    params: *const u8,
    size: usize,
    phase: ScriptScopePhase,
) -> RuntimeResult<()> {
    assert_eq!(size, 32);
    let label = match phase {
        ScriptScopePhase::Enter => "enter",
        ScriptScopePhase::Exit { succeeded: true } => "exit-ok",
        ScriptScopePhase::Exit { succeeded: false } => "exit-error",
    };
    // SAFETY: this leaf's complete canonical local allocation contains three initialized FStrings.
    let values = (0..3).map(|index| unsafe { units(params.add(index * 16).cast()) }).collect();
    SCOPES.with(|events| events.borrow_mut().push((label, values)));
    if label == "exit-ok" {
        access.collect_garbage(0, 0, &|_| Ok(()))?;
        assert!(access.object_at(SENTINEL.get()).is_null(), "collection reclaimed the unrooted sentinel");
    }
    if label == "exit-ok" && FAIL.get() {
        return Err(RuntimeError::new("managed fixture exit error"));
    }
    Ok(())
}
unsafe fn leaf_body(
    access: CoreAccess<'_>,
    _: *mut UObject,
    _: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let (leaf, caller) = COUNTS.get();
    COUNTS.set((leaf + 1, caller));
    let input = call.value_address(CallValue::Argument(0), 0)?.address.cast::<TArrayRaw>();
    let saved = call.value_address(CallValue::Local(2), 0)?.address.cast::<TArrayRaw>();
    let result = call.value_address(CallValue::Return, 0)?.address.cast::<TArrayRaw>();
    // SAFETY: locals/prefix own canonical values; an output-only return is first constructed.
    unsafe {
        access.copy_owned_fstring(saved, input)?;
        access.assign_fstring(input, &AFTER)?;
        if !call.return_is_initialized() {
            result.write_unaligned(EMPTY);
        }
        access.copy_owned_fstring(result, saved)?;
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
    let mut parameters = [EMPTY, EMPTY];
    let mut ignored_return = EMPTY;
    let signature = LEAF_SIGNATURE.get().expect("leaf schema installed");
    let input = call.value_address(CallValue::Argument(0), 0)?.address;
    // Nested ignored results still have a distinct constructed destination;
    // None would instead select the callee's reflected return-prefix slot.
    let result = if function == IGNORED.get() {
        Some(CallStorage { address: (&raw mut ignored_return).cast(), len: 16 })
    } else {
        let address = call.value_address(CallValue::Return, 0)?.address;
        // SAFETY: publish the empty initialized destination before collecting nested calls.
        if !call.return_is_initialized() {
            unsafe {
                address.cast::<TArrayRaw>().write_unaligned(EMPTY);
                call.mark_return_initialized();
            }
        }
        Some(CallStorage { address, len: 16 })
    };
    // SAFETY: independent owned input copy and pinned canonical FString slots outlive the nested call.
    unsafe {
        access.copy_owned_fstring(&raw mut parameters[0], input.cast())?;
    }
    let destinations =
        [OutDestination { argument: 0, storage: CallStorage { address: input, len: 16 }, bit_mask: 0 }];
    let execution = (|| {
        let mut nested = unsafe {
            NativeCall::new(
                &signature,
                CallStorage { address: parameters.as_mut_ptr().cast(), len: 32 },
                result,
                &[true],
                &destinations,
            )?
        };
        unsafe { access.execute_script_function(object, LEAF.get(), &mut nested) }
    })();
    // Release both the changed input and any ignored return even on scope failure.
    let first = unsafe { access.destroy_owned_fstring(&raw mut parameters[0]) };
    let second = unsafe { access.destroy_owned_fstring(&raw mut parameters[1]) };
    let third = unsafe { access.destroy_owned_fstring(&raw mut ignored_return) };
    execution?;
    first?;
    second?;
    third
}

/// The generated-call shape: construct only Leaf's 32-byte parameter prefix, pass the
/// caller's FString by out reference, and independently receive its managed return.
unsafe fn aot_caller_body(
    access: CoreAccess<'_>,
    object: *mut UObject,
    function: *mut UFunction,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    use hp2_core::script_aot::{Frame, Slot, rd_str};
    let (leaf, caller) = COUNTS.get();
    COUNTS.set((leaf, caller + 1));
    unsafe {
        let f = Frame::enter(access, object, function, call);
        f.step()?;
        let target = f.resolve_exact(object, "ManagedCallFixture.Suite.Leaf")?;
        let input = f.lv(f.local(0), "Input", 0);
        if function == IGNORED.get() {
            let _ = f.invoke::<_, 32, 16>(
                target,
                object,
                1,
                12,
                None,
                |args| args.out(Slot::Str, input),
                |address, _| rd_str(address),
            )?;
            f.step()?;
            Ok(())
        } else {
            f.invoke_return::<32, 16>(target, object, 1, 12, None, |args| args.out(Slot::Str, input))
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Route {
    LeafIgnored,
    LeafSeparate,
    Caller,
    Ignored,
    Typed,
}
#[derive(Debug, PartialEq)]
struct Outcome {
    error: Option<Vec<u32>>,
    events: Vec<&'static str>,
    values: Vec<Vec<u32>>,
    scopes: Vec<(&'static str, Vec<Vec<u32>>)>,
}

#[test]
fn managed_prefix_locals_returns_and_failed_nested_copyback_match_vm() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail root"));
    let root = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("artifact directory"))
        .join(format!("managed-call-contract-{}", std::process::id()));
    assert!(!root.exists());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!(hash(&core), RETAIL_CORE_SHA);
    fs::write(root.join("System/Core.u"), core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let body_hashes = save_managed_fixture(&root);
    let package_sha = hash(&fs::read(root.join("System/ManagedCallFixture.u")).unwrap());
    let mut reference = Vec::new();
    for mode in 0..6 {
        // VM, mixed/manual native, and generated Frame caller with VM/native leaf.
        let owner = owner(&root);
        let access = owner.access();
        let leaf = load(access, "Leaf");
        let caller = load(access, "Caller");
        let ignored = load(access, "Ignored");
        let leaf_schema = schema(
            leaf,
            [
                "ManagedCallFixture.Suite.Leaf.Input",
                "ManagedCallFixture.Suite.Leaf.ReturnValue",
                "ManagedCallFixture.Suite.Leaf.Saved",
            ],
            &LEAF_FIELDS,
        );
        let caller_schema = schema(
            caller,
            ["ManagedCallFixture.Suite.Caller.Input", "ManagedCallFixture.Suite.Caller.ReturnValue"],
            &CALLER_FIELDS,
        );
        let ignored_schema = schema(ignored, ["ManagedCallFixture.Suite.Ignored.Input"], &IGNORE_FIELDS);
        assert_eq!((leaf_schema.properties_size, leaf_schema.properties_align), (48, 4));
        assert_eq!((caller_schema.properties_size, caller_schema.properties_align), (32, 4));
        assert_eq!((ignored_schema.properties_size, ignored_schema.properties_align), (16, 4));
        LEAF.set(leaf);
        IGNORED.set(ignored);
        LEAF_SIGNATURE.set(Some(leaf_schema));
        if mode != 0 {
            let mut descriptors = [
                ScriptBindingDescriptor {
                    identity: "ManagedCallFixture.Suite.Leaf",
                    package_sha256: package_sha,
                    body_sha256: body_hashes[0],
                    signature: leaf_schema,
                    receiver_fields: &[],
                    body: leaf_body,
                    entry: hp2_core::script_runtime::local_entry::<48, 4>,
                },
                ScriptBindingDescriptor {
                    identity: "ManagedCallFixture.Suite.Caller",
                    package_sha256: package_sha,
                    body_sha256: body_hashes[1],
                    signature: caller_schema,
                    receiver_fields: &[],
                    body: caller_body,
                    entry: hp2_core::script_runtime::local_entry::<32, 4>,
                },
                ScriptBindingDescriptor {
                    identity: "ManagedCallFixture.Suite.Ignored",
                    package_sha256: package_sha,
                    body_sha256: body_hashes[2],
                    signature: ignored_schema,
                    receiver_fields: &[],
                    body: caller_body,
                    entry: hp2_core::script_runtime::local_entry::<16, 4>,
                },
            ];
            let catalog = if mode >= 4 {
                descriptors[1].body = aot_caller_body;
                descriptors[2].body = aot_caller_body;
                AOT_MANAGED_CATALOG.get_or_init(|| descriptors)
            } else {
                MANAGED_CATALOG.get_or_init(|| descriptors)
            };
            access
                .install_compiled_scripts(match mode {
                    1 => &catalog[..1],
                    3 | 4 => &catalog[1..],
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
        unsafe {
            for rooted in [object, leaf.cast(), caller.cast(), ignored.cast()] {
                access.add_root(rooted);
            }
        }
        let guard =
            unsafe { access.install_script_scope_observer("managed-values", &[leaf], scope).unwrap() };
        let mut case = 0;
        for route in [Route::LeafIgnored, Route::LeafSeparate, Route::Caller, Route::Ignored, Route::Typed] {
            for fail in [false, true] {
                FAIL.set(fail);
                COUNTS.set((0, 0));
                SCOPES.with(|events| events.borrow_mut().clear());
                let sentinel = unsafe {
                    access
                        .construct_object(
                            access.native_class("Object").unwrap(),
                            access.transient_package(),
                            0,
                            0,
                            ptr::null_mut(),
                        )
                        .unwrap()
                };
                SENTINEL.set(unsafe { (*sentinel).index });
                let mut parameters = [EMPTY, EMPTY];
                let mut result = EMPTY;
                let mut destination = EMPTY;
                // Use a counted value containing embedded NUL and non-ASCII units.
                let source = TArrayRaw { data: INPUT.as_ptr().cast_mut().cast(), num: 4, max: 4 };
                unsafe {
                    access.copy_owned_fstring(&raw mut parameters[0], &source).unwrap();
                }
                if matches!(route, Route::Caller) {
                    unsafe {
                        access.assign_fstring(&raw mut result, &text("OLD")).unwrap();
                    }
                }
                if matches!(route, Route::LeafSeparate) {
                    unsafe {
                        access.assign_fstring(&raw mut parameters[1], &text("PREFIX")).unwrap();
                    }
                }
                if matches!(route, Route::Typed) {
                    unsafe {
                        access.assign_fstring(&raw mut result, &text("OLD")).unwrap();
                        access.assign_fstring(&raw mut destination, &text("DEST")).unwrap();
                    }
                }
                let outcome = unsafe {
                    if matches!(route, Route::Typed) {
                        let destinations = [OutDestination {
                            argument: 0,
                            storage: CallStorage { address: (&raw mut destination).cast(), len: 16 },
                            bit_mask: 0,
                        }];
                        let mut call = NativeCall::new(
                            &leaf_schema,
                            CallStorage { address: parameters.as_mut_ptr().cast(), len: 32 },
                            Some(CallStorage { address: (&raw mut result).cast(), len: 16 }),
                            &[true],
                            &destinations,
                        )
                        .unwrap();
                        access.execute_script_function(object, leaf, &mut call)
                    } else {
                        let function = match route {
                            Route::Caller => caller,
                            Route::Ignored => ignored,
                            _ => leaf,
                        };
                        let separate = !matches!(route, Route::LeafIgnored | Route::Ignored);
                        access.execute_event(
                            object,
                            function,
                            parameters.as_mut_ptr().cast(),
                            if separate { (&raw mut result).cast() } else { ptr::null_mut() },
                        )
                    }
                };
                assert_eq!(outcome.is_err(), fail, "{mode} {route:?}");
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
                        vec![
                            units(&parameters[0]),
                            units(&parameters[1]),
                            units(&result),
                            units(&destination),
                        ]
                    },
                    scopes: SCOPES.with(|events| events.borrow().clone()),
                };
                assert_eq!(
                    COUNTS.get(),
                    (
                        usize::from(mode == 1 || mode == 2 || mode == 5),
                        usize::from(mode >= 2 && matches!(route, Route::Caller | Route::Ignored))
                    )
                );
                assert_eq!(actual.scopes[0].1[0], INPUT, "callee receives all counted units");
                assert_eq!(
                    actual.scopes[1].1[2], INPUT,
                    "local retains its independent copy after argument replacement"
                );
                assert_eq!(actual.scopes[1].1[0], AFTER);
                fs::write(
                    root.join(format!("mode-{mode}-case-{case}.txt")),
                    format!("{route:?} fail={fail}\n{actual:#?}\n"),
                )
                .unwrap();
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
                    access.destroy_owned_fstring(&raw mut result).unwrap();
                    access.destroy_owned_fstring(&raw mut destination).unwrap();
                }
                case += 1;
            }
        }
        FAIL.set(false);
        LEAF.set(ptr::null_mut());
        IGNORED.set(ptr::null_mut());
        LEAF_SIGNATURE.set(None);
        drop(guard);
        for rooted in [object, leaf.cast(), caller.cast(), ignored.cast()] {
            access.remove_root(rooted);
        }
        owner.shutdown().unwrap();
    }
}
