//! Authored gameplay policy; retail compatibility details live behind concrete adapters.

pub mod flipendo;
// The retail adapter is reachable only through the compiled catalog's authored descriptor.
#[cfg(feature = "compiled-script-catalog")]
pub(crate) mod retail;
