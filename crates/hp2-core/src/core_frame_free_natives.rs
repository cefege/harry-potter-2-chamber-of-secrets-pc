//! Core natives that read typed arguments instead of an `FFrame`.
//!
//! These entries outrank Core's frame catalog (`CoreNative`) for the same identity: indexed
//! entries are consulted before `core_native_catalog::by_opcode`, and named entries before
//! its name scan. A migrated Core native has no frame arm left; the catalog keeps its token
//! identity for diagnostics and for the opcode-only tokens.
//!
//! Layout: named (zero-index) natives first, then indexed natives in ascending native-index
//! order. `GetEnum` stays first. The index order makes the by-index lookup a binary search,
//! which the const assertion below guarantees.

mod config;
mod object;
mod rng;
mod scalar;
mod state;
mod string;
mod vector;

#[cfg(any(test, feature = "script-reference"))]
pub(crate) use rng::begin_bytecode_scope;
pub(crate) use rng::{TraceScope, begin_scope_at};

use crate::canonical_vm_native::{FrameFreeDefault, FrameFreeNative, FrameFreeNativeSpec};
use crate::core_access::{CoreAccess, RuntimeResult};
use crate::script_call::{CallValue, NativeCall};
use hp2_abi::engine::generated::{UEnum, UObject};

const ARG0: CallValue = CallValue::Argument(0);
const ARG1: CallValue = CallValue::Argument(1);
const ARG2: CallValue = CallValue::Argument(2);
const RETURN: CallValue = CallValue::Return;

const fn spec(
    class_name: &'static str,
    function_name: &'static str,
    native_index: Option<u16>,
    handler: FrameFreeNative,
    default_for: Option<FrameFreeDefault>,
) -> FrameFreeNativeSpec {
    FrameFreeNativeSpec { class_name, function_name, native_index, handler, default_for }
}

/// Address of an out argument's current value for a read-modify-write native.
///
/// The caller's lvalue when the call supplied one (so a mutation made by a later argument
/// expression is observed), otherwise the parameter slot. The declared property's kind,
/// optional struct identity and extent are checked before the address is used.
fn live_address(
    call: &NativeCall<'_>,
    argument: usize,
    kind: &str,
    identity: Option<&str>,
    size: usize,
) -> RuntimeResult<*mut u8> {
    use crate::core_access::RuntimeError;
    let slot = call.value_address(CallValue::Argument(argument), 0)?;
    if slot.field.kind != kind
        || slot.extent != size
        || identity.is_some_and(|wanted| {
            !slot.field.type_identity.is_some_and(|have| have.eq_ignore_ascii_case(wanted))
        })
    {
        return Err(RuntimeError::new("native call out value has an unexpected type"));
    }
    Ok(call
        .out_destinations()
        .iter()
        .find(|destination| destination.argument == argument)
        .map_or(slot.address, |destination| destination.storage.address.cast()))
}

/// Core-owned frame-free natives. Registered statically; never added to a runtime catalog.
pub(crate) static CORE_FRAME_FREE_NATIVES: &[FrameFreeNativeSpec] = &[
    spec("Object", "GetEnum", None, get_enum, None),
    spec("Object", "Normalize", None, vector::normalize, None),
    spec("Object", "Localize", None, config::localize, None),
    spec("Object", "GetPropertyText", None, config::get_property_text, None),
    spec("Object", "SetPropertyText", None, config::set_property_text, None),
    spec("Object", "StaticSaveConfig", None, config::static_save_config, None),
    spec("Object", "GetLanguage", None, config::language, None),
    spec("Object", "DynamicLoadObject", None, config::dynamic_load_object, None),
    spec("Commandlet", "Main", None, config::commandlet_main, None),
    spec("Object", "Concat_StrStr", Some(112), string::string_result::<112>, None),
    spec("Object", "GotoState", Some(113), state::goto_state, Some(state::goto_state_default)),
    spec("Object", "EqualEqual_ObjectObject", Some(114), object::object_identity::<114>, None),
    spec("Object", "Less_StrStr", Some(115), string::string_scalar::<115>, None),
    spec("Object", "Greater_StrStr", Some(116), string::string_scalar::<116>, None),
    spec("Object", "Enable", Some(117), state::probe::<true>, None),
    spec("Object", "Disable", Some(118), state::probe::<false>, None),
    spec("Object", "NotEqual_ObjectObject", Some(119), object::object_identity::<119>, None),
    spec("Object", "LessEqual_StrStr", Some(120), string::string_scalar::<120>, None),
    spec("Object", "GreaterEqual_StrStr", Some(121), string::string_scalar::<121>, None),
    spec("Object", "EqualEqual_StrStr", Some(122), string::string_scalar::<122>, None),
    spec("Object", "NotEqual_StrStr", Some(123), string::string_scalar::<123>, None),
    spec("Object", "ComplementEqual_StrStr", Some(124), string::string_scalar::<124>, None),
    spec("Object", "Len", Some(125), string::string_scalar::<125>, None),
    spec("Object", "InStr", Some(126), string::string_scalar::<126>, None),
    spec("Object", "Mid", Some(127), string::string_result::<127>, None),
    spec("Object", "Left", Some(128), string::string_result::<128>, None),
    spec("Object", "Not_PreBool", Some(129), scalar::boolean::<129, 1>, None),
    spec("Object", "AndAnd_BoolBool", Some(130), scalar::short_circuit::<130>, None),
    spec("Object", "XorXor_BoolBool", Some(131), scalar::boolean::<131, 2>, None),
    spec("Object", "OrOr_BoolBool", Some(132), scalar::short_circuit::<132>, None),
    spec("Object", "MultiplyEqual_ByteByte", Some(133), scalar::byte_assign::<133>, None),
    spec("Object", "DivideEqual_ByteByte", Some(134), scalar::byte_assign::<134>, None),
    spec("Object", "AddEqual_ByteByte", Some(135), scalar::byte_assign::<135>, None),
    spec("Object", "SubtractEqual_ByteByte", Some(136), scalar::byte_assign::<136>, None),
    spec("Object", "AddAdd_PreByte", Some(137), scalar::byte_assign::<137>, None),
    spec("Object", "SubtractSubtract_PreByte", Some(138), scalar::byte_assign::<138>, None),
    spec("Object", "AddAdd_Byte", Some(139), scalar::byte_assign::<139>, None),
    spec("Object", "SubtractSubtract_Byte", Some(140), scalar::byte_assign::<140>, None),
    spec("Object", "Complement_PreInt", Some(141), scalar::integer::<141, 1>, None),
    spec("Object", "EqualEqual_RotatorRotator", Some(142), vector::rotator_compare::<142>, None),
    spec("Object", "Subtract_PreInt", Some(143), scalar::integer::<143, 1>, None),
    spec("Object", "Multiply_IntInt", Some(144), scalar::integer::<144, 2>, None),
    spec("Object", "Divide_IntInt", Some(145), scalar::integer::<145, 2>, None),
    spec("Object", "Add_IntInt", Some(146), scalar::integer::<146, 2>, None),
    spec("Object", "Subtract_IntInt", Some(147), scalar::integer::<147, 2>, None),
    spec("Object", "LessLess_IntInt", Some(148), scalar::integer::<148, 2>, None),
    spec("Object", "GreaterGreater_IntInt", Some(149), scalar::integer::<149, 2>, None),
    spec("Object", "Less_IntInt", Some(150), scalar::integer_compare::<150>, None),
    spec("Object", "Greater_IntInt", Some(151), scalar::integer_compare::<151>, None),
    spec("Object", "LessEqual_IntInt", Some(152), scalar::integer_compare::<152>, None),
    spec("Object", "GreaterEqual_IntInt", Some(153), scalar::integer_compare::<153>, None),
    spec("Object", "EqualEqual_IntInt", Some(154), scalar::integer_compare::<154>, None),
    spec("Object", "NotEqual_IntInt", Some(155), scalar::integer_compare::<155>, None),
    spec("Object", "And_IntInt", Some(156), scalar::integer::<156, 2>, None),
    spec("Object", "Xor_IntInt", Some(157), scalar::integer::<157, 2>, None),
    spec("Object", "Or_IntInt", Some(158), scalar::integer::<158, 2>, None),
    spec("Object", "MultiplyEqual_IntFloat", Some(159), scalar::integer_assign::<159>, None),
    spec("Object", "DivideEqual_IntFloat", Some(160), scalar::integer_assign::<160>, None),
    spec("Object", "AddEqual_IntInt", Some(161), scalar::integer_assign::<161>, None),
    spec("Object", "SubtractEqual_IntInt", Some(162), scalar::integer_assign::<162>, None),
    spec("Object", "AddAdd_PreInt", Some(163), scalar::integer_assign::<163>, None),
    spec("Object", "SubtractSubtract_PreInt", Some(164), scalar::integer_assign::<164>, None),
    spec("Object", "AddAdd_Int", Some(165), scalar::integer_assign::<165>, None),
    spec("Object", "SubtractSubtract_Int", Some(166), scalar::integer_assign::<166>, None),
    spec("Object", "Rand", Some(167), rng::rand, None),
    spec("Object", "At_StrStr", Some(168), string::string_result::<168>, None),
    spec("Object", "Subtract_PreFloat", Some(169), scalar::float::<169, 1>, None),
    spec("Object", "MultiplyMultiply_FloatFloat", Some(170), scalar::float::<170, 2>, None),
    spec("Object", "Multiply_FloatFloat", Some(171), scalar::float::<171, 2>, None),
    spec("Object", "Divide_FloatFloat", Some(172), scalar::float::<172, 2>, None),
    spec("Object", "Percent_FloatFloat", Some(173), scalar::float::<173, 2>, None),
    spec("Object", "Add_FloatFloat", Some(174), scalar::float::<174, 2>, None),
    spec("Object", "Subtract_FloatFloat", Some(175), scalar::float::<175, 2>, None),
    spec("Object", "Less_FloatFloat", Some(176), scalar::float_compare::<176>, None),
    spec("Object", "Greater_FloatFloat", Some(177), scalar::float_compare::<177>, None),
    spec("Object", "LessEqual_FloatFloat", Some(178), scalar::float_compare::<178>, None),
    spec("Object", "GreaterEqual_FloatFloat", Some(179), scalar::float_compare::<179>, None),
    spec("Object", "EqualEqual_FloatFloat", Some(180), scalar::float_compare::<180>, None),
    spec("Object", "NotEqual_FloatFloat", Some(181), scalar::float_compare::<181>, None),
    spec("Object", "MultiplyEqual_FloatFloat", Some(182), scalar::float_assign::<182>, None),
    spec("Object", "DivideEqual_FloatFloat", Some(183), scalar::float_assign::<183>, None),
    spec("Object", "AddEqual_FloatFloat", Some(184), scalar::float_assign::<184>, None),
    spec("Object", "SubtractEqual_FloatFloat", Some(185), scalar::float_assign::<185>, None),
    spec("Object", "Abs", Some(186), scalar::float::<186, 1>, None),
    spec("Object", "Sin", Some(187), scalar::float::<187, 1>, None),
    spec("Object", "Cos", Some(188), scalar::float::<188, 1>, None),
    spec("Object", "Tan", Some(189), scalar::float::<189, 1>, None),
    spec("Object", "Atan", Some(190), scalar::float::<190, 1>, None),
    spec("Object", "Exp", Some(191), scalar::float::<191, 1>, None),
    spec("Object", "Loge", Some(192), scalar::float::<192, 1>, None),
    spec("Object", "Sqrt", Some(193), scalar::float::<193, 1>, None),
    spec("Object", "Square", Some(194), scalar::float::<194, 1>, None),
    spec("Object", "FRand", Some(195), rng::frand, None),
    spec("Object", "GreaterGreaterGreater_IntInt", Some(196), scalar::integer::<196, 2>, None),
    spec("Object", "NotEqual_RotatorRotator", Some(203), vector::rotator_compare::<203>, None),
    spec("Object", "ComplementEqual_FloatFloat", Some(210), scalar::float_compare::<210>, None),
    spec("Object", "Subtract_PreVector", Some(211), vector::vector_unary::<211>, None),
    spec("Object", "Multiply_VectorFloat", Some(212), vector::vector_scalar::<212>, None),
    spec("Object", "Multiply_FloatVector", Some(213), vector::scalar_vector::<213>, None),
    spec("Object", "Divide_VectorFloat", Some(214), vector::vector_scalar::<214>, None),
    spec("Object", "Add_VectorVector", Some(215), vector::vector_binary::<215>, None),
    spec("Object", "Subtract_VectorVector", Some(216), vector::vector_binary::<216>, None),
    spec("Object", "EqualEqual_VectorVector", Some(217), vector::vector_compare::<217>, None),
    spec("Object", "NotEqual_VectorVector", Some(218), vector::vector_compare::<218>, None),
    spec("Object", "Dot_VectorVector", Some(219), vector::vector_float::<219, 2>, None),
    spec("Object", "Cross_VectorVector", Some(220), vector::vector_binary::<220>, None),
    spec("Object", "MultiplyEqual_VectorFloat", Some(221), vector::vector_assign::<221>, None),
    spec("Object", "DivideEqual_VectorFloat", Some(222), vector::vector_assign::<222>, None),
    spec("Object", "AddEqual_VectorVector", Some(223), vector::vector_assign::<223>, None),
    spec("Object", "SubtractEqual_VectorVector", Some(224), vector::vector_assign::<224>, None),
    spec("Object", "VSize", Some(225), vector::vector_float::<225, 1>, None),
    spec("Object", "Normal", Some(226), vector::vector_unary::<226>, None),
    spec("Object", "Invert", Some(227), vector::invert, None),
    spec("Object", "GetAxes", Some(229), vector::axes::<false>, None),
    spec("Object", "GetUnAxes", Some(230), vector::axes::<true>, None),
    spec("Object", "Log", Some(231), state::log, None),
    spec("Object", "Warn", Some(232), state::warn, None),
    spec("Object", "Right", Some(234), string::string_result::<234>, None),
    spec("Object", "Caps", Some(235), string::string_result::<235>, None),
    spec("Object", "Chr", Some(236), string::string_result::<236>, None),
    spec("Object", "Asc", Some(237), string::string_scalar::<237>, None),
    spec("Object", "EqualEqual_BoolBool", Some(242), scalar::boolean::<242, 2>, None),
    spec("Object", "NotEqual_BoolBool", Some(243), scalar::boolean::<243, 2>, None),
    spec("Object", "FMin", Some(244), scalar::float::<244, 2>, None),
    spec("Object", "FMax", Some(245), scalar::float::<245, 2>, None),
    spec("Object", "FClamp", Some(246), scalar::float::<246, 3>, None),
    spec("Object", "Lerp", Some(247), scalar::float::<247, 3>, None),
    spec("Object", "Smerp", Some(248), scalar::float::<248, 3>, None),
    spec("Object", "Min", Some(249), scalar::integer::<249, 2>, None),
    spec("Object", "Max", Some(250), scalar::integer::<250, 2>, None),
    spec("Object", "Clamp", Some(251), scalar::integer::<251, 3>, None),
    spec("Object", "VRand", Some(252), rng::vrand, None),
    spec("Object", "EqualEqual_NameName", Some(254), object::name_identity::<254>, None),
    spec("Object", "NotEqual_NameName", Some(255), object::name_identity::<255>, None),
    spec("Object", "ClassIsChildOf", Some(258), object::class_is_child_of, None),
    spec("Object", "LessLess_VectorRotator", Some(275), vector::rotate::<false>, None),
    spec("Object", "GreaterGreater_VectorRotator", Some(276), vector::rotate::<true>, None),
    spec("Object", "IsInState", Some(281), state::is_in_state, None),
    spec("Object", "GetStateName", Some(284), state::get_state_name, None),
    spec("Object", "Multiply_RotatorFloat", Some(287), vector::rotator_scalar::<287>, None),
    spec("Object", "Multiply_FloatRotator", Some(288), vector::scalar_rotator::<288>, None),
    spec("Object", "Divide_RotatorFloat", Some(289), vector::rotator_scalar::<289>, None),
    spec("Object", "MultiplyEqual_RotatorFloat", Some(290), vector::rotator_assign::<290>, None),
    spec("Object", "DivideEqual_RotatorFloat", Some(291), vector::rotator_assign::<291>, None),
    spec("Object", "Multiply_VectorVector", Some(296), vector::vector_binary::<296>, None),
    spec("Object", "MultiplyEqual_VectorVector", Some(297), vector::vector_assign::<297>, None),
    spec("Object", "MirrorVectorByNormal", Some(300), vector::vector_binary::<300>, None),
    spec("Object", "IsA", Some(303), object::is_a, None),
    spec("Object", "Add_RotatorRotator", Some(316), vector::rotator_binary::<316>, None),
    spec("Object", "Subtract_RotatorRotator", Some(317), vector::rotator_binary::<317>, None),
    spec("Object", "AddEqual_RotatorRotator", Some(318), vector::rotator_assign::<318>, None),
    spec("Object", "SubtractEqual_RotatorRotator", Some(319), vector::rotator_assign::<319>, None),
    spec("Object", "RotRand", Some(320), rng::rotrand, None),
    spec("Object", "SaveConfig", Some(536), config::save_config, None),
    spec("Object", "RandRange", Some(1033), rng::rand_range, None),
];

const _: () = {
    // Named entries first, then strictly ascending indices: the by-index lookup binary-searches.
    let mut at = 1;
    while at < CORE_FRAME_FREE_NATIVES.len() {
        let (previous, current) =
            (CORE_FRAME_FREE_NATIVES[at - 1].native_index, CORE_FRAME_FREE_NATIVES[at].native_index);
        let ordered = match (previous, current) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(previous), Some(current)) => previous < current,
        };
        assert!(ordered, "CORE_FRAME_FREE_NATIVES must be sorted by native index");
        at += 1;
    }
};

/// `Object.GetEnum(Object, int) -> Name`: the name stored at a valid enum index, else `None`.
///
/// # Safety
/// `call` borrows storage for the validated `GetEnum` signature.
unsafe fn get_enum(
    access: CoreAccess<'_>,
    _object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    // The frame adapter zeroes its result before evaluating arguments.
    // SAFETY: the zero index is the canonical `NAME_None` spelling.
    unsafe {
        call.set_name(CallValue::Return, 0, [0; 4])?;
    }
    let enumeration = call.object(CallValue::Argument(0), 0)?;
    let index = call.int(CallValue::Argument(1), 0)?;
    let enum_class = access.native_class("Enum")?;
    if enumeration.is_null()
        || index < 0
        || !unsafe { crate::object_model::is_a(enumeration.cast(), enum_class.cast()) }
    {
        return Ok(());
    }
    let names = unsafe { &(*enumeration.cast::<UEnum>()).names };
    let (count, data) = (names.num, names.data.cast::<[u8; 4]>());
    if index < count && !data.is_null() {
        // SAFETY: bounds were checked against the live enum array; entries may be unaligned.
        unsafe {
            call.set_name(CallValue::Return, 0, data.add(index as usize).read_unaligned())?;
        }
    }
    Ok(())
}
