use crate::clipboard::{
    should_restore_after_paste, should_skip_format, ClipboardEntry, ClipboardSnapshot,
    CF_DIBV5, CF_UNICODETEXT,
};
use crate::inject::{choose_inject_strategy, is_qt_window_class, InjectMode, InjectStrategy};
use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, GlobalFree, BOOL, ERROR_ALREADY_EXISTS, HANDLE, HGLOBAL, HWND,
    LPARAM,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardFormatNameW, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
    OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    VK_CONTROL, VK_RETURN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetClassNameW, GetForegroundWindow, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow,
    ShowWindow, SW_RESTORE, SW_SHOW,
};

/// RAII handle for a named Windows mutex guaranteeing a single daemon instance.
pub struct SingleInstance {
    handle: HANDLE,
}

impl SingleInstance {
    /// Returns `Ok(Some(guard))` when acquired, or `Ok(None)` if another instance already holds it.
    pub fn acquire(name: &str) -> Result<Option<Self>, String> {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let handle = CreateMutexW(ptr::null(), 0, wide.as_ptr());
            if handle.is_null() {
                return Err("CreateMutexW failed".to_string());
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(handle);
                return Ok(None);
            }
            Ok(Some(Self { handle }))
        }
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

/// Finds a top-level window by exact title, restores it if minimized,
/// and brings it to the foreground. Returns `true` if a matching window was found.
pub fn focus_window_by_title(title: &str) -> bool {
    let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let hwnd = FindWindowW(ptr::null(), wide.as_ptr());
        if hwnd.is_null() {
            return false;
        }
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        } else {
            ShowWindow(hwnd, SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd);
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningApp {
    pub process_name: String,
    pub window_title: String,
}

fn process_name_for_pid(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 || len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        let base = full.rsplit(['\\', '/']).next().unwrap_or(&full).trim();
        if base.is_empty() {
            None
        } else {
            Some(base.to_string())
        }
    }
}

pub fn foreground_process_name() -> Option<String> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        process_name_for_pid(pid)
    }
}

fn truncate_title(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    let mut chars = trimmed.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

struct EnumAppsState {
    self_pid: u32,
    seen: HashSet<String>,
    apps: Vec<RunningApp>,
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if IsWindowVisible(hwnd) == 0 {
        return 1;
    }
    let title_len = GetWindowTextLengthW(hwnd);
    if title_len <= 0 {
        return 1;
    }
    let state = &mut *(lparam as *mut EnumAppsState);
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == 0 || pid == state.self_pid {
        return 1;
    }
    let Some(process_name) = process_name_for_pid(pid) else {
        return 1;
    };
    let key = process_name.to_ascii_lowercase();
    if !state.seen.insert(key) {
        return 1;
    }

    let mut title_buf = vec![0u16; title_len as usize + 1];
    let copied = GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32);
    let title = if copied > 0 {
        truncate_title(&String::from_utf16_lossy(&title_buf[..copied as usize]), 40)
    } else {
        String::new()
    };
    if title.is_empty() {
        return 1;
    }

    state.apps.push(RunningApp {
        process_name,
        window_title: title,
    });
    1
}

/// Lists visible desktop applications deduplicated by process name and sorted alphabetically.
pub fn list_running_apps() -> Vec<RunningApp> {
    let mut state = EnumAppsState {
        self_pid: unsafe { GetCurrentProcessId() },
        seen: HashSet::new(),
        apps: Vec::new(),
    };
    unsafe {
        EnumWindows(
            Some(enum_windows_proc),
            (&mut state as *mut EnumAppsState) as LPARAM,
        );
    }
    state.apps.sort_by(|a, b| {
        a.process_name
            .to_ascii_lowercase()
            .cmp(&b.process_name.to_ascii_lowercase())
    });
    state.apps
}

pub fn foreground_window_class() -> String {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 256];
        let len = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if len <= 0 {
            String::new()
        } else {
            String::from_utf16_lossy(&buf[..len as usize])
        }
    }
}

pub fn clipboard_sequence_number() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

fn clipboard_format_name(format_id: u32) -> Option<String> {
    if format_id < 0xC000 {
        return None;
    }
    let mut buf = [0u16; 256];
    let len = unsafe { GetClipboardFormatNameW(format_id, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        None
    } else {
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// Captures a PR #25 full-format HGLOBAL snapshot of the current clipboard.
/// Returns `None` if the clipboard cannot be opened or exceeds `MAX_SNAPSHOT_BYTES`.
pub fn snapshot_clipboard() -> Option<ClipboardSnapshot> {
    unsafe {
        if OpenClipboard(ptr::null_mut()) == 0 {
            return None;
        }
        let mut snap = ClipboardSnapshot::new();
        let has_unicode = IsClipboardFormatAvailable(CF_UNICODETEXT) != 0;
        let has_dibv5 = IsClipboardFormatAvailable(CF_DIBV5) != 0;

        let mut ok = true;
        let mut fmt = EnumClipboardFormats(0);
        while fmt != 0 {
            let name = clipboard_format_name(fmt);
            if !should_skip_format(fmt, name.as_deref(), has_unicode, has_dibv5) {
                let handle = GetClipboardData(fmt) as HGLOBAL;
                if !handle.is_null() {
                    let size = GlobalSize(handle);
                    if size > 0 {
                        let ptr_src = GlobalLock(handle) as *const u8;
                        if !ptr_src.is_null() {
                            let bytes = std::slice::from_raw_parts(ptr_src, size).to_vec();
                            GlobalUnlock(handle);
                            if !snap.try_push(ClipboardEntry {
                                format_id: fmt,
                                bytes,
                            }) {
                                ok = false;
                                break;
                            }
                        }
                    }
                }
            }
            fmt = EnumClipboardFormats(fmt);
        }

        CloseClipboard();
        if ok {
            Some(snap)
        } else {
            None
        }
    }
}

/// Writes UTF-16 text to `CF_UNICODETEXT` and returns the post-write clipboard sequence number.
pub fn set_clipboard_unicode_text(text: &str) -> Option<u32> {
    let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = utf16.len() * size_of::<u16>();
    unsafe {
        if OpenClipboard(ptr::null_mut()) == 0 {
            return None;
        }
        EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            CloseClipboard();
            return None;
        }
        let dst = GlobalLock(hmem) as *mut u16;
        if dst.is_null() {
            GlobalFree(hmem);
            CloseClipboard();
            return None;
        }
        ptr::copy_nonoverlapping(utf16.as_ptr(), dst, utf16.len());
        GlobalUnlock(hmem);
        let ok = !SetClipboardData(CF_UNICODETEXT, hmem as *mut c_void).is_null();
        if !ok {
            GlobalFree(hmem);
            CloseClipboard();
            return None;
        }
        CloseClipboard();
        Some(clipboard_sequence_number())
    }
}

/// Restores a previously captured snapshot only if the clipboard sequence number
/// has not changed since our paste write.
pub fn restore_clipboard(snapshot: &ClipboardSnapshot, seq_after_write: u32) -> bool {
    if !should_restore_after_paste(seq_after_write, clipboard_sequence_number()) {
        return false;
    }
    unsafe {
        if OpenClipboard(ptr::null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        for entry in snapshot.entries() {
            let hmem = GlobalAlloc(GMEM_MOVEABLE, entry.bytes.len());
            if hmem.is_null() {
                continue;
            }
            let dst = GlobalLock(hmem) as *mut u8;
            if dst.is_null() {
                GlobalFree(hmem);
                continue;
            }
            ptr::copy_nonoverlapping(entry.bytes.as_ptr(), dst, entry.bytes.len());
            GlobalUnlock(hmem);
            if SetClipboardData(entry.format_id, hmem as *mut c_void).is_null() {
                GlobalFree(hmem);
            }
        }
        CloseClipboard();
    }
    true
}

fn vk_event(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn unicode_event(unit: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: 0,
                wScan: unit,
                dwFlags: KEYEVENTF_UNICODE | if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Sends `Ctrl+V` via `SendInput`.
pub fn send_ctrl_v() {
    const VK_V: u16 = 0x56;
    let events = [
        vk_event(VK_CONTROL, false),
        vk_event(VK_V, false),
        vk_event(VK_V, true),
        vk_event(VK_CONTROL, true),
    ];
    unsafe {
        SendInput(events.len() as u32, events.as_ptr(), size_of::<INPUT>() as i32);
    }
}

/// Sends Unicode text via `SendInput`, mapping `\n` to `Shift+Enter` so chat
/// input boxes do not prematurely submit messages.
pub fn send_unicode_text(text: &str, char_delay_ms: u64) -> u32 {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut events = Vec::new();
    for (idx, line) in normalized.split('\n').enumerate() {
        if idx > 0 {
            events.push(vk_event(VK_SHIFT, false));
            events.push(vk_event(VK_RETURN, false));
            events.push(vk_event(VK_RETURN, true));
            events.push(vk_event(VK_SHIFT, true));
        }
        for unit in line.encode_utf16() {
            events.push(unicode_event(unit, false));
            events.push(unicode_event(unit, true));
        }
    }
    if events.is_empty() {
        return 0;
    }

    let mut sent = 0u32;
    let step = if char_delay_ms > 0 { 2 } else { 64 };
    let delay = Duration::from_millis(if char_delay_ms > 0 { char_delay_ms } else { 2 });
    unsafe {
        for chunk in events.chunks(step) {
            sent += SendInput(chunk.len() as u32, chunk.as_ptr(), size_of::<INPUT>() as i32);
            thread::sleep(delay);
        }
    }
    sent
}

/// Unified text injection respecting `InjectMode`, WeChat 4.x Qt snapshot paste (PR #25),
/// and optional clipboard fallback when injection fails.
pub fn inject_text(mode: InjectMode, text: &str, clipboard_backup: bool) -> bool {
    if text.is_empty() {
        return true;
    }
    let cls = foreground_window_class();
    let needs_snap =
        mode == InjectMode::Paste || (mode == InjectMode::Auto && is_qt_window_class(&cls));
    let snap = if needs_snap {
        snapshot_clipboard()
    } else {
        None
    };

    let strategy = choose_inject_strategy(mode, &cls, snap.is_some());
    let ok = match strategy {
        InjectStrategy::ClipboardPasteWithSnapshot => {
            if let Some(seq) = set_clipboard_unicode_text(text) {
                thread::sleep(Duration::from_millis(50));
                send_ctrl_v();
                if let Some(snapshot) = snap {
                    thread::spawn(move || {
                        thread::sleep(Duration::from_millis(250));
                        restore_clipboard(&snapshot, seq);
                    });
                }
                true
            } else {
                false
            }
        }
        InjectStrategy::UnicodeSlowQt => send_unicode_text(text, 20) > 0,
        InjectStrategy::UnicodeDirect => send_unicode_text(text, 0) > 0,
    };

    if !ok && clipboard_backup {
        let _ = set_clipboard_unicode_text(text);
    }
    ok
}
