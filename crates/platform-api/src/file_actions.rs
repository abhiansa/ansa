//! Native file actions used by the launcher.

use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::path::Path;

/// Reads at most `limit` bytes of a local file without following a leaf
/// symlink or requesting hydration from the native cloud-files provider.
pub fn read_preview(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    #[cfg(target_os = "macos")]
    let _policy = mac_preview_policy::NoHydration::enter()?;
    if preview_needs_local_copy(path)? {
        return Ok(None);
    }
    let Some(file) = open_local_preview(path)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

fn open_local_preview(path: &Path) -> io::Result<Option<File>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // OPEN_NO_RECALL | OPEN_REPARSE_POINT.
        options.custom_flags(0x0030_0000);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x0044_1400 != 0 {
            return Ok(None);
        }
    }
    Ok(metadata.is_file().then_some(file))
}

#[cfg(target_os = "macos")]
mod mac_preview_policy {
    use std::io;

    const VFS_MATERIALIZE_DATALESS_FILES: i32 = 3;
    const SCOPE_THREAD: i32 = 1;
    const MATERIALIZE_OFF: i32 = 1;

    unsafe extern "C" {
        fn getiopolicy_np(kind: i32, scope: i32) -> i32;
        fn setiopolicy_np(kind: i32, scope: i32, policy: i32) -> i32;
    }

    pub(super) struct NoHydration(i32);

    impl NoHydration {
        pub(super) fn enter() -> io::Result<Self> {
            // SAFETY: these are Darwin's documented integer policy arguments.
            unsafe {
                let old = getiopolicy_np(VFS_MATERIALIZE_DATALESS_FILES, SCOPE_THREAD);
                if old < 0
                    || setiopolicy_np(
                        VFS_MATERIALIZE_DATALESS_FILES,
                        SCOPE_THREAD,
                        MATERIALIZE_OFF,
                    ) != 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(Self(old))
            }
        }
    }

    impl Drop for NoHydration {
        fn drop(&mut self) {
            // SAFETY: restore the previously observed policy on this thread.
            unsafe { setiopolicy_np(VFS_MATERIALIZE_DATALESS_FILES, SCOPE_THREAD, self.0) };
        }
    }
}

/// Whether preview should skip a cloud-only or potentially remote file.
pub fn preview_needs_local_copy(path: &Path) -> io::Result<bool> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::mem::MaybeUninit;
        use std::os::unix::ffi::OsStrExt;
        let path = CString::new(path.as_os_str().as_bytes())?;
        let mut info = MaybeUninit::<libc::stat>::uninit();
        // SAFETY: lstat writes a stat record on success; it does not open the file.
        if unsafe { libc::lstat(path.as_ptr(), info.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SF_DATALESS is the Darwin flag for a file with no local content.
        Ok(unsafe { info.assume_init() }.st_flags & 0x4000_0000 != 0)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        Ok(path.symlink_metadata()?.file_attributes() & 0x0044_1000 != 0)
    }
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::mem::MaybeUninit;
        use std::os::unix::ffi::OsStrExt;
        let path = CString::new(path.as_os_str().as_bytes())?;
        let mut info = MaybeUninit::<libc::statfs>::uninit();
        // SAFETY: statfs writes a statfs record on success without opening the file.
        if unsafe { libc::statfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // Linux has no universal offline-file attribute. Skip FUSE (used by
        // GVfs and cloud mounts), NFS, SMB/CIFS, and 9P rather than reading them.
        const SMB: u32 = 0x517b;
        const CIFS: u32 = 0xff53_4d42;
        const SMB2: u32 = 0xfe53_4d42;
        const PLAN9: u32 = 0x0102_1997;
        let filesystem = unsafe { info.assume_init() }.f_type as u32;
        Ok(filesystem == libc::FUSE_SUPER_MAGIC as u32
            || filesystem == libc::NFS_SUPER_MAGIC as u32
            || matches!(filesystem, SMB | SMB2 | CIFS | PLAN9))
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = path;
        Ok(false)
    }
}

/// Moves an item to the desktop trash. Never substitutes permanent deletion.
pub fn trash(path: &str) -> Result<(), String> {
    #[cfg(windows)]
    return ansa_platform_windows::trash_file(path);
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSFileManager, NSString, NSURL};
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, None)
            .map_err(|error| error.to_string())
    }
    #[cfg(target_os = "linux")]
    return run_desktop_tool("gio", &["trash", "--", path]);
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    Err(format!("Trash is unavailable for {path} on this platform."))
}

/// Opens the platform's sharing UI for the selected item.
pub fn share(
    path: &str,
    directory: bool,
    owner: Option<raw_window_handle::WindowHandle<'_>>,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        let Some(raw_window_handle::RawWindowHandle::Win32(window)) =
            owner.map(|owner| owner.as_raw())
        else {
            return Err("The launcher window is unavailable.".into());
        };
        ansa_platform_windows::share_file(path, directory, window.hwnd.get())
    }
    #[cfg(target_os = "macos")]
    {
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSSharingServicePicker, NSView};
        use objc2_foundation::{NSArray, NSRectEdge, NSString, NSURL};
        let Some(raw_window_handle::RawWindowHandle::AppKit(window)) =
            owner.map(|owner| owner.as_raw())
        else {
            return Err("The launcher window is unavailable.".into());
        };
        let mtm = MainThreadMarker::new().ok_or("Sharing requires the main thread.")?;
        let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(path), directory);
        let items = NSArray::from_retained_slice(&[url.into()]);
        // SAFETY: the caller keeps the AppKit handle's window alive for this
        // call. AppKit supplies its NSView and NSURL is a valid sharing item.
        let view = unsafe { window.ns_view.cast::<NSView>().as_ref() };
        let picker = unsafe { NSSharingServicePicker::initWithItems(mtm.alloc(), &items) };
        picker.showRelativeToRect_ofView_preferredEdge(view.bounds(), view, NSRectEdge::MaxY);
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        let _ = owner;
        if directory {
            return Err(
                "Sharing via email requires a file. Choose a file inside this folder.".into(),
            );
        }
        run_desktop_tool("xdg-email", &["--attach", path])
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = (path, directory, owner);
        Err("File sharing is unavailable on this platform.".into())
    }
}

#[cfg(target_os = "linux")]
fn run_desktop_tool(tool: &str, args: &[&str]) -> Result<(), String> {
    let output = std::process::Command::new(tool)
        .args(args)
        .output()
        .map_err(|error| format!("{tool} is unavailable: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let detail = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "{tool} failed ({}). {}",
            output.status,
            detail.trim()
        ))
    }
}
