//! The Objective-C runtime entry points shared by the macOS AppKit adapters.
//!
//! One declaration per symbol keeps every caller on the same C signature.
//! `objc_msgSend` is declared untyped; each call site converts it with
//! [`msg_send_fn`] to the exact signature of the message it sends (arm64 has one
//! `objc_msgSend` entry point for every message, including struct returns).

use std::ffi::{c_char, c_void};

#[link(name = "objc", kind = "dylib")]
unsafe extern "C" {
    /// `Class objc_getClass(const char *name)`.
    pub(crate) fn objc_getClass(name: *const c_char) -> *mut c_void;
    /// `SEL sel_registerName(const char *str)`.
    pub(crate) fn sel_registerName(name: *const c_char) -> *mut c_void;
    /// Untyped `objc_msgSend`; convert with [`msg_send_fn`] before calling.
    pub(crate) fn objc_msgSend();
}

/// Reinterprets `objc_msgSend` as the function-pointer type `F`.
///
/// # Safety
/// `F` must be an `unsafe extern "C" fn` type whose parameters are the receiver,
/// the selector and the message arguments, and whose return type matches the
/// Objective-C method that every call through the result dispatches to.
pub(crate) unsafe fn msg_send_fn<F: Copy>() -> F {
    const { assert!(size_of::<F>() == size_of::<unsafe extern "C" fn()>()) };
    let entry: unsafe extern "C" fn() = objc_msgSend;
    // SAFETY: `F` is a function pointer of the same size (checked above); the
    // caller guarantees it matches the dispatched method's ABI signature.
    unsafe { std::mem::transmute_copy(&entry) }
}
