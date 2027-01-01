use std::mem::size_of;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{LoadIconW, IDI_APPLICATION, WM_APP};

pub const WM_TRAY_ICON: u32 = WM_APP + 1;

fn write_tip(dst: &mut [u16; 128], tip: &str) {
    dst.fill(0);
    for (i, unit) in tip.encode_utf16().take(dst.len() - 1).enumerate() {
        dst[i] = unit;
    }
}

/// Minimal Win32 system tray icon handle using `Shell_NotifyIconW`.
pub struct TrayIcon {
    hwnd: HWND,
    id: u32,
}

impl TrayIcon {
    pub fn add(hwnd: HWND, id: u32, tooltip: &str) -> Result<Self, String> {
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = id;
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.uCallbackMessage = WM_TRAY_ICON;
        data.hIcon = unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) };
        write_tip(&mut data.szTip, tooltip);

        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
        if ok == 0 {
            return Err("Shell_NotifyIconW(NIM_ADD) failed".to_string());
        }
        Ok(Self { hwnd, id })
    }

    pub fn set_tooltip(&self, tooltip: &str) -> bool {
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = self.hwnd;
        data.uID = self.id;
        data.uFlags = NIF_TIP;
        write_tip(&mut data.szTip, tooltip);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) != 0 }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = self.hwnd;
        data.uID = self.id;
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &data);
        }
    }
}
