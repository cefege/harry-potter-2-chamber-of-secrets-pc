//! Standard Windows "Open" dialogs (`IFileOpenDialog`) for choosing a folder or a file.
//!
//! Used by the game's first run before any game window exists, so dialogs have no owner.
//! Cancelling is an ordinary outcome (`Ok(None)`); a dialog that cannot be created is an error.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use windows::Win32::Foundation::{ERROR_CANCELLED, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FILEOPENDIALOGOPTIONS, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
};
use windows::core::{HRESULT, HSTRING, PCWSTR};

/// One entry of the dialog's file-type list: a label and `;`-separated patterns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileType<'a> {
    pub label: &'a str,
    pub patterns: &'a str,
}

/// Lets the player choose an existing folder. `Ok(None)` when they cancel.
///
/// # Errors
/// Fails when COM or the dialog cannot be created, or the choice is not a file-system path.
pub fn pick_folder(title: &str) -> Result<Option<PathBuf>, String> {
    pick(title, FOS_PICKFOLDERS | FOS_PATHMUSTEXIST, &[])
}

/// Lets the player choose an existing file of one of `types`. `Ok(None)` when they cancel.
///
/// # Errors
/// Fails when COM or the dialog cannot be created, or the choice is not a file-system path.
pub fn pick_file(title: &str, types: &[FileType<'_>]) -> Result<Option<PathBuf>, String> {
    pick(title, FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST, types)
}

/// Balances a successful `CoInitializeEx` on the dialog thread.
struct ComApartment {
    initialized: bool,
}

impl ComApartment {
    fn enter() -> Result<Self, String> {
        // SAFETY: plain COM initialization of the calling thread; balanced in Drop.
        let status =
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        if status == RPC_E_CHANGED_MODE {
            // The thread already joined a multithreaded apartment; the dialog still works
            // there and that apartment's owner balances its own initialization.
            return Ok(Self { initialized: false });
        }
        status
            .ok()
            .map_err(|error| format!("COM is unavailable: {error}"))?;
        Ok(Self { initialized: true })
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: balances the successful CoInitializeEx above on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

fn pick(
    title: &str,
    options: FILEOPENDIALOGOPTIONS,
    types: &[FileType<'_>],
) -> Result<Option<PathBuf>, String> {
    let _apartment = ComApartment::enter()?;
    // SAFETY: COM is initialized on this thread for the lifetime of every interface below;
    // the interfaces are released before `_apartment` uninitializes it.
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
            .map_err(|error| format!("cannot create the Open dialog: {error}"))?;
        let current = dialog.GetOptions().map_err(|error| error.to_string())?;
        dialog
            .SetOptions(current | options | FOS_FORCEFILESYSTEM)
            .map_err(|error| error.to_string())?;
        let title = HSTRING::from(title);
        dialog.SetTitle(&title).map_err(|error| error.to_string())?;
        // The filter strings must stay alive until the dialog has copied them.
        let labels: Vec<HSTRING> = types.iter().map(|kind| HSTRING::from(kind.label)).collect();
        let patterns: Vec<HSTRING> = types
            .iter()
            .map(|kind| HSTRING::from(kind.patterns))
            .collect();
        let specs: Vec<COMDLG_FILTERSPEC> = labels
            .iter()
            .zip(&patterns)
            .map(|(label, pattern)| COMDLG_FILTERSPEC {
                pszName: PCWSTR(label.as_ptr()),
                pszSpec: PCWSTR(pattern.as_ptr()),
            })
            .collect();
        if !specs.is_empty() {
            dialog
                .SetFileTypes(&specs)
                .map_err(|error| error.to_string())?;
        }
        if let Err(error) = dialog.Show(None) {
            return if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                Ok(None)
            } else {
                Err(format!("the Open dialog failed: {error}"))
            };
        }
        let item = dialog.GetResult().map_err(|error| error.to_string())?;
        let name = item
            .GetDisplayName(SIGDN_FILESYSPATH)
            .map_err(|error| format!("the choice is not a file-system path: {error}"))?;
        let path = OsString::from_wide(name.as_wide());
        CoTaskMemFree(Some(name.0.cast_const().cast()));
        Ok(Some(PathBuf::from(path)))
    }
}
