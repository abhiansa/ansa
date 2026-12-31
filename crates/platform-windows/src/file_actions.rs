use std::cell::RefCell;

use windows::core::{Interface, HSTRING};
use windows::ApplicationModel::DataTransfer::{DataRequestedEventArgs, DataTransferManager};
use windows::Foundation::TypedEventHandler;
use windows::Storage::{IStorageItem, StorageFile, StorageFolder};
use windows::Win32::Foundation::{HWND, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    FileOperation, IDataTransferManagerInterop, IFileOperation, IFileOperationProgressSink,
    IShellItem, SHCreateItemFromParsingName, FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NOERRORUI,
};
use windows_collections::IIterable;

struct Apartment(bool);

impl Apartment {
    fn enter() -> windows::core::Result<Self> {
        // SAFETY: initializes COM on this thread and is balanced by Drop.
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if result == RPC_E_CHANGED_MODE {
            return Ok(Self(false));
        }
        result.ok()?;
        Ok(Self(true))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: this guard balances a successful CoInitializeEx.
            unsafe { CoUninitialize() };
        }
    }
}

/// Requests a recyclable Shell file deletion.
pub fn trash_file(path: &str) -> Result<(), String> {
    let run = || -> windows::core::Result<bool> {
        let _apartment = Apartment::enter()?;
        let path = HSTRING::from(path);
        // SAFETY: COM is initialized and the shell path is owned for the call.
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(&path, None)?;
            let operation: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
            operation.SetOperationFlags(FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOF_NOERRORUI)?;
            operation.DeleteItem(&item, None::<&IFileOperationProgressSink>)?;
            operation.PerformOperations()?;
            Ok(operation.GetAnyOperationsAborted()?.as_bool())
        }
    };
    match run() {
        Ok(false)
            if std::fs::symlink_metadata(path)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            Ok(())
        }
        Ok(_) => Err("Windows did not move the item to the Recycle Bin.".into()),
        Err(error) => Err(format!(
            "Could not move the item to the Recycle Bin: {error}"
        )),
    }
}

thread_local! {
    static SHARE: RefCell<Option<(DataTransferManager, i64)>> = const { RefCell::new(None) };
}

/// Opens Windows Share owned by a live desktop window.
pub fn share_file(path: &str, directory: bool, hwnd: isize) -> Result<(), String> {
    let run = || -> windows::core::Result<()> {
        let _apartment = Apartment::enter()?;
        let hwnd = HWND(hwnd as *mut _);
        let interop = windows::core::factory::<DataTransferManager, IDataTransferManagerInterop>()?;
        // SAFETY: the launcher keeps its HWND alive on the current UI thread.
        let manager: DataTransferManager = unsafe { interop.GetForWindow(hwnd)? };
        clear_share_handler();
        let path = HSTRING::from(path);
        let handler = TypedEventHandler::<DataTransferManager, DataRequestedEventArgs>::new(
            move |_, args| {
                if let Some(args) = args.as_ref() {
                    let request = args.Request()?;
                    let deferral = request.GetDeferral()?;
                    let path = path.clone();
                    std::thread::spawn(move || {
                        let provide = || -> windows::core::Result<()> {
                            let _apartment = Apartment::enter()?;
                            let item: IStorageItem = if directory {
                                StorageFolder::GetFolderFromPathAsync(&path)?
                                    .get()?
                                    .cast()?
                            } else {
                                StorageFile::GetFileFromPathAsync(&path)?.get()?.cast()?
                            };
                            let data = request.Data()?;
                            data.Properties()?.SetTitle(&item.Name()?)?;
                            data.SetStorageItemsReadOnly(&IIterable::from(vec![Some(item)]))
                        };
                        if let Err(error) = provide() {
                            let _ = request.FailWithDisplayText(&HSTRING::from(format!(
                                "Could not share this item: {error}"
                            )));
                        }
                        let _ = deferral.Complete();
                    });
                }
                Ok(())
            },
        );
        let token = manager.DataRequested(&handler)?;
        SHARE.with(|current| *current.borrow_mut() = Some((manager, token)));
        // SAFETY: same live HWND used to obtain the transfer manager.
        let result = unsafe { interop.ShowShareUIForWindow(hwnd) };
        if result.is_err() {
            clear_share_handler();
        }
        result
    };
    run().map_err(|error| error.to_string())
}

fn clear_share_handler() {
    SHARE.with(|current| {
        if let Some((manager, token)) = current.borrow_mut().take() {
            let _ = manager.RemoveDataRequested(token);
        }
    });
}
