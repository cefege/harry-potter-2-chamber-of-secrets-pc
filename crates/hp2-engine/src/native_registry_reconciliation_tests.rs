//! G8 integration: retail-backed reconciliation of the WHOLE native registry (Engine half).
//!
//! Invariant: every `FUNC_NATIVE` function declared by the frozen retail packages resolves to
//! exactly one backend, that backend is frame-free, and the only natives for which that is not
//! true are the explicitly enumerated, justified [`UNBOUND_RETAIL_DECLARATIONS`].
//!
//! The retail packages are loaded through the production `EngineOwner::new` (production script
//! bindings, all registered frame-free catalogs). Every native declaration of all eleven packages
//! is then enumerated from the loaded object table and *probed through the compiled-caller
//! entry*, `CoreAccess::execute_script_function`, with a deliberately mismatched scalar-only
//! signature. That entry reads the function's one canonical `OwnedFunctionRecord` binding, which
//! interpreted callers share, and rejects before any handler runs:
//!
//! * a frame-free binding reports `native callback parameter ABI mismatch`;
//! * an absent binding reports `Core native function has no Rust binding: <owner>.<function>`.
//!
//! Engine specs are additionally resolved with an independent reference of the documented
//! nearest-declaring-ancestor rule so ties, orphans and unmatched specs are visible, and indexed
//! specs are checked against the interpreted opcode route (`effective_frame_free_native_is`).
//! Core's private table is reconciled by the matching hp2-core test, which reads the bindings
//! directly. Both parts of CTest `native_frame_free_registry_reconciliation` emit JSON beneath
//! `HP2_ARTIFACT_DIR`.
//!
//! The same CTest also checks abstract construction rejection and correct-signature
//! calls to the two unbound Core natives, using a live instance in non-editor mode.
//! Rejection must preserve the caller's arguments, return value and INI files.
use crate::EngineOwner;
use crate::engine_vm_native::ENGINE_FRAME_FREE_CATALOGS;
use crate::script_layout::discover_classes;
use hp2_abi::engine::generated::{self, UField, UFunction, UObject};
use hp2_core::canonical_vm_native::FrameFreeNativeSpec;
use hp2_core::core_access::{CoreAccess, CoreOptions, CoreProcessMode, RuntimeResult};
use hp2_core::core_native_catalog;
use hp2_core::script_binding::ScriptSignature;
use hp2_core::script_call::{CallStorage, NativeCall};
use hp2_core::sha256::{self, Sha256Context};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    mem::MaybeUninit,
    path::{Path, PathBuf},
    ptr,
};

const FUNC_NATIVE: u32 = 0x400;
const CPF_PARM: u64 = 0x80;
const CPF_RETURN: u64 = 0x400;
const FRAME_FREE_MESSAGE: &str = "native callback parameter ABI mismatch";
const MISSING_BINDING_MESSAGE: &str = "Core native function has no Rust binding";

fn missing_binding_message(identity: &str) -> String {
    let (owner, name) = identity.rsplit_once('.').expect("qualified function identity");
    let owner = owner.rsplit('.').next().expect("declaring class");
    format!("{MISSING_BINDING_MESSAGE}: {owner}.{name}")
}

/// Retail declarations that are deliberately NOT frame-free, with the reason each is unbound.
///
/// Every entry is a reflected `FUNC_NATIVE` function that no registry slot implements, so a
/// call to it fails with the native-adapter diagnostic before any effect; none has a frame
/// implementation either. Nothing else may be absent from the frame-free registry.
const UNBOUND_RETAIL_DECLARATIONS: [(&str, &str); 15] = [
    // Declared with i_native 0 (name-bound); the only descriptors with these names carry
    // separate numeric indices 1030 / 543 that the retail declarations do not use, so no
    // retail call can reach them. Category: orphan numeric descriptor, unbound declaration.
    ("Core.Object.OrthoRotation", "orphan-numeric-descriptor"),
    ("Core.Object.ResetConfig", "orphan-numeric-descriptor"),
    // Editor.BrushBuilder is the Editor's brush-construction API: all thirteen are zero-index
    // name-bound natives and no Rust descriptor of any kind exists for them (the Editor is not
    // part of the shipped game). Category: no live descriptor.
    ("Editor.BrushBuilder.BeginBrush", "no-live-descriptor"),
    ("Editor.BrushBuilder.BadParameters", "no-live-descriptor"),
    ("Editor.BrushBuilder.EndBrush", "no-live-descriptor"),
    ("Editor.BrushBuilder.GetPolyCount", "no-live-descriptor"),
    ("Editor.BrushBuilder.GetVertex", "no-live-descriptor"),
    ("Editor.BrushBuilder.GetVertexCount", "no-live-descriptor"),
    ("Editor.BrushBuilder.Poly3i", "no-live-descriptor"),
    ("Editor.BrushBuilder.Poly4i", "no-live-descriptor"),
    ("Editor.BrushBuilder.PolyBegin", "no-live-descriptor"),
    ("Editor.BrushBuilder.PolyEnd", "no-live-descriptor"),
    ("Editor.BrushBuilder.Polyi", "no-live-descriptor"),
    ("Editor.BrushBuilder.Vertex3f", "no-live-descriptor"),
    ("Editor.BrushBuilder.Vertexv", "no-live-descriptor"),
];

/// Frozen retail declaration counts per package.
const DECLARED_NATIVES: [(&str, usize); 3] = [("Core", 157), ("Engine", 163), ("Editor", 13)];

/// Latent poll identities with no `UFunction`: `latent_poll::poll` owns each directly (S1 removed
/// their frame entries). They are registry slots of the map's 428 but not declarations.
const LATENT_POLL_INDICES: [i32; 10] = [
    generated::EPOLL_Sleep,
    generated::EPOLL_FinishAnim,
    generated::EPOLL_FinishInterpolation,
    generated::AI_PollMoveTo,
    generated::AI_PollMoveToward,
    generated::AI_PollStrafeTo,
    generated::AI_PollStrafeFacing,
    generated::AI_PollTurnTo,
    generated::AI_PollTurnToward,
    generated::AI_PollWaitForLanding,
];

/// Numeric Core descriptors that no retail declaration reaches through its own index.
/// `Normalize` is declared with i_native 0 and bound by name; its 1031 alias is frame-shaped.
const ORPHAN_OR_ALIAS_OPCODES: [i32; 3] = [543, 1030, 1031];

fn output(_: CoreAccess<'_>, _: i32, _: &[u32]) -> RuntimeResult<()> {
    Ok(())
}

fn hash(bytes: &[u8]) -> String {
    let mut context = MaybeUninit::<Sha256Context>::uninit();
    let mut digest = [0u8; 32];
    // SAFETY: init initializes the context; the checked length fits the API.
    unsafe {
        sha256::init(context.as_mut_ptr());
        sha256::update(context.as_mut_ptr(), bytes.as_ptr(), bytes.len().try_into().unwrap());
        sha256::final_digest(digest.as_mut_ptr(), context.as_mut_ptr());
    }
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn copy_tree(source: &Path, destination: &Path) {
    fs::create_dir_all(destination).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target = destination.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn string(units: &[u32]) -> String {
    units.iter().filter_map(|unit| char::from_u32(*unit)).collect()
}

fn json_text(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// One retail `FUNC_NATIVE` declaration.
struct Native {
    path: String,
    package: String,
    owner_path: String,
    name: String,
    index: u16,
    function: *mut UFunction,
    owner: *mut UObject,
    signature: &'static ScriptSignature,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    FrameFree,
    NotFrameFree,
}

/// The Engine spec that the documented nearest-ancestor rule selects, and every rival at the
/// same minimal distance.
struct Resolution {
    winner: Option<(&'static FrameFreeNativeSpec, usize)>,
    ties: usize,
}

unsafe fn class_distance(from: *mut UObject, ancestor: *mut UObject) -> Option<usize> {
    let mut node = from;
    let mut distance = 0usize;
    while !node.is_null() {
        if node == ancestor {
            return Some(distance);
        }
        // SAFETY: the node is a canonical loaded class; super_field is its parent link.
        node = unsafe { (*node.cast::<UField>()).super_field.cast() };
        distance += 1;
    }
    None
}

unsafe fn resolve_engine_spec(access: CoreAccess<'_>, native: &Native) -> Resolution {
    let wanted = (native.index != 0).then_some(native.index);
    let mut best: Option<(&'static FrameFreeNativeSpec, usize)> = None;
    let mut ties = 0usize;
    for catalog in ENGINE_FRAME_FREE_CATALOGS {
        for spec in catalog {
            if spec.native_index != wanted || !spec.function_name.eq_ignore_ascii_case(&native.name) {
                continue;
            }
            let class = access
                .native_class(spec.class_name)
                .unwrap_or_else(|error| panic!("{}: {error:?}", spec.class_name));
            // SAFETY: both records are canonical loaded classes.
            let Some(distance) = (unsafe { class_distance(native.owner, class.cast()) }) else { continue };
            match best {
                Some((_, nearest)) if distance > nearest => {}
                Some((_, nearest)) if distance == nearest => ties += 1,
                _ => {
                    best = Some((spec, distance));
                    ties = 0;
                }
            }
        }
    }
    Resolution { winner: best, ties }
}

fn is_scalar(field: &hp2_core::script_binding::ScriptFieldDescriptor) -> bool {
    matches!(
        field.kind,
        "Core.IntProperty"
            | "Core.FloatProperty"
            | "Core.BoolProperty"
            | "Core.ByteProperty"
            | "Core.NameProperty"
    ) && field.array_dim == 1
}

/// Calls `native.function` through the compiled-caller entry with `probe`'s signature. The
/// call can only fail: the binding kind is checked first and the ABI comparison precedes every
/// handler, so no native effect runs. Any other outcome is a test failure.
unsafe fn probe_backend(access: CoreAccess<'_>, native: &Native, probe: &'static ScriptSignature) -> Backend {
    assert_ne!(
        (probe.parms_size, probe.num_parms, probe.return_value_offset),
        (native.signature.parms_size, native.signature.num_parms, native.signature.return_value_offset),
        "{}: the probe signature must differ from the target so no handler can run",
        native.path
    );
    let arguments = probe
        .fields
        .iter()
        .filter(|field| field.property_flags & CPF_PARM != 0 && field.property_flags & CPF_RETURN == 0)
        .count();
    let presence = vec![true; arguments];
    let words = probe.properties_size.div_ceil(16).max(1);
    let mut storage = vec![0u128; words];
    let parameters = CallStorage { address: storage.as_mut_ptr().cast(), len: words * 16 };
    // SAFETY: zeroed storage is a valid value of every scalar probe property.
    let mut call = unsafe { NativeCall::new(probe, parameters, None, &presence, &[]) }
        .unwrap_or_else(|error| panic!("{}: probe call: {error:?}", native.path));
    // SAFETY: the owner class and function are canonical loaded records.
    let outcome = unsafe { access.execute_script_function(native.owner, native.function, &mut call) };
    let error = outcome.expect_err("a mismatched probe can never complete a native call");
    let message = string(error.diagnostic());
    if message.contains(FRAME_FREE_MESSAGE) {
        Backend::FrameFree
    } else if message == missing_binding_message(&native.path) {
        Backend::NotFrameFree
    } else {
        panic!("{}: unexpected probe diagnostic: {message}", native.path)
    }
}

#[test]
#[ignore = "requires frozen retail data (HP2_TEST_DATA_ROOT) and HP2_ARTIFACT_DIR"]
fn native_frame_free_registry_reconciliation_engine() {
    let data = PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("explicit retail data root"));
    let artifacts = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifact directory"));
    let root = artifacts.join(format!("native-registry-reconciliation-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    copy_tree(&data.join("System"), &root.join("System"));
    let mut package_identities = Vec::new();
    for (name, length, expected) in [
        ("Core.u", 61684, Some("c480e9a6d7afb8f300c581e79459e28d8611685b8327848898246b056d333d9b")),
        ("Engine.u", 1470047, Some("e6e8f3c3e6e346bd53008e89f1706d7a4719317a34ddfb90d73040abcf5fc29c")),
    ] {
        let bytes = fs::read(root.join("System").join(name)).unwrap();
        assert_eq!(bytes.len(), length, "{name} size");
        assert_eq!(Some(hash(&bytes).as_str()), expected, "{name} frozen SHA-256");
    }
    for dir in ["Maps", "Textures", "Sounds", "Music"] {
        let source = data.join(dir);
        if source.is_dir() {
            crate::fixture_assets::stage(fs::canonicalize(source).unwrap(), root.join(dir)).unwrap();
        }
    }
    let owner = EngineOwner::new(CoreOptions {
        content_profile: None,
        data_root: root.clone(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output,
        log_file: None,
    })
    .unwrap();
    let a = owner.access();
    a.set_process_mode(CoreProcessMode {
        is_client: true,
        is_server: true,
        is_editor: true,
        is_scriptable: true,
        lazy_load: false,
    });
    a.set_no_gc(1);
    assert_eq!(size_of::<*mut UObject>(), 8, "this witness requires the 64-bit retail ABI");

    // Load every class of every code-bearing retail package.
    let classes = discover_classes(&root.join("System")).unwrap();
    let mut packages: Vec<PathBuf> = classes.iter().map(|class| class.package_path.clone()).collect();
    packages.sort_by_key(|path| (path.file_name().is_none_or(|name| name != "Engine.u"), path.clone()));
    packages.dedup();
    let class_base = a.native_class("Object").unwrap();
    // SAFETY: records belong to this live owner; GC is disabled for the enumeration.
    unsafe {
        for package in &packages {
            let name = package.file_stem().unwrap().to_str().unwrap().to_owned();
            if name != "Core" {
                a.load_package(&root.join("System").join(package), 1)
                    .unwrap_or_else(|error| panic!("{name}: {error:?}"));
            }
            let bytes = fs::read(root.join("System").join(package)).unwrap();
            package_identities.push((package.display().to_string(), bytes.len(), hash(&bytes)));
        }
        for class in &classes {
            a.static_load_class(class_base, ptr::null_mut(), &class.identity, 1)
                .unwrap_or_else(|error| panic!("{}: {error:?}", string(&class.identity)));
        }
    }

    // Enumerate every reflected FUNC_NATIVE declaration.
    let function_class = a.native_class("Function").unwrap();
    let mut natives: Vec<Native> = Vec::new();
    // SAFETY: the object table is stable while GC is disabled and no script runs.
    unsafe {
        for at in 0..a.object_count() {
            let object = a.object_at(at);
            if object.is_null() || !hp2_core::object_model::is_a(object.cast(), function_class.cast()) {
                continue;
            }
            let function = object.cast::<UFunction>();
            if (*function).function_flags & FUNC_NATIVE == 0 {
                continue;
            }
            let path = string(&a.object_path_text(object).unwrap());
            let (owner_path, name) =
                path.rsplit_once('.').map(|(o, n)| (o.to_owned(), n.to_owned())).unwrap();
            natives.push(Native {
                package: path.split('.').next().unwrap().to_owned(),
                path,
                owner_path,
                name,
                index: (*function).i_native,
                function,
                owner: (*object).outer.cast(),
                signature: a.reflected_script_signature(function).unwrap_or_else(|error| panic!("{error:?}")),
            });
        }
    }
    natives.sort_by(|left, right| left.path.cmp(&right.path));
    let mut declared: BTreeMap<&str, usize> = BTreeMap::new();
    for native in &natives {
        *declared.entry(native.package.as_str()).or_default() += 1;
    }
    for (package, expected) in DECLARED_NATIVES {
        assert_eq!(declared.get(package), Some(&expected), "{package} frozen native declaration count");
    }
    assert_eq!(
        natives.len(),
        DECLARED_NATIVES.iter().map(|(_, count)| count).sum::<usize>(),
        "natives are declared only by Core, Engine and Editor: {declared:?}"
    );
    assert_eq!(natives.len(), 333, "frozen declaration total");
    let mut paths = natives.iter().map(|native| native.path.as_str()).collect::<Vec<_>>();
    paths.dedup();
    assert_eq!(paths.len(), natives.len(), "native declaration paths are unique");

    // Two scalar-only probe signatures with different parameter counts.
    let scalar_probe = |parms: u8| {
        natives
            .iter()
            .filter(|native| {
                native.package == "Core"
                    && native.signature.num_parms == parms
                    && native.signature.fields.iter().all(is_scalar)
            })
            .map(|native| native.signature)
            .next()
            .unwrap_or_else(|| panic!("a scalar-only Core native with {parms} parameters"))
    };
    let probes = [scalar_probe(2), scalar_probe(3)];

    // Probe the compiled-caller binding of every declaration.
    let unbound_allow: BTreeMap<&str, &str> = UNBOUND_RETAIL_DECLARATIONS.into_iter().collect();
    let mut backends = Vec::new();
    for native in &natives {
        let probe =
            probes.iter().copied().find(|probe| probe.num_parms != native.signature.num_parms).unwrap();
        // SAFETY: canonical records of the live owner; the probe call cannot run a handler.
        backends.push(unsafe { probe_backend(a, native, probe) });
    }
    let not_frame_free: Vec<&str> = natives
        .iter()
        .zip(&backends)
        .filter(|(_, backend)| **backend == Backend::NotFrameFree)
        .map(|(native, _)| native.path.as_str())
        .collect();
    let mut expected_unbound: Vec<&str> = unbound_allow.keys().copied().collect();
    expected_unbound.sort_unstable();
    assert_eq!(
        not_frame_free, expected_unbound,
        "the only non-frame-free retail natives are the enumerated allow-list"
    );
    let frame_free = natives.len() - not_frame_free.len();
    assert_eq!(frame_free, 318, "frame-free declarations (333 - 15 unbound)");

    // Engine spec reconciliation: one winner per declaration, no ties, every spec used once.
    let catalog_sizes: Vec<usize> = ENGINE_FRAME_FREE_CATALOGS.iter().map(|catalog| catalog.len()).collect();
    let engine_specs: usize = catalog_sizes.iter().sum();
    let mut usage: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    let mut resolutions: BTreeMap<&str, Option<&'static FrameFreeNativeSpec>> = BTreeMap::new();
    let mut ties = Vec::new();
    for native in &natives {
        // SAFETY: canonical loaded classes.
        let resolution = unsafe { resolve_engine_spec(a, native) };
        if resolution.ties != 0 {
            ties.push(native.path.as_str());
        }
        if native.package == "Engine" {
            let (spec, _) =
                resolution.winner.unwrap_or_else(|| panic!("{}: no Engine frame-free spec", native.path));
            usage.entry(ptr::from_ref(spec) as usize).or_default().push(native.path.as_str());
        } else {
            assert!(
                resolution.winner.is_none(),
                "{}: an Engine spec must not claim a {} native",
                native.path,
                native.package
            );
        }
        resolutions.insert(native.path.as_str(), resolution.winner.map(|(spec, _)| spec));
    }
    assert!(ties.is_empty(), "equal-distance rival specs would rely on registration order: {ties:?}");
    let unused: Vec<String> = ENGINE_FRAME_FREE_CATALOGS
        .iter()
        .flat_map(|catalog| catalog.iter())
        .filter(|spec| !usage.contains_key(&(ptr::from_ref(*spec) as usize)))
        .map(|spec| format!("{}.{}", spec.class_name, spec.function_name))
        .collect();
    assert!(unused.is_empty(), "Engine specs without a retail declaration: {unused:?}");
    let shared: Vec<(&str, &Vec<&str>)> =
        usage.values().filter(|users| users.len() != 1).map(|users| (users[0], users)).collect();
    assert!(shared.is_empty(), "each Engine spec binds exactly one declaration: {shared:?}");
    assert_eq!(engine_specs, 163, "Engine frame-free specs equal Engine's declarations");

    // The interpreted opcode route must agree for every indexed Engine spec.
    let mut indexed = 0usize;
    for catalog in ENGINE_FRAME_FREE_CATALOGS {
        for spec in catalog {
            let Some(index) = spec.native_index else { continue };
            indexed += 1;
            assert!(
                a.effective_frame_free_native_is(index, spec),
                "{}.{} owns opcode {index}",
                spec.class_name,
                spec.function_name
            );
            assert!(
                core_native_catalog::by_opcode(i32::from(index)).is_none(),
                "{index} is also a Core opcode"
            );
        }
    }

    // ConsoleCommand: one declaration per class with its own spec; each resolves to its own entry.
    let console_commands: Vec<(String, String)> = natives
        .iter()
        .filter(|native| native.name == "ConsoleCommand")
        .map(|native| {
            let spec = resolutions[native.path.as_str()].expect("ConsoleCommand has a spec");
            (native.path.clone(), format!("{}.{}", spec.class_name, spec.function_name))
        })
        .collect();
    assert!(
        console_commands.len() >= 2,
        "retail declares ConsoleCommand in several classes: {console_commands:?}"
    );

    // Latent poll slots: owned by latent_poll::poll; no UFunction, descriptor, spec or table entry.
    for poll in LATENT_POLL_INDICES {
        let index = u16::try_from(poll).unwrap();
        assert!(natives.iter().all(|native| native.index != index), "poll {poll} has no declaration");
        assert!(core_native_catalog::by_opcode(poll).is_none(), "poll {poll} is not a Core descriptor");
        assert!(
            ENGINE_FRAME_FREE_CATALOGS
                .iter()
                .all(|catalog| catalog.iter().all(|spec| spec.native_index != Some(index))),
            "poll {poll} has no frame-free spec"
        );
    }

    // Core descriptor accounting from public data.
    let descriptors: Vec<_> = core_native_catalog::iter().collect();
    let declared_core: BTreeMap<u16, &str> = natives
        .iter()
        .filter(|native| native.package == "Core" && native.index != 0)
        .map(|native| (native.index, native.path.as_str()))
        .collect();
    let opcode_only: Vec<_> = descriptors
        .iter()
        .filter(|spec| {
            spec.opcode.is_some_and(|op| {
                !ORPHAN_OR_ALIAS_OPCODES.contains(&op)
                    && !declared_core.contains_key(&u16::try_from(op).unwrap())
            })
        })
        .collect();
    let indexed_declared = descriptors
        .iter()
        .filter(|spec| spec.opcode.is_some_and(|op| declared_core.contains_key(&u16::try_from(op).unwrap())))
        .count();
    let named = descriptors.iter().filter(|spec| spec.opcode.is_none()).count();
    assert_eq!(descriptors.len(), 255, "Core descriptors");
    assert_eq!(opcode_only.len(), 98, "opcode-only Core descriptors");
    assert_eq!(indexed_declared, 146, "Core descriptors reached by a declared index");
    assert_eq!(named, 8, "name-only Core descriptors");
    assert_eq!(declared_core.len(), 146, "Core natives declared with a numeric index");
    for op in ORPHAN_OR_ALIAS_OPCODES {
        assert!(core_native_catalog::by_opcode(op).is_some(), "descriptor {op}");
        assert!(
            !declared_core.contains_key(&u16::try_from(op).unwrap()),
            "{op} is not a retail declaration index"
        );
    }
    let slots = descriptors.len() + engine_specs + LATENT_POLL_INDICES.len();
    assert_eq!(slots, 428, "adapter-map registry slots = Core descriptors + Engine specs + retired polls");

    // Report.
    let mut json = String::from("{\n  \"kind\": \"native_frame_free_registry_reconciliation_engine\",\n");
    json.push_str("  \"input\": {\"core_u_sha256\": \"c480e9a6d7afb8f300c581e79459e28d8611685b8327848898246b056d333d9b\", \"engine_u_sha256\": \"e6e8f3c3e6e346bd53008e89f1706d7a4719317a34ddfb90d73040abcf5fc29c\", \"packages\": [");
    json.push_str(
        &package_identities
            .iter()
            .map(|(name, size, sha)| {
                format!("{{\"file\": {}, \"bytes\": {size}, \"sha256\": \"{sha}\"}}", json_text(name))
            })
            .collect::<Vec<_>>()
            .join(", "),
    );
    let _ = write!(json, "]}},\n  \"classes_loaded\": {},\n  \"counts\": {{\n", classes.len());
    let _ = writeln!(json, "    \"declared_natives\": {},", natives.len());
    for (package, _) in DECLARED_NATIVES {
        let _ = writeln!(json, "    \"declared_{package}\": {},", declared[package]);
    }
    let _ = writeln!(json, "    \"frame_free_bound\": {frame_free},");
    let _ = writeln!(json, "    \"not_frame_free_allow_listed\": {},", not_frame_free.len());
    let _ = writeln!(json, "    \"engine_frame_free_specs\": {engine_specs},");
    let _ = writeln!(json, "    \"engine_indexed_specs\": {indexed},");
    let _ = writeln!(json, "    \"engine_named_specs\": {},", engine_specs - indexed);
    let _ = writeln!(json, "    \"latent_poll_slots_owned_by_latent_poll\": {},", LATENT_POLL_INDICES.len());
    let _ = writeln!(json, "    \"core_descriptors\": {},", descriptors.len());
    let _ = writeln!(json, "    \"core_descriptors_opcode_only\": {},", opcode_only.len());
    let _ = writeln!(json, "    \"core_descriptors_declared_by_index\": {indexed_declared},");
    let _ = writeln!(json, "    \"core_descriptors_name_only\": {named},");
    let _ = writeln!(json, "    \"core_descriptors_orphan_or_alias\": {},", ORPHAN_OR_ALIAS_OPCODES.len());
    let _ = writeln!(json, "    \"registry_slots_total\": {slots}\n  }},");
    let _ = writeln!(json, "  \"catalog_sizes\": {catalog_sizes:?},");
    json.push_str("  \"slot_reconciliation\": \"428 = 255 Core descriptors + 163 Engine frame-free specs + 10 latent poll identities (no UFunction; latent_poll::poll); 333 declarations = 157 Core + 163 Engine + 13 Editor; 318 frame-free + 15 allow-listed unbound; 330 non-opcode slots = 157 Core + 173 Engine (163 + 10 polls)\",\n");
    json.push_str("  \"unbound_allow_list\": [\n");
    json.push_str(
        &UNBOUND_RETAIL_DECLARATIONS
            .iter()
            .map(|(path, category)| {
                format!("    {{\"path\": {}, \"category\": {}}}", json_text(path), json_text(category))
            })
            .collect::<Vec<_>>()
            .join(",\n"),
    );
    json.push_str("\n  ],\n  \"console_command_declarations\": [");
    json.push_str(
        &console_commands
            .iter()
            .map(|(path, spec)| {
                format!("{{\"declaration\": {}, \"spec\": {}}}", json_text(path), json_text(spec))
            })
            .collect::<Vec<_>>()
            .join(", "),
    );
    json.push_str("],\n  \"natives\": [\n");
    json.push_str(&natives.iter().zip(&backends).map(|(native, backend)| {
        let spec = resolutions[native.path.as_str()].map_or_else(|| "null".to_owned(), |spec| json_text(&format!("{}.{}{}", spec.class_name, spec.function_name, spec.native_index.map_or_else(String::new, |index| format!("#{index}")))));
        let backend_name = match (backend, native.package.as_str()) {
            (Backend::FrameFree, "Core") => "core-frame-free",
            (Backend::FrameFree, _) => "engine-frame-free",
            (Backend::NotFrameFree, _) => "unbound",
        };
        format!("    {{\"path\": {}, \"i_native\": {}, \"backend\": \"{backend_name}\", \"engine_spec\": {spec}, \"owner\": {}}}", json_text(&native.path), native.index, json_text(&native.owner_path))
    }).collect::<Vec<_>>().join(",\n"));
    json.push_str("\n  ]\n}\n");
    fs::write(artifacts.join("engine-registry-reconciliation.json"), json).unwrap();
    owner.shutdown().unwrap();
}

#[test]
#[ignore = "requires frozen retail data (HP2_TEST_DATA_ROOT) and HP2_ARTIFACT_DIR"]
fn native_frame_free_registry_reconciliation_unavailable_retail_calls() {
    let data = PathBuf::from(std::env::var_os("HP2_TEST_DATA_ROOT").expect("explicit retail data root"));
    let artifacts = PathBuf::from(std::env::var_os("HP2_ARTIFACT_DIR").expect("private artifact directory"));
    let root = artifacts.join(format!("unsupported-retail-calls-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    copy_tree(&data.join("System"), &root.join("System"));
    for (name, expected) in [
        ("Core.u", "c480e9a6d7afb8f300c581e79459e28d8611685b8327848898246b056d333d9b"),
        ("Engine.u", "e6e8f3c3e6e346bd53008e89f1706d7a4719317a34ddfb90d73040abcf5fc29c"),
    ] {
        assert_eq!(
            hash(&fs::read(root.join("System").join(name)).unwrap()),
            expected,
            "{name} frozen identity"
        );
    }
    let owner = EngineOwner::new(CoreOptions {
        content_profile: None,
        data_root: root.clone(),
        system_ini: root.join("System/Default.ini"),
        user_ini: root.join("System/DefUser.ini"),
        command_line: Vec::new(),
        output,
        log_file: None,
    })
    .unwrap();
    let a = owner.access();
    a.set_process_mode(CoreProcessMode {
        is_client: true,
        is_server: true,
        is_editor: false,
        is_scriptable: true,
        lazy_load: false,
    });
    a.set_no_gc(1);
    let object_class = a.native_class("Object").unwrap();
    let mut observed = Vec::new();
    // SAFETY: canonical classes and objects belong to the live owner; no GC or script
    // mutates metadata during these synchronous calls. No class-default receiver is used.
    unsafe {
        for identity in ["Engine.Pickup", "Engine.VoicePack", "Editor.BrushBuilder"] {
            let text: Vec<u32> = identity.chars().map(u32::from).chain(Some(0)).collect();
            let class = a.static_load_class(object_class, ptr::null_mut(), &text, 1).unwrap();
            assert!(!class.is_null(), "{identity}: class must load before construction is tested");
            assert_ne!(
                (*class).class_flags & hp2_core::object_construction::CLASS_ABSTRACT,
                0,
                "{identity}: frozen receiver is abstract"
            );
            let before = a.object_count();
            let error = a
                .construct_object(class, a.transient_package(), 0, 0, ptr::null_mut())
                .expect_err("the production owner rejects abstract construction");
            assert_eq!(
                string(error.diagnostic()),
                "Cannot construct abstract class",
                "{identity}: rejection reason"
            );
            assert_eq!(a.object_count(), before, "{identity}: rejection must precede publication");
            observed.push(format!(
                "{{\"class\": {}, \"construction\": \"abstract-error-before-publication\"}}",
                json_text(identity)
            ));
        }
        let receiver = a.transient_package();
        assert!(
            !receiver.is_null() && hp2_core::object_model::is_a(receiver.cast(), object_class.cast()),
            "the owner's live transient package is a legal Object receiver, not a class default"
        );
        let configs = ["Default.ini", "DefUser.ini"].map(|name| {
            let path = root.join("System").join(name);
            let bytes = fs::read(&path).unwrap();
            (path, bytes)
        });
        let function_class = a.native_class("Function").unwrap();
        for identity in ["Core.Object.OrthoRotation", "Core.Object.ResetConfig"] {
            let function = (0..a.object_count())
                .map(|at| a.object_at(at))
                .find(|object| {
                    !object.is_null()
                        && hp2_core::object_model::is_a(object.cast(), function_class.cast())
                        && string(&a.object_path_text(*object).unwrap()) == identity
                })
                .unwrap_or_else(|| panic!("{identity}: original declaration must be loaded"))
                .cast::<UFunction>();
            assert_eq!(
                (*function).i_native,
                0,
                "{identity}: do not substitute the orphan numeric descriptor"
            );
            let signature = a.reflected_script_signature(function).unwrap();
            assert!(signature.properties_align <= align_of::<u128>(), "{identity}: parameter alignment");
            let mut storage = vec![0u128; signature.properties_size.div_ceil(16).max(1)];
            if let Some(field) = signature.fields.iter().find(|field| field.property_flags & CPF_RETURN != 0)
            {
                assert_eq!(
                    field.type_identity,
                    Some("Core.Object.Rotator"),
                    "{identity}: sentinel must be a POD rotator"
                );
                ptr::write_bytes(
                    storage.as_mut_ptr().cast::<u8>().add(field.offset),
                    0x5a,
                    field.element_size,
                );
            }
            let before = storage.clone();
            let presence = vec![
                true;
                signature
                    .fields
                    .iter()
                    .filter(|field| {
                        field.property_flags & CPF_PARM != 0 && field.property_flags & CPF_RETURN == 0
                    })
                    .count()
            ];
            let parameters =
                CallStorage { address: storage.as_mut_ptr().cast(), len: storage.len() * size_of::<u128>() };
            // Zero vectors and empty optional strings are valid values of these original
            // signatures; the return is an initialized POD rotator sentinel, if present.
            let error = {
                let mut call = NativeCall::new(signature, parameters, None, &presence, &[]).unwrap();
                a.execute_script_function(receiver, function, &mut call)
                    .expect_err("an unbound native must not acquire an implementation")
            };
            let diagnostic = string(error.diagnostic());
            assert_eq!(diagnostic, missing_binding_message(identity), "{identity}: rejection reason");
            assert_eq!(storage, before, "{identity}: rejected call changed argument or return storage");
            for (path, bytes) in &configs {
                assert_eq!(
                    fs::read(path).unwrap(),
                    *bytes,
                    "{identity}: rejected call changed {}",
                    path.display()
                );
            }
            observed.push(format!("{{\"function\": {}, \"diagnostic\": {}, \"caller_storage_unchanged\": true, \"ini_files_unchanged\": true}}",
                json_text(identity), json_text(&diagnostic)));
        }
    }
    assert!(!a.process_mode().is_editor, "no editor-mode bypass");
    fs::write(
        artifacts.join("unsupported-retail-calls.json"),
        format!("{{\"editor_mode\": false, \"observations\": [{}]}}\n", observed.join(",\n")),
    )
    .unwrap();
    owner.shutdown().unwrap();
}
