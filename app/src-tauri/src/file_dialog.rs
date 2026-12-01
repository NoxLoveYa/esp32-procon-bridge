//! The native "open file" dialog for the `pick_firmware` command: an `IFileOpenDialog` owned by the app window, run on
//! its own thread so the webview keeps drawing while it is open (Better Cam's `file_dialog.rs`).
//!
//! One dialog serves both firmware sources: any of the files of a build folder (the folder is used) or one merged
//! image. The common file dialog cannot choose between a file and a folder in the same window.

use windows::core::{HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
    SIGDN_FILESYSPATH,
};

const TITLE: &str = "Choose the firmware: a file of a build folder (bootloader, partitions, firmware) or a merged image";

/// The file type list as (name, pattern) pairs: the firmware files first, then every file.
const FILTERS: [(&str, &str); 2] = [
    ("Firmware (*.bin;manifest.json)", "*.bin;manifest.json"),
    ("All files (*.*)", "*.*"),
];

/// `HRESULT_FROM_WIN32(ERROR_CANCELLED)`: what `Show` returns when the user closes the dialog.
const CANCELLED: HRESULT = HRESULT(0x8007_04C7_u32 as i32);

/// Show the dialog and wait for it: the full path of the chosen file, or `None` when the user cancelled. `owner` is the
/// window handle (`HWND` as an integer) the dialog belongs to. Blocks the calling thread for as long as the dialog is
/// open, so call it from a worker thread; the dialog itself runs on a thread of its own with a single-threaded COM
/// apartment, which the shell dialogs need.
pub fn pick_firmware(owner: Option<isize>) -> Result<Option<String>, String> {
    std::thread::Builder::new()
        .name("file dialog".into())
        .spawn(move || run_dialog(owner))
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|_| "the file dialog crashed".to_string())?
}

fn run_dialog(owner: Option<isize>) -> Result<Option<String>, String> {
    // SAFETY: plain COM calls on this thread; the strings the filter list points to live until `Show` returned.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|e| e.message())?;
        let result = show(owner);
        CoUninitialize();
        result
    }
}

/// # Safety
/// COM must be initialized on this thread.
unsafe fn show(owner: Option<isize>) -> Result<Option<String>, String> {
    let fail =
        |e: windows::core::Error| format!("{} (0x{:08X})", e.message().trim(), e.code().0 as u32);
    let dialog: IFileOpenDialog =
        CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).map_err(fail)?;

    let names: Vec<(HSTRING, HSTRING)> = FILTERS
        .iter()
        .map(|(n, p)| (HSTRING::from(*n), HSTRING::from(*p)))
        .collect();
    let specs: Vec<COMDLG_FILTERSPEC> = names
        .iter()
        .map(|(n, p)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(n.as_ptr()),
            pszSpec: PCWSTR(p.as_ptr()),
        })
        .collect();
    dialog.SetFileTypes(&specs).map_err(fail)?;
    dialog.SetFileTypeIndex(1).map_err(fail)?;
    dialog.SetTitle(&HSTRING::from(TITLE)).map_err(fail)?;
    let options = dialog.GetOptions().map_err(fail)?;
    dialog
        .SetOptions(options | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST)
        .map_err(fail)?;

    let hwnd = owner.map(|h| HWND(h as *mut core::ffi::c_void));
    match dialog.Show(hwnd) {
        Ok(()) => {}
        Err(e) if e.code() == CANCELLED => return Ok(None),
        Err(e) => return Err(fail(e)),
    }
    let item = dialog.GetResult().map_err(fail)?;
    let path = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(fail)?;
    let text = path.to_string().map_err(|e| e.to_string());
    CoTaskMemFree(Some(path.0 as *const core::ffi::c_void));
    text.map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filter_list_names_the_firmware_files_first_and_every_file_last() {
        assert_eq!(FILTERS[0].1, "*.bin;manifest.json");
        assert_eq!(FILTERS[1], ("All files (*.*)", "*.*"));
        assert!(CANCELLED.is_err());
    }
}
