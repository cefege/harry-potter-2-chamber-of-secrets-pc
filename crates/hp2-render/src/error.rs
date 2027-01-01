//! Error types shared by the renderer policies.
//!
//! The ported `URender` phases report failure without detail: a native leaf,
//! service callback or allocation returned its failure status, and the phase
//! stops at that point. These types name that outcome without adding data the
//! original contract did not carry.

use core::fmt;

/// A render leaf, service callback or frame allocation reported failure; the
/// current render phase stops at the first such failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct RenderError;

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("render leaf or service reported failure")
    }
}

impl std::error::Error for RenderError {}

/// A FreeType/fontconfig/HarfBuzz text-layout service reported failure, or the
/// requested text could not be laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct TextLayoutError;

impl fmt::Display for TextLayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("native text layout service reported failure")
    }
}

impl std::error::Error for TextLayoutError {}
