//! Canonical StatLog native argument decoding; policy stays in `stat_log`.
//!
//! Every entry is a frame-free `NativeCall` handler. The call owner constructs and releases
//! the FString parameter storage on success and on error, so handlers only borrow the slots.
//! An out FString (`GetPlayerChecksum`, `GetChecksum`) is the call owner's copy-in/copy-out
//! slot: the policy writes the slot, and the owner copies it back to the caller's lvalue.

use hp2_abi::engine::generated::UObject;
use hp2_core::{
    canonical_vm_native::FrameFreeNativeSpec,
    core_access::{CoreAccess, RuntimeResult},
    script_call::{CallValue, NativeCall},
};
use std::ffi::c_void;

use crate::stat_log::{self, StatLogResult, StatLogServices};

pub(crate) static FRAME_FREE_NATIVES: [FrameFreeNativeSpec; 16] = [
    FrameFreeNativeSpec {
        class_name: "Engine.StatLog",
        function_name: "ExecuteLocalLogBatcher",
        native_index: None,
        handler: execute_local,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.StatLog",
        function_name: "ExecuteSilentLogBatcher",
        native_index: None,
        handler: execute_silent,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.StatLog",
        function_name: "BatchLocal",
        native_index: None,
        handler: batch_local,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.StatLog",
        function_name: "BrowseRelativeLocalURL",
        native_index: None,
        handler: browse_relative,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.StatLog",
        function_name: "ExecuteWorldLogBatcher",
        native_index: None,
        handler: execute_world,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.StatLog",
        function_name: "InitialCheck",
        native_index: None,
        handler: initial_check,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.StatLog",
        function_name: "LogMutator",
        native_index: None,
        handler: log_mutator,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.StatLog",
        function_name: "GetPlayerChecksum",
        native_index: None,
        handler: player_checksum,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.StatLog",
        function_name: "GetGMTRef",
        native_index: None,
        handler: gmt_ref,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.StatLog",
        function_name: "GetMapFileName",
        native_index: None,
        handler: map_file_name,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.StatLogFile",
        function_name: "OpenLog",
        native_index: None,
        handler: open_log,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.StatLogFile",
        function_name: "CloseLog",
        native_index: None,
        handler: close_log,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.StatLogFile",
        function_name: "Watermark",
        native_index: None,
        handler: watermark,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.StatLogFile",
        function_name: "GetChecksum",
        native_index: None,
        handler: checksum,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.StatLogFile",
        function_name: "FileFlush",
        native_index: None,
        handler: file_flush,
        default_for: None,
    },
    FrameFreeNativeSpec {
        class_name: "Engine.StatLogFile",
        function_name: "FileLog",
        native_index: None,
        handler: file_log,
        default_for: None,
    },
];

/// Address of the first argument's FString slot, owned by the call.
fn string_slot(call: &NativeCall<'_>) -> RuntimeResult<*mut c_void> {
    Ok(call.value_address(CallValue::Argument(0), 0)?.address.cast())
}

/// Runs `operation` against the call's FString argument slot.
fn string_argument(
    access: CoreAccess<'_>,
    call: &NativeCall<'_>,
    operation: impl FnOnce(&StatLogServices, *mut c_void) -> StatLogResult,
) -> RuntimeResult<()> {
    let text = string_slot(call)?;
    crate::stat_log_owner::with_services(&access, |services| operation(services, text))
}

unsafe fn execute_local(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    crate::stat_log_owner::with_services(&access, |services| unsafe {
        stat_log::execute_local_log_batcher(services, object.cast())
    })
}

unsafe fn execute_silent(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    crate::stat_log_owner::with_services(&access, |services| unsafe {
        stat_log::execute_silent_log_batcher(services, object.cast())
    })
}

unsafe fn batch_local(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    crate::stat_log_owner::with_services(&access, |services| {
        unsafe { stat_log::batch_local(services, object.cast()) };
        Ok(())
    })
}

unsafe fn browse_relative(
    access: CoreAccess<'_>,
    _: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    string_argument(access, call, |services, url| {
        unsafe { stat_log::browse_relative_local_url(services, url) };
        Ok(())
    })
}

unsafe fn execute_world(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    crate::stat_log_owner::with_services(&access, |services| unsafe {
        stat_log::execute_world_log_batcher(services, object.cast())
    })
}

unsafe fn initial_check(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let game = call.object(CallValue::Argument(0), 0)?.cast::<c_void>();
    crate::stat_log_owner::with_services(&access, |services| unsafe {
        stat_log::initial_check(services, object.cast(), game)
    })
}

unsafe fn log_mutator(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let mutator = call.object(CallValue::Argument(0), 0)?.cast::<c_void>();
    crate::stat_log_owner::with_services(&access, |services| {
        unsafe { stat_log::log_mutator(services, object.cast(), mutator) };
        Ok(())
    })
}

unsafe fn player_checksum(
    access: CoreAccess<'_>,
    _: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    let pawn = call.object(CallValue::Argument(0), 0)?.cast::<c_void>();
    let checksum = call.value_address(CallValue::Argument(1), 0)?.address.cast::<c_void>();
    crate::stat_log_owner::with_services(&access, |services| unsafe {
        stat_log::get_player_checksum(services, pawn, checksum)
    })
}

/// Runs a stat-log kernel that assigns a complete FString to the return slot, then publishes it.
fn string_result(
    access: CoreAccess<'_>,
    call: &mut NativeCall<'_>,
    write: impl FnOnce(&StatLogServices, *mut c_void) -> StatLogResult,
) -> RuntimeResult<()> {
    let result = call.value_address(CallValue::Return, 0)?.address.cast::<c_void>();
    crate::stat_log_owner::with_services(&access, |services| write(services, result))?;
    // SAFETY: the stat-log kernel assigned a complete canonical FString to the return slot.
    unsafe { call.mark_return_initialized() };
    Ok(())
}

unsafe fn gmt_ref(access: CoreAccess<'_>, _: *mut UObject, call: &mut NativeCall<'_>) -> RuntimeResult<()> {
    string_result(access, call, |services, result| {
        unsafe { stat_log::get_gmt_ref(services, result) };
        Ok(())
    })
}

unsafe fn map_file_name(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    string_result(access, call, |services, result| {
        unsafe { stat_log::get_map_file_name(services, object.cast(), result) };
        Ok(())
    })
}

unsafe fn open_log(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    crate::stat_log_owner::with_services(&access, |services| {
        unsafe { stat_log::open_log(services, object.cast(), hp2_core::lit!("../Logs").as_ptr().cast()) };
        Ok(())
    })
}

unsafe fn close_log(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    crate::stat_log_owner::with_services(&access, |services| {
        unsafe { stat_log::close_log(services, object.cast()) };
        Ok(())
    })
}

unsafe fn watermark(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    string_argument(access, call, |services, event| unsafe {
        stat_log::watermark(services, object.cast(), event)
    })
}

unsafe fn checksum(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    string_argument(access, call, |services, checksum| unsafe {
        stat_log::get_checksum(services, object.cast(), checksum)
    })
}

unsafe fn file_flush(
    access: CoreAccess<'_>,
    object: *mut UObject,
    _: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    crate::stat_log_owner::with_services(&access, |services| {
        unsafe { stat_log::file_flush(services, object.cast()) };
        Ok(())
    })
}

unsafe fn file_log(
    access: CoreAccess<'_>,
    object: *mut UObject,
    call: &mut NativeCall<'_>,
) -> RuntimeResult<()> {
    string_argument(access, call, |services, event| unsafe {
        stat_log::file_log(services, object.cast(), event)
    })
}
