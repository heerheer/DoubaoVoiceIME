use crate::clipboard::{
    should_restore_after_paste, should_skip_format, ClipboardEntry, ClipboardSnapshot,
    CF_DIBV5, CF_UNICODETEXT,
};
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardFormatNameW, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
    OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    VK_RETURN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow};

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
