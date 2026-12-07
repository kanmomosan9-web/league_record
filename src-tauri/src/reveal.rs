use std::path::{Path, PathBuf};

pub fn reveal(path: &Path) {
    let path: PathBuf = path.components().collect();
    std::thread::spawn(move || {
        use windows::core::HSTRING;
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
        use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};

        unsafe {
            let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let pidl = ILCreateFromPathW(&HSTRING::from(path.as_os_str()));
            if pidl.is_null() {
                log::error!("failed to resolve {}", path.display());
            } else {
                if let Err(e) = SHOpenFolderAndSelectItems(pidl, None, 0) {
                    log::error!("failed to open explorer for {}: {e}", path.display());
                }
                ILFree(Some(pidl));
            }
            if initialized {
                CoUninitialize();
            }
        }
    });
}

pub fn open_folder(folder: &Path) {
    let newest = std::fs::read_dir(folder).ok().and_then(|entries| {
        entries
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "mp4"))
            .max_by_key(|entry| entry.metadata().and_then(|m| m.modified()).ok())
            .map(|entry| entry.path())
    });
    reveal(newest.as_deref().unwrap_or(folder));
}
