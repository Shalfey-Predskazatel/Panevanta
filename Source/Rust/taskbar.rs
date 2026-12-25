// Windows borrows a shared icon from this executable for the lifetime of the window.
pub fn install(hwnd: windows::Win32::Foundation::HWND) {
    use windows::{core::PCWSTR,Win32::{Foundation::{HINSTANCE,LPARAM,WPARAM},System::LibraryLoader::GetModuleHandleW,UI::WindowsAndMessaging::{LoadIconW,SendMessageW,WM_SETICON,ICON_BIG}}};
    unsafe {
        if let Ok(module)=GetModuleHandleW(None) {
            if let Ok(icon)=LoadIconW(Some(HINSTANCE(module.0)),PCWSTR(32512usize as *const u16)) {
                SendMessageW(hwnd,WM_SETICON,Some(WPARAM(ICON_BIG as usize)),Some(LPARAM(icon.0 as isize)));
            }
        }
    }
}