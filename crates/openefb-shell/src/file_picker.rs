//! The dialogs of the file system of Windows for the shell of efbX.
//!
//! The original connector owns the window of efbX and opens the dialog of the
//! file system in it: the folder of the backups, the folder of the simulator
//! and the files that the frontend uploads. The port splits the connector and
//! the window, so the shell of the port opens the dialogs and the connector
//! waits for their answer through the seam of the picker of the paths.
//!
//! The source is the decompiled `BrowserWindow.cs` and `WebServer.cs` of the
//! connector under `tools/work/decompiled/efbX/efbPro_Connector/`: the
//! dialogs of the folders at the line 1197 of the first file and the dialog of
//! the files at the line 1202, and the route of the picker of the files at the
//! line 44359 of the second file.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use openefb_server::{PathPicker, PathPickerAnswer};
use tracing::warn;
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Shell::{
    SHBrowseForFolderW, SHGetPathFromIDListW, SHParseDisplayName, BIF_NEWDIALOGSTYLE,
    BIF_RETURNONLYFSDIRS, BROWSEINFOW,
};

/// The time that the shell waits for the window of efbX before it refuses to
/// open a dialog.
///
/// The original answers the refusal of the window with the number 503. The
/// port waits for the window of the shell, because the window appears after
/// the connector starts.
const OWNER_WAIT: Duration = Duration::from_secs(30);

/// The time between two looks for the window of efbX.
const OWNER_POLL: Duration = Duration::from_millis(100);

/// The most characters of the path of a file that the dialog of Windows
/// accepts.
const MAX_PATH_CHARS: usize = 260;

/// The dialogs of the file system of Windows.
///
/// The original opens the dialogs in the window of efbX. The port opens them
/// in the window of the shell, because the connector has no window of its own.
pub struct ShellPathPicker {
    /// The window that owns the dialogs.
    ///
    /// The handle of the window belongs to the thread of the shell, so the
    /// picker keeps its number instead of the handle itself.
    owner: Arc<Mutex<Option<isize>>>,
}

impl ShellPathPicker {
    /// Builds the dialogs of the file system.
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            owner: Arc::new(Mutex::new(None)),
        })
    }

    /// Names the window that owns the dialogs.
    ///
    /// The original opens the dialogs in the window of efbX. The port opens
    /// them in the window of the shell, which holds the frontend.
    pub fn set_owner(&self, owner: HWND) {
        match self.owner.lock() {
            Ok(mut configured) => *configured = Some(owner.0 as isize),
            Err(_) => warn!("The window of the dialogs of the file system could not be named"),
        }
    }

    /// The window that owns the dialogs, for the callers that wait for it.
    fn owner_slot(&self) -> Arc<Mutex<Option<isize>>> {
        Arc::clone(&self.owner)
    }
}

impl PathPicker for ShellPathPicker {
    /// Asks the pilot for a folder.
    ///
    /// The original opens the dialog of the folders of Windows with the title
    /// of the setting and the folder that the pilot chose the last time.
    fn pick_folder<'a>(
        &'a self,
        current: Option<&'a Path>,
        title: &'a str,
        _key: &'a str,
    ) -> PathPickerAnswer<'a> {
        let owner = self.owner_slot();
        let current = current.map(|path| path.to_path_buf());
        let title = title.to_owned();
        Box::pin(async move {
            let owner = wait_for_owner(owner).await?;
            let (sender, receiver) = tokio::sync::oneshot::channel();
            std::thread::spawn(move || {
                let answer = open_folder_dialog(owner, &title, current.as_deref());
                let _ = sender.send(answer);
            });
            receiver
                .await
                .map_err(|_| "The dialog of the file system was closed.".to_owned())?
        })
    }

    /// Asks the pilot for a file.
    ///
    /// The original opens the dialog of the files of Windows with the title
    /// and the filter of the file that the frontend asked for.
    fn pick_file<'a>(&'a self, title: &'a str, filter: &'a str) -> PathPickerAnswer<'a> {
        let owner = self.owner_slot();
        let title = title.to_owned();
        let filter = filter.to_owned();
        Box::pin(async move {
            let owner = wait_for_owner(owner).await?;
            let (sender, receiver) = tokio::sync::oneshot::channel();
            std::thread::spawn(move || {
                let answer = open_file_dialog(owner, &title, &filter);
                let _ = sender.send(answer);
            });
            receiver
                .await
                .map_err(|_| "The dialog of the file system was closed.".to_owned())?
        })
    }
}

/// Waits for the window of efbX.
///
/// The original opens the dialogs in the window that it owns. The port waits
/// for the window of the shell, because the connector starts before the
/// window appears.
async fn wait_for_owner(owner: Arc<Mutex<Option<isize>>>) -> Result<isize, String> {
    let attempts = OWNER_WAIT.as_millis() / OWNER_POLL.as_millis().max(1);
    for _ in 0..attempts {
        if let Ok(configured) = owner.lock() {
            if let Some(window) = *configured {
                return Ok(window);
            }
        }
        tokio::time::sleep(OWNER_POLL).await;
    }
    // The original answers the refusal of the window with the number 503.
    Err("gui_not_available".to_owned())
}

/// Opens the dialog of the files of Windows.
///
/// The original opens the dialog of WPF with the title of the file, the filter
/// of the file and the check that the file exists. The port opens the dialog
/// of Win32 with the same title and the same filter.
fn open_file_dialog(owner: isize, title: &str, filter: &str) -> Result<Option<PathBuf>, String> {
    let title = HSTRING::from(title);
    let filter = HSTRING::from(win32_filter(filter));
    let mut file = [0_u16; MAX_PATH_CHARS];
    let mut options = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND(owner as *mut core::ffi::c_void),
        lpstrFilter: PCWSTR(filter.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_HIDEREADONLY
            | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    let accepted = unsafe { GetOpenFileNameW(&mut options) };
    if !accepted.as_bool() {
        // The original treats the closing of the dialog without a choice as
        // the cancellation of the pilot.
        return Ok(None);
    }
    Ok(path_of(&file))
}

/// Opens the dialog of the folders of Windows.
///
/// The original opens the dialog of WPF with the title of the setting and the
/// folder that the pilot chose the last time. The port opens the dialog of
/// the shell of Windows with the same title.
fn open_folder_dialog(
    owner: isize,
    title: &str,
    current: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    let title = HSTRING::from(title);
    let mut display = [0_u16; MAX_PATH_CHARS];
    // The dialog of Windows starts in the folder that the pilot chose the
    // last time, like the dialog of WPF of the original.
    let root = current.and_then(|path| {
        let name = HSTRING::from(path.as_os_str());
        let mut item = std::ptr::null_mut();
        let parsed = unsafe {
            SHParseDisplayName(
                PCWSTR(name.as_ptr()),
                None::<&windows::Win32::System::Com::IBindCtx>,
                &mut item,
                0,
                None,
            )
        };
        if parsed.is_err() || item.is_null() {
            None
        } else {
            Some(item)
        }
    });
    let options = BROWSEINFOW {
        hwndOwner: HWND(owner as *mut core::ffi::c_void),
        pidlRoot: root.unwrap_or(std::ptr::null_mut()),
        pszDisplayName: PWSTR(display.as_mut_ptr()),
        lpszTitle: PCWSTR(title.as_ptr()),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        lpfn: None,
        lParam: LPARAM(0),
        iImage: 0,
    };
    let item = unsafe { SHBrowseForFolderW(&options) };
    if let Some(root) = root {
        unsafe { CoTaskMemFree(Some(root.cast())) };
    }
    if item.is_null() {
        // The original treats the closing of the dialog without a choice as
        // the cancellation of the pilot.
        return Ok(None);
    }
    let mut path = [0_u16; MAX_PATH_CHARS];
    let accepted = unsafe { SHGetPathFromIDListW(item, &mut path) };
    unsafe { CoTaskMemFree(Some(item.cast())) };
    if !accepted.as_bool() {
        return Ok(None);
    }
    Ok(path_of(&path))
}

/// The path of a buffer of wide characters of Windows.
fn path_of(buffer: &[u16]) -> Option<PathBuf> {
    let length = buffer
        .iter()
        .position(|character| *character == 0)
        .unwrap_or(buffer.len());
    if length == 0 {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&buffer[..length])))
}

/// The filter of the files in the words of the dialog of Win32.
///
/// The original names the files with the filter of WPF, which separates the
/// name of a group of files from its patterns with a bar. The dialog of Win32
/// wants the same groups with two bars at the end.
fn win32_filter(filter: &str) -> String {
    let mut groups = Vec::new();
    let mut parts = filter.split('|');
    while let Some(description) = parts.next() {
        let patterns = parts.next().unwrap_or_default();
        groups.push(format!("{description}|{patterns}"));
    }
    if groups.is_empty() {
        return String::new();
    }
    format!("{}||", groups.join("|"))
}

#[cfg(test)]
mod tests {
    use super::win32_filter;

    #[test]
    fn names_the_groups_of_the_files_in_the_words_of_win32() {
        assert_eq!(win32_filter("Images|*.png;*.jpg"), "Images|*.png;*.jpg||");
        assert_eq!(
            win32_filter("Images|*.png|All files|*.*"),
            "Images|*.png|All files|*.*||"
        );
    }
}
