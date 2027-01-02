use crate::icon;
use std::mem::size_of;
use std::ptr;
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW,
    GetWindowThreadProcessId, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow,
    TrackPopupMenu, TranslateMessage, MF_SEPARATOR, MF_STRING, MSG, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_APP, WM_DESTROY, WM_LBUTTONDBLCLK, WM_RBUTTONUP, WNDCLASSW,
};

pub const WM_TRAY_ICON: u32 = WM_APP + 1;
pub const WM_OPEN_SETTINGS: u32 = WM_APP + 2;

const TRAY_CLASS_NAME: &str = "DouNaiTypelessTray";

const MENU_SETTINGS: usize = 1001;
const MENU_RELOAD: usize = 1002;
const MENU_QUIT: usize = 1003;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    OpenSettings,
    ReloadConfig,
    Quit,
}

static TRAY_TX: OnceLock<Mutex<Sender<TrayAction>>> = OnceLock::new();

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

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
        data.hIcon = icon::load_small_icon();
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

fn emit(action: TrayAction) {
    if let Some(m) = TRAY_TX.get() {
        if let Ok(tx) = m.lock() {
            let _ = tx.send(action);
        }
    }
}

unsafe fn show_context_menu(hwnd: HWND) {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    let settings_lbl = to_wide_null("设置…");
    let reload_lbl = to_wide_null("重新加载配置");
    let quit_lbl = to_wide_null("退出");

    AppendMenuW(menu, MF_STRING, MENU_SETTINGS, settings_lbl.as_ptr());
    AppendMenuW(menu, MF_STRING, MENU_RELOAD, reload_lbl.as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
    AppendMenuW(menu, MF_STRING, MENU_QUIT, quit_lbl.as_ptr());

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        0,
        hwnd,
        ptr::null(),
    );
    DestroyMenu(menu);

    match cmd as usize {
        MENU_SETTINGS => emit(TrayAction::OpenSettings),
        MENU_RELOAD => emit(TrayAction::ReloadConfig),
        MENU_QUIT => {
            emit(TrayAction::Quit);
            PostQuitMessage(0);
        }
        _ => {}
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAY_ICON => match lparam as u32 {
            WM_LBUTTONDBLCLK => {
                emit(TrayAction::OpenSettings);
                0
            }
            WM_RBUTTONUP => {
                show_context_menu(hwnd);
                0
            }
            _ => 0,
        },
        WM_OPEN_SETTINGS => {
            emit(TrayAction::OpenSettings);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Sends an open-settings request to an existing daemon's hidden tray window.
/// Returns `true` if the tray window was found and the message was posted.
pub fn notify_open_settings() -> bool {
    let class_name = to_wide_null(TRAY_CLASS_NAME);
    unsafe {
        let hwnd = FindWindowW(class_name.as_ptr(), ptr::null());
        if hwnd.is_null() {
            return false;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != 0 {
            let _ = AllowSetForegroundWindow(pid);
        }
        PostMessageW(hwnd, WM_OPEN_SETTINGS, 0, 0) != 0
    }
}

/// Runs a hidden Win32 tray message window and popup context menu on the current thread.
pub fn run_tray_loop(tooltip: String, tx: Sender<TrayAction>) -> Result<(), String> {
    let _ = TRAY_TX.set(Mutex::new(tx));
    let class_name = to_wide_null(TRAY_CLASS_NAME);
    let window_title = to_wide_null("DouNaiTypelessTrayWindow");

    unsafe {
        let hinst = GetModuleHandleW(ptr::null());
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wnd_proc);
        wc.hInstance = hinst;
        wc.hIcon = icon::load_big_icon();
        wc.lpszClassName = class_name.as_ptr();
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            hinst,
            ptr::null(),
        );
        if hwnd.is_null() {
            return Err("CreateWindowExW for tray failed".to_string());
        }

        let _icon = TrayIcon::add(hwnd, 1, &tooltip)?;
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        drop(_icon);
        DestroyWindow(hwnd);
    }
    Ok(())
}
