//! Browser memory boundary for the indexed retail overlay verifier.

use hp2_bootstrap_paths::bootstrap_paths::RetailByteVerifier;
use std::cell::RefCell;

#[derive(Default)]
struct State {
    input: Vec<u8>,
    text: String,
    verifier: Option<RetailByteVerifier>,
}

thread_local! { static STATE: RefCell<State> = RefCell::default(); }

#[unsafe(no_mangle)]
pub extern "C" fn hp2_web_verify_buffer(len: u32) -> usize {
    STATE.with_borrow_mut(|state| {
        state.input.resize(len as usize, 0);
        state.input.as_mut_ptr() as usize
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn hp2_web_verify_begin(manifest_len: u32) -> u32 {
    STATE.with_borrow_mut(|state| {
        state.verifier = None;
        let result = state.input.split_at_checked(manifest_len as usize)
            .ok_or_else(|| "Invalid manifest length".to_owned())
            .and_then(|(manifest, checksums)| RetailByteVerifier::new(manifest, checksums));
        match result {
            Ok(verifier) => { state.verifier = Some(verifier); 1 }
            Err(error) => { state.text = error; 0 }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn hp2_web_verify_next() -> u32 {
    STATE.with_borrow_mut(|state| {
        state.text = state.verifier.as_mut().and_then(RetailByteVerifier::next_path)
            .unwrap_or_default().to_owned();
        state.text.len() as u32
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn hp2_web_verify_file(path_len: u32) -> u32 {
    STATE.with_borrow_mut(|state| {
        let result = (|| {
            let (path, content) = state.input.split_at_checked(path_len as usize).ok_or("Invalid input size")?;
            let path = std::str::from_utf8(path).map_err(|_| "Invalid UTF-8 path")?;
            state.verifier.as_mut().ok_or("No retail verifier")?.verify_next(path, content)
        })();
        match result {
            Ok(()) => 1,
            Err(error) => { state.text = error; 0 }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn hp2_web_verify_text_ptr() -> usize {
    STATE.with_borrow(|state| state.text.as_ptr() as usize)
}

#[unsafe(no_mangle)]
pub extern "C" fn hp2_web_verify_text_len() -> u32 {
    STATE.with_borrow(|state| state.text.len() as u32)
}
