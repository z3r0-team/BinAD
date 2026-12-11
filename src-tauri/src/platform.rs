use std::path::Path;

use bad_core::models::GlassMode;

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

#[cfg(target_os = "macos")]
pub fn apply_window_appearance(win: &tauri::WebviewWindow, dark: bool, glass_mode: GlassMode) {
    use tauri::Theme;
    use window_vibrancy::{
        apply_vibrancy, clear_vibrancy, NSVisualEffectMaterial, NSVisualEffectState,
    };

    let _ = win.set_theme(Some(if dark { Theme::Dark } else { Theme::Light }));
    let _ = clear_vibrancy(win);

    match glass_mode {
        GlassMode::Clear => {
            let _ = apply_vibrancy(
                win,
                NSVisualEffectMaterial::HudWindow,
                Some(NSVisualEffectState::Active),
                Some(12.0),
            );
        }
        GlassMode::Balanced => {
            let _ = apply_vibrancy(
                win,
                NSVisualEffectMaterial::UnderWindowBackground,
                Some(NSVisualEffectState::Active),
                Some(12.0),
            );
        }
        GlassMode::Solid => {}
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn apply_window_appearance(_win: &tauri::WebviewWindow, _dark: bool, _glass_mode: GlassMode) {}

/// Copies an OS file reference onto the system clipboard so the user can press Ctrl+V / Cmd+V
/// directly into Discord, Explorer/Finder, or a DAW.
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
    wide.push(0);
    wide.push(0);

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

#[cfg(target_os = "macos")]
pub fn copy_file_to_clipboard(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("File not found: {}", path.display()));
    }
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let escaped = abs
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let script = format!("set the clipboard to (POSIX file \"{}\")", escaped);
    let status = std::process::Command::new("osascript")
        .args(["-e", &script])
        .status()
        .map_err(|e| format!("Failed invoking osascript: {}", e))?;
    if status.success() {
        Ok(())
    } else {
        Err("Failed writing file to macOS clipboard".to_string())
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn copy_file_to_clipboard(_path: &Path) -> Result<(), String> {
    Err("File clipboard copy is not supported on this platform".to_string())
}
