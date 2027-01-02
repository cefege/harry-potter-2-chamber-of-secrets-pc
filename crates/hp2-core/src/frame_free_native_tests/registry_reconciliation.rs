//! G8 integration: retail-backed reconciliation of Core's whole native registry.
//!
//! Core's frame-free table and descriptor catalog are private, so this half reads the actual
//! bindings of every `FUNC_NATIVE` declaration of the frozen retail `Core.u` directly and
//! partitions all 255 descriptors of the opcode catalog. The hp2-engine half of CTest
//! `native_frame_free_registry_reconciliation` reconciles Engine/Editor and the combined totals.
//!
//! Invariant: each of the 157 retail Core declarations is bound to exactly one backend. 155 bind
//! the Core frame-free table entry that owns their index (146) or name (9); `OrthoRotation` and
//! `ResetConfig` bind nothing. Every descriptor that is not reached by a declared index is either
//! shadowed by a frame-free entry of the same name or is one of the enumerated
//! [`OPCODE_ONLY_TOKENS`] / [`FRAME_SHAPED_ALIASES`], which no retail declaration can call.
use super::*;
use crate::package_archive::{OwnedPackage, PackageObjectRef};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

const FUNC_NATIVE: u32 = crate::class_metadata::METADATA_FUNC_NATIVE;

/// Descriptors with a numeric opcode that no retail declaration uses. They are bytecode tokens
/// the interpreter decodes structurally (constants, variables, jumps, casts, calls) and the
/// `HighNativeN` prefix selectors of extended native indices; none is a callable function.
/// The frame-shaped implementations remain until the interpreter is deleted (G11); bytecode
/// tokens are not native adapters. Grouped by category; names omit the `intUObjectexec` prefix.
const OPCODE_ONLY_TOKENS: [(&str, &[&str]); 7] = [
    // Constants and stream markers.
    (
        "literal-and-flow-token",
        &[
            "Nothing",
            "EndFunctionParms",
            "Stop",
            "IntConst",
            "FloatConst",
            "ObjectConst",
            "StringConst",
            "UnicodeStringConst",
            "NameConst",
            "ByteConst",
            "IntZero",
            "IntOne",
            "True",
            "False",
            "NoObject",
            "IntConstByte",
            "RotationConst",
            "VectorConst",
            "EatString",
        ],
    ),
    // Implicit primitive conversions the compiler emits inline (EX_*To*).
    (
        "primitive-conversion-token",
        &[
            "ByteToInt",
            "ByteToBool",
            "ByteToFloat",
            "IntToByte",
            "IntToBool",
            "IntToFloat",
            "BoolToByte",
            "BoolToInt",
            "BoolToFloat",
            "FloatToByte",
            "FloatToInt",
            "FloatToBool",
            "ObjectToBool",
            "NameToBool",
            "VectorToBool",
            "VectorToRotator",
            "RotatorToBool",
            "ByteToString",
            "IntToString",
            "BoolToString",
            "FloatToString",
            "StringToByte",
            "StringToInt",
            "StringToBool",
            "StringToFloat",
            "ObjectToString",
            "NameToString",
            "StringToName",
            "StringToVector",
            "StringToRotator",
            "VectorToString",
            "RotatorToVector",
            "RotatorToString",
        ],
    ),
    // Object construction and class casts (NewObject / DynamicCast / MetaCast).
    ("object-construction-and-cast", &["DynamicCast", "MetaCast", "New"]),
    // Variable/lvalue access, context and struct tokens (NativeParm is the native-table slot read).
    (
        "variable-access-and-lvalue-token",
        &[
            "LocalVariable",
            "InstanceVariable",
            "DefaultVariable",
            "ClassContext",
            "ArrayElement",
            "DynArrayElement",
            "DynArrayCount",
            "BoolVariable",
            "StructMember",
            "NativeParm",
            "Let",
            "LetBool",
            "Self",
            "Context",
            "StructCmpEq",
            "StructCmpNe",
            "DebugInfo",
        ],
    ),
    // Bytecode control flow.
    ("control-flow-token", &["Switch", "Case", "Jump", "JumpIfNot", "Assert", "GotoLabel", "Iterator"]),
    // Function-call tokens, which resolve and enter functions through the call owner.
    ("call-token", &["VirtualFunction", "FinalFunction", "GlobalFunction"]),
    // Extended-native prefix selectors 0x60..=0x6f.
    (
        "extended-native-prefix",
        &[
            "HighNative0",
            "HighNative1",
            "HighNative2",
            "HighNative3",
            "HighNative4",
            "HighNative5",
            "HighNative6",
            "HighNative7",
            "HighNative8",
            "HighNative9",
            "HighNative10",
            "HighNative11",
            "HighNative12",
            "HighNative13",
            "HighNative14",
            "HighNative15",
        ],
    ),
];

/// Numeric descriptors that are frame-shaped yet unreachable by any retail declaration.
const FRAME_SHAPED_ALIASES: [(i32, &str, &str); 3] = [
    // Retail declares `ResetConfig` with i_native 0 (unbound); this numeric descriptor is orphaned.
    (543, "ResetConfig", "orphan-numeric-descriptor"),
    // Retail declares `OrthoRotation` with i_native 0 (unbound); this numeric descriptor is orphaned.
    (1030, "OrthoRotation", "orphan-numeric-descriptor"),
    // `Normalize` is declared with i_native 0 and bound by name to a frame-free entry; the 1031
    // alias selects the frame arm and is not emitted by any retail call.
    (1031, "Normalize", "numeric-alias-of-name-bound-declaration"),
];

/// Retail Core declarations that nothing implements (see the hp2-engine allow-list).
const UNBOUND_CORE: [&str; 2] = ["OrthoRotation", "ResetConfig"];

/// Latent poll identities owned directly by `latent_poll::poll`; never Core table entries.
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

fn units_text(units: &[u32]) -> String {
    units.iter().filter_map(|unit| char::from_u32(*unit)).collect()
}

fn json_text(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn is_class_export(package: &OwnedPackage, export_index: usize) -> bool {
    let export = &package.exports()[export_index];
    let (outer, name) = match package.resolve_object_index(export.class_index).unwrap() {
        PackageObjectRef::Null => return true,
        PackageObjectRef::Import(index) => {
            (package.imports()[index].package_index, package.imports()[index].object_name)
        }
        PackageObjectRef::Export(index) => {
            (package.exports()[index].package_index, package.exports()[index].object_name)
        }
    };
    let path = package.object_path(outer, name).unwrap();
    path.as_slice() == [text("Core").as_slice(), text("Class").as_slice()]
}

struct Declared {
    path: String,
    name: String,
    index: u16,
    binding: Option<CanonicalNativeBinding>,
}

#[test]
#[ignore = "requires the frozen retail Core package in HP2_CORE_DATA_ROOT and HP2_ARTIFACT_DIR"]
fn native_frame_free_registry_reconciliation_core() {
    let retail = PathBuf::from(std::env::var_os("HP2_CORE_DATA_ROOT").expect("explicit retail data root"));
    let artifacts = scratch_root();
    let root = artifacts.join(format!("native-registry-reconciliation-core-{}", std::process::id()));
    assert!(!root.exists(), "fixture directory must be fresh: {}", root.display());
    fs::create_dir_all(root.join("System")).unwrap();
    let core = fs::read(retail.join("System/Core.u")).unwrap();
    assert_eq!((core.len(), sha256(&core)), (61684, RETAIL_CORE_SHA), "retail Core.u identity");
    fs::write(root.join("System/Core.u"), &core).unwrap();
    for (from, to) in [("Default.ini", "System.ini"), ("DefUser.ini", "User.ini")] {
        fs::copy(retail.join("System").join(from), root.join("System").join(to)).unwrap();
    }
    let fixture = Fixture::open(&root, root.join("System/System.ini"), root.join("System/User.ini"));
    let access = fixture.access();

    // Load every class export of the retail Core package.
    let package = OwnedPackage::open(root.join("System/Core.u")).unwrap();
    let mut classes = Vec::new();
    for (at, export) in package.exports().iter().enumerate() {
        if !is_class_export(&package, at) {
            continue;
        }
        let mut identity = text("Core");
        for component in package.object_path(export.package_index, export.object_name).unwrap() {
            identity.push(u32::from('.'));
            identity.extend_from_slice(component);
        }
        classes.push(identity);
    }
    assert_eq!(classes.len(), 7, "retail Core.u class exports");
    // SAFETY: the copied retail Core package is complete; this loads its real class metadata.
    unsafe {
        for identity in &classes {
            access
                .static_load_class(access.native_class("Object").unwrap(), ptr::null_mut(), identity, 1)
                .unwrap_or_else(|error| panic!("{}: {error:?}", units_text(identity)));
        }
    }

    // Enumerate every FUNC_NATIVE declaration with its actual binding.
    let function_class = access.native_class("Function").unwrap();
    let mut declared = Vec::new();
    // SAFETY: the object table is stable (no script runs, no collection) during this walk.
    unsafe {
        for at in 0..access.object_count() {
            let object = access.object_at(at);
            if object.is_null() || !crate::object_model::is_a(object.cast(), function_class.cast()) {
                continue;
            }
            let function = object.cast::<UFunction>();
            if (*function).function_flags & FUNC_NATIVE == 0 {
                continue;
            }
            let path = units_text(&access.object_path_text(object).unwrap());
            declared.push(Declared {
                name: path.rsplit('.').next().unwrap().to_owned(),
                path,
                index: (*function).i_native,
                binding: OwnedFunctionRecord::binding(function.cast()).unwrap(),
            });
        }
    }
    declared.sort_by(|left, right| left.path.cmp(&right.path));
    assert_eq!(declared.len(), 157, "frozen retail Core native declarations");
    assert!(
        declared.iter().all(|native| native.path.starts_with("Core.")),
        "Core declares only its own natives"
    );

    // Each declaration binds exactly one Core frame-free entry that owns its index/name; the
    // two unbound declarations bind nothing.
    let table = CORE_FRAME_FREE_NATIVES.as_ptr_range();
    let mut bound_to: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    let (mut by_index, mut by_name, mut unbound) = (0usize, 0usize, Vec::new());
    for native in &declared {
        match native.binding {
            Some(CanonicalNativeBinding::FrameFree(spec)) if table.contains(&ptr::from_ref(spec)) => {
                bound_to.entry(ptr::from_ref(spec) as usize).or_default().push(native.path.as_str());
                if native.index == 0 {
                    assert!(
                        spec.native_index.is_none() && spec.function_name.eq_ignore_ascii_case(&native.name),
                        "{}: zero-index declaration binds its name-matching entry",
                        native.path
                    );
                    by_name += 1;
                } else {
                    assert_eq!(
                        spec.native_index,
                        Some(native.index),
                        "{}: binds the entry owning its index",
                        native.path
                    );
                    assert!(
                        access
                            .core_frame_free_native_by_index(native.index)
                            .is_some_and(|found| ptr::eq(found, spec)),
                        "{}: opcode route and declaration route agree",
                        native.path
                    );
                    by_index += 1;
                }
            }
            None => {
                assert_eq!(native.index, 0, "{}: an unbound declaration has no numeric index", native.path);
                unbound.push(native.name.as_str());
            }
            _ => panic!("{}: not bound to exactly one Core frame-free entry", native.path),
        }
    }
    unbound.sort_unstable();
    assert_eq!(unbound, UNBOUND_CORE, "the only unbound Core declarations are the allow-list");
    assert_eq!((by_index, by_name), (146, 9), "Core declarations bound by index and by name");
    assert_eq!(CORE_FRAME_FREE_NATIVES.len(), 155, "Core frame-free table size");
    let shared: Vec<_> = bound_to.values().filter(|users| users.len() != 1).collect();
    assert!(shared.is_empty(), "each table entry binds exactly one declaration: {shared:?}");
    assert_eq!(bound_to.len(), CORE_FRAME_FREE_NATIVES.len(), "every table entry has its retail declaration");

    // Partition all 255 descriptors.
    let declared_indices: BTreeSet<u16> =
        declared.iter().filter(|native| native.index != 0).map(|native| native.index).collect();
    let named_specs: Vec<&str> = CORE_FRAME_FREE_NATIVES
        .iter()
        .filter(|spec| spec.native_index.is_none())
        .map(|spec| spec.function_name)
        .collect();
    let allowed_tokens: BTreeMap<String, &str> = OPCODE_ONLY_TOKENS
        .iter()
        .flat_map(|(category, names)| {
            names.iter().map(move |name| (format!("intUObjectexec{name}"), *category))
        })
        .collect();
    assert_eq!(allowed_tokens.len(), 98, "opcode-only allow-list has no duplicates");
    let (mut declared_by_index, mut name_shadowed, mut opcode_only, mut aliases) =
        (0usize, 0usize, Vec::new(), Vec::new());
    for descriptor in core_native_catalog::iter() {
        match descriptor.opcode {
            Some(op) if FRAME_SHAPED_ALIASES.iter().any(|(alias, ..)| *alias == op) => {
                aliases.push(descriptor)
            }
            Some(op) if declared_indices.contains(&u16::try_from(op).unwrap()) => {
                assert!(
                    access.core_frame_free_native_by_index(u16::try_from(op).unwrap()).is_some(),
                    "{}: a declared descriptor is shadowed by its frame-free entry",
                    descriptor.token_name
                );
                declared_by_index += 1;
            }
            Some(_) => opcode_only.push(descriptor),
            None => {
                let name = descriptor.token_name.rsplit("exec").next().unwrap();
                assert!(
                    named_specs.iter().any(|spec| spec.eq_ignore_ascii_case(name)),
                    "{}: a name-only descriptor is shadowed by a name-bound frame-free entry",
                    descriptor.token_name
                );
                name_shadowed += 1;
            }
        }
    }
    assert_eq!(core_native_catalog::iter().count(), 255, "Core descriptors");
    assert_eq!((declared_by_index, name_shadowed, opcode_only.len(), aliases.len()), (146, 8, 98, 3));
    let listed: BTreeSet<&str> = opcode_only.iter().map(|descriptor| descriptor.token_name).collect();
    let allowed: BTreeSet<&str> = allowed_tokens.keys().map(String::as_str).collect();
    assert_eq!(listed, allowed, "opcode-only descriptors equal the explicit allow-list");
    for (op, name, _) in FRAME_SHAPED_ALIASES {
        let alias =
            aliases.iter().find(|descriptor| descriptor.opcode == Some(op)).expect("alias descriptor exists");
        assert_eq!(alias.token_name, format!("intUObjectexec{name}"));
        let declaration =
            declared.iter().find(|native| native.name == name).expect("the aliased function is declared");
        assert_eq!(
            declaration.index, 0,
            "{name}: retail declares no numeric index, so descriptor {op} is unreachable"
        );
    }
    // The lazy boolean guards (AndAnd 130 / OrOr 132): bound frame-free for declared-function
    // callers; the bytecode route keeps its frame-shaped lazy evaluation (vm_owner dispatch).
    for (op, name) in [(130u16, "AndAnd_BoolBool"), (132, "OrOr_BoolBool")] {
        let native = declared.iter().find(|native| native.index == op).expect("lazy guard is declared");
        assert!(native.name.eq_ignore_ascii_case(name), "{op} is {name}");
        assert!(matches!(native.binding, Some(CanonicalNativeBinding::FrameFree(_))));
    }
    // Latent poll identities are never Core entries.
    for poll in LATENT_POLL_INDICES {
        let index = u16::try_from(poll).unwrap();
        assert!(
            access.core_frame_free_native_by_index(index).is_none()
                && core_native_catalog::by_opcode(poll).is_none(),
            "poll {poll} is owned only by latent_poll::poll"
        );
    }
    // The nearest-ancestor chain: every Core native is declared directly by Object or Commandlet.
    for native in &declared {
        let owner = native.path.rsplit_once('.').unwrap().0;
        assert!(["Core.Object", "Core.Commandlet"].contains(&owner), "{}: owner class", native.path);
    }

    // Report.
    let mut by_category: BTreeMap<&str, usize> = BTreeMap::new();
    for descriptor in &opcode_only {
        *by_category.entry(allowed_tokens[descriptor.token_name]).or_default() += 1;
    }
    let mut json = String::from("{\n  \"kind\": \"native_frame_free_registry_reconciliation_core\",\n");
    json.push_str("  \"input\": {\"core_u_bytes\": 61684, \"core_u_sha256\": \"c480e9a6d7afb8f300c581e79459e28d8611685b8327848898246b056d333d9b\"},\n");
    let _ = writeln!(
        json,
        "  \"counts\": {{\"declared\": {}, \"bound_by_index\": {by_index}, \"bound_by_name\": {by_name}, \"unbound\": {}, \"frame_free_table\": {}, \"descriptors\": 255, \"descriptors_declared_by_index\": {declared_by_index}, \"descriptors_name_shadowed\": {name_shadowed}, \"descriptors_opcode_only\": {}, \"descriptors_frame_shaped_alias\": {}}},",
        declared.len(),
        unbound.len(),
        CORE_FRAME_FREE_NATIVES.len(),
        opcode_only.len(),
        aliases.len()
    );
    let _ = writeln!(
        json,
        "  \"opcode_only_by_category\": {{{}}},",
        by_category
            .iter()
            .map(|(category, count)| format!("{}: {count}", json_text(category)))
            .collect::<Vec<_>>()
            .join(", ")
    );
    json.push_str("  \"frame_shaped_aliases\": [");
    json.push_str(
        &FRAME_SHAPED_ALIASES
            .iter()
            .map(|(op, name, category)| {
                format!(
                    "{{\"opcode\": {op}, \"function\": {}, \"category\": {}}}",
                    json_text(name),
                    json_text(category)
                )
            })
            .collect::<Vec<_>>()
            .join(", "),
    );
    json.push_str("],\n  \"opcode_only\": [");
    json.push_str(
        &opcode_only
            .iter()
            .map(|descriptor| {
                format!(
                    "{{\"opcode\": {}, \"token\": {}, \"category\": {}}}",
                    descriptor.opcode.unwrap(),
                    json_text(descriptor.token_name),
                    json_text(allowed_tokens[descriptor.token_name])
                )
            })
            .collect::<Vec<_>>()
            .join(", "),
    );
    json.push_str("],\n  \"natives\": [\n");
    json.push_str(
        &declared
            .iter()
            .map(|native| {
                let backend = if native.binding.is_some() { "core-frame-free" } else { "unbound" };
                format!(
                    "    {{\"path\": {}, \"i_native\": {}, \"backend\": \"{backend}\"}}",
                    json_text(&native.path),
                    native.index
                )
            })
            .collect::<Vec<_>>()
            .join(",\n"),
    );
    json.push_str("\n  ]\n}\n");
    fs::write(artifacts.join("core-registry-reconciliation.json"), json).unwrap();
    fixture.finish();
}
