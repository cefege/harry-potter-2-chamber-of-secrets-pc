//! RFC 4122 version-4 GUID shaping from `Core/Src/UnUnix.cpp`.
//!
//! The platform host supplies the 16 random bytes; Rust owns the GUID version
//! and variant bits.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static DETERMINISTIC: AtomicBool = AtomicBool::new(false);
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Replace the operating system's entropy for package GUIDs with a fixed sequence.
///
/// Called once at process start under `HP2_DETERMINISTIC_VERIFICATION=1` so two runs of the same
/// route write byte-identical saves. Normal play keeps random GUIDs: a GUID's only job is to be
/// unique, which a counter does not provide across processes.
pub fn use_deterministic_sequence() {
    DETERMINISTIC.store(true, Ordering::Relaxed);
}

/// The next 16 bytes of the deterministic sequence, or `None` in normal operation.
pub(crate) fn deterministic_entropy() -> Option<[u8; 16]> {
    if !DETERMINISTIC.load(Ordering::Relaxed) {
        return None;
    }
    Some(sequence_entropy(SEQUENCE.fetch_add(1, Ordering::Relaxed)))
}

fn sequence_entropy(counter: u64) -> [u8; 16] {
    let mut state = counter ^ 0x4850_325f_4755_4944;
    let mut bytes = [0; 16];
    for chunk in bytes.as_chunks_mut::<8>().0 {
        // SplitMix64.
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        chunk.copy_from_slice(&(z ^ (z >> 31)).to_le_bytes());
    }
    bytes
}

/// Host entropy provider required by GUID generation.
#[repr(C)]
pub struct Hp2GuidServices {
    /// Fill exactly 16 bytes using the platform CSPRNG.
    pub fill_entropy: unsafe extern "C" fn(bytes: *mut u8),
}

/// Fill a 16-byte GUID and set its RFC 4122 version-4 and variant bits.
///
/// # Safety
/// `guid` must be null or point to 16 writable bytes. `services` must remain
/// valid for the duration of the call, and its entropy callback must fill the
/// requested buffer.
pub unsafe fn generate(guid: *mut u8, services: &Hp2GuidServices) {
    if guid.is_null() {
        return;
    }

    unsafe {
        (services.fill_entropy)(guid);
        *guid.add(6) = (*guid.add(6) & 0x0f) | 0x40;
        *guid.add(8) = (*guid.add(8) & 0x3f) | 0x80;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn deterministic_sequence_is_stable_and_distinct() {
        assert_eq!(super::sequence_entropy(0), super::sequence_entropy(0));
        assert_ne!(super::sequence_entropy(0), super::sequence_entropy(1));
    }

    use super::{Hp2GuidServices, generate};

    unsafe extern "C" fn fill_sequence(bytes: *mut u8) {
        for index in 0..16 {
            // SAFETY: the generation contract supplies a writable 16-byte buffer.
            unsafe { *bytes.add(index) = index as u8 };
        }
    }

    #[test]
    fn generation_preserves_entropy_except_for_version_and_variant_bits() {
        let services = Hp2GuidServices {
            fill_entropy: fill_sequence,
        };
        let mut guid = [0; 16];
        // SAFETY: `guid` is exactly 16 writable bytes.
        unsafe { generate(guid.as_mut_ptr(), &services) };

        assert_eq!(
            guid,
            [0, 1, 2, 3, 4, 5, 0x46, 7, 0x88, 9, 10, 11, 12, 13, 14, 15]
        );
    }
}
