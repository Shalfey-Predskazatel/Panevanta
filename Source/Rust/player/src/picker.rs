fn choose(owner: isize, folder: bool) -> windows::core::Result<PathBuf> {
    use windows::Win32::{System::Com::*, UI::Shell::*};
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let mut options =
                dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_FILEMUSTEXIST;
            if folder {
                options |= FOS_PICKFOLDERS;
            }
            dialog.SetOptions(options)?;
            dialog.Show(Some(HWND(owner as _)))?;
            let ptr = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = ptr.to_string();
            CoTaskMemFree(Some(ptr.as_ptr().cast()));
            Ok(PathBuf::from(path?))
        })();
        CoUninitialize();
        result
    }
}

