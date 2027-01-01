use std::ptr;
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateRoundRectRgn, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    InvalidateRect, SetBkMode, SetTextColor, SetWindowRgn, DT_CENTER, DT_SINGLELINE, DT_VCENTER,
    PAINTSTRUCT, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetSystemMetrics, GetWindowLongW, PostMessageW, PostQuitMessage, RegisterClassW,
    SetLayeredWindowAttributes, SetWindowLongW, ShowWindow, TranslateMessage, GWL_EXSTYLE,
    LWA_ALPHA, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNOACTIVATE, WM_APP, WM_DESTROY,
    WM_ERASEBKGND, WM_LBUTTONUP, WM_PAINT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const WM_FLOAT_UPDATE: u32 = WM_APP + 12;
const WM_FLOAT_CLOSE: u32 = WM_APP + 13;

const FLOAT_SIZE: i32 = 48;

#[inline]
const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Ensures a CPUI overlay HWND never activates or appears in Alt+Tab while preserving
/// `WS_EX_LAYERED`, `WS_EX_TRANSPARENT`, and `WS_EX_TOPMOST`.
pub fn apply_overlay_ex_styles(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = hwnd_raw as HWND;
    unsafe {
        let cur = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let next = cur | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        if next != cur {
            SetWindowLongW(hwnd, GWL_EXSTYLE, next as i32);
        }
    }
}

struct FloatState {
    recording: bool,
    tx: Option<Sender<()>>,
}

static FLOAT_STATE: OnceLock<Mutex<FloatState>> = OnceLock::new();

fn float_state() -> &'static Mutex<FloatState> {
    FLOAT_STATE.get_or_init(|| {
        Mutex::new(FloatState {
            recording: false,
            tx: None,
        })
    })
}

unsafe extern "system" fn float_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_FLOAT_UPDATE => {
            InvalidateRect(hwnd, ptr::null(), 0);
            0
        }
        WM_FLOAT_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_LBUTTONUP => {
            if let Ok(s) = float_state().lock() {
                if let Some(tx) = s.tx.as_ref() {
                    let _ = tx.send(());
                }
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let recording = float_state().lock().map(|s| s.recording).unwrap_or(false);

            let rect = RECT {
                left: 0,
                top: 0,
                right: FLOAT_SIZE,
                bottom: FLOAT_SIZE,
            };
            let bg = if recording {
                rgb(220, 62, 62)
            } else {
                rgb(36, 36, 44)
            };
            let brush = CreateSolidBrush(bg);
            FillRect(hdc, &rect, brush);
            DeleteObject(brush as _);

            SetBkMode(hdc, TRANSPARENT as i32);
            SetTextColor(hdc, rgb(255, 255, 255));
            let label = to_wide_null(if recording { "停" } else { "话" });
            let mut text_rect = rect;
            DrawTextW(
                hdc,
                label.as_ptr(),
                -1,
                &mut text_rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );

            EndPaint(hwnd, &ps);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 48x48 bottom-right floating microphone toggle button that never steals focus.
pub struct FloatButtonHandle {
    hwnd_raw: isize,
}

impl FloatButtonHandle {
    pub fn spawn(tx: Sender<()>) -> Self {
        if let Ok(mut s) = float_state().lock() {
            s.recording = false;
            s.tx = Some(tx);
        }

        let (ready_tx, ready_rx) = mpsc::channel::<isize>();
        thread::spawn(move || {
            let class_name = to_wide_null("DouNaiTypelessFloatBtn");
            let title = to_wide_null("DouNaiTypelessFloat");
            unsafe {
                let hinst = GetModuleHandleW(ptr::null());
                let mut wc: WNDCLASSW = std::mem::zeroed();
                wc.lpfnWndProc = Some(float_wnd_proc);
                wc.hInstance = hinst;
                wc.hIcon = crate::icon::load_big_icon();
                wc.lpszClassName = class_name.as_ptr();
                RegisterClassW(&wc);

                let screen_w = GetSystemMetrics(SM_CXSCREEN);
                let screen_h = GetSystemMetrics(SM_CYSCREEN);
                let x = (screen_w - FLOAT_SIZE - 24).max(0);
                let y = (screen_h - FLOAT_SIZE - 88).max(0);

                let hwnd = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                    class_name.as_ptr(),
                    title.as_ptr(),
                    WS_POPUP,
                    x,
                    y,
                    FLOAT_SIZE,
                    FLOAT_SIZE,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    hinst,
                    ptr::null(),
                );
                if hwnd.is_null() {
                    let _ = ready_tx.send(0);
                    return;
                }

                let rgn =
                    CreateRoundRectRgn(0, 0, FLOAT_SIZE + 1, FLOAT_SIZE + 1, FLOAT_SIZE, FLOAT_SIZE);
                SetWindowRgn(hwnd, rgn, 1);
                SetLayeredWindowAttributes(hwnd, 0, 232, LWA_ALPHA);
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = ready_tx.send(hwnd as isize);

                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        });

        let hwnd_raw = ready_rx.recv_timeout(Duration::from_secs(2)).unwrap_or(0);
        Self { hwnd_raw }
    }

    pub fn set_recording(&self, recording: bool) {
        if self.hwnd_raw == 0 {
            return;
        }
        if let Ok(mut s) = float_state().lock() {
            s.recording = recording;
        }
        unsafe {
            PostMessageW(self.hwnd_raw as HWND, WM_FLOAT_UPDATE, 0, 0);
        }
    }
}

impl Drop for FloatButtonHandle {
    fn drop(&mut self) {
        if self.hwnd_raw != 0 {
            unsafe {
                PostMessageW(self.hwnd_raw as HWND, WM_FLOAT_CLOSE, 0, 0);
            }
            self.hwnd_raw = 0;
        }
    }
}
