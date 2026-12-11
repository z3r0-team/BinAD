use std::path::Path;

use crate::models::GlassMode;

#[cfg(target_os = "windows")]
pub fn apply_rounded_corners(win: &tauri::WebviewWindow) {
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    };

    if let Ok(raw_hwnd) = win.hwnd() {
        let hwnd = raw_hwnd.0 as windows_sys::Win32::Foundation::HWND;
        let pref: u32 = DWMWCP_ROUND as u32;
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                &pref as *const u32 as *const std::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn apply_rounded_corners(_win: &tauri::WebviewWindow) {}

#[cfg(target_os = "windows")]
pub fn apply_immersive_dark_mode(win: &tauri::WebviewWindow, dark: bool) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};

    if let Ok(raw_hwnd) = win.hwnd() {
        let hwnd = raw_hwnd.0 as windows_sys::Win32::Foundation::HWND;
        let val: i32 = if dark { 1 } else { 0 };
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                &val as *const i32 as *const std::ffi::c_void,
                std::mem::size_of::<i32>() as u32,
            );
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn apply_immersive_dark_mode(_win: &tauri::WebviewWindow, _dark: bool) {}

#[cfg(target_os = "windows")]
pub fn apply_window_appearance(win: &tauri::WebviewWindow, dark: bool, glass_mode: GlassMode) {
    let tint: (u8, u8, u8, u8) = match (glass_mode, dark) {
        (GlassMode::Clear, false) => (248, 248, 252, 56),
        (GlassMode::Clear, true) => (14, 15, 20, 78),
        (GlassMode::Balanced, false) => (246, 246, 250, 122),
        (GlassMode::Balanced, true) => (18, 19, 24, 142),
        (GlassMode::Solid, false) => (245, 245, 247, 248),
        (GlassMode::Solid, true) => (18, 19, 22, 250),
    };

    let _ = window_vibrancy::clear_mica(win);
    if window_vibrancy::apply_acrylic(win, Some(tint)).is_err() {
        let _ = window_vibrancy::apply_mica(win, Some(dark));
    }
    apply_immersive_dark_mode(win, dark);
    apply_rounded_corners(win);
}

#[cfg(not(target_os = "windows"))]
pub fn apply_window_appearance(_win: &tauri::WebviewWindow, _dark: bool, _glass_mode: GlassMode) {}

/// Places a real OS file reference (`CF_HDROP`) onto the Windows clipboard so the user can
/// press Ctrl+V directly in Discord, WhatsApp, Explorer, FL Studio, Ableton, or Premiere.
#[cfg(target_os = "windows")]
pub fn copy_file_to_clipboard(path: &Path) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{GlobalFree, POINT};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
    };
    use windows_sys::Win32::UI::Shell::DROPFILES;

    const CF_HDROP: u32 = 15;

    if !path.exists() {
        return Err(format!("File not found: {}", path.display()));
    }

    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let raw_str = abs.to_string_lossy();
    let clean_str = raw_str.strip_prefix(r"\\?\").unwrap_or(&raw_str);

    let mut wide: Vec<u16> = OsStr::new(clean_str).encode_wide().collect();
    wide.push(0); // end of first filename
    wide.push(0); // end of file list (double null)

    let header_size = std::mem::size_of::<DROPFILES>();
    let bytes_len = wide.len() * std::mem::size_of::<u16>();
    let total_size = header_size + bytes_len;

    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_size);
        if hmem.is_null() {
            return Err("Failed allocating clipboard memory".to_string());
        }

        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            let _ = GlobalFree(hmem);
            return Err("Failed locking clipboard memory".to_string());
        }

        let drop_header = DROPFILES {
            pFiles: header_size as u32,
            pt: POINT { x: 0, y: 0 },
            fNC: 0,
            fWide: 1,
        };
        std::ptr::copy_nonoverlapping(
            &drop_header as *const DROPFILES as *const u8,
            ptr,
            header_size,
        );
        std::ptr::copy_nonoverlapping(
            wide.as_ptr() as *const u8,
            ptr.add(header_size),
            bytes_len,
        );
        GlobalUnlock(hmem);

        let mut opened = false;
        for _ in 0..5 {
            if OpenClipboard(std::ptr::null_mut()) != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }

        if !opened {
            let _ = GlobalFree(hmem);
            return Err("Clipboard is busy — try again".to_string());
        }

        EmptyClipboard();
        let set_res = SetClipboardData(CF_HDROP, hmem);
        CloseClipboard();

        if set_res.is_null() {
            let _ = GlobalFree(hmem);
            return Err("Failed writing file to clipboard".to_string());
        }
    }

    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn copy_file_to_clipboard(_path: &Path) -> Result<(), String> {
    Err("File clipboard copy is not configured on this OS yet".to_string())
}
