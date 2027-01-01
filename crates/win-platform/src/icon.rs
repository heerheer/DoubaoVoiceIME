use std::ptr;
use std::sync::OnceLock;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, GetSystemMetrics, LoadIconW, LoadImageW, SendMessageW, HICON,
    ICON_BIG, ICON_SMALL, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, LR_SHARED, SM_CXICON,
    SM_CXSMICON, SM_CYICON, SM_CYSMICON, WM_SETICON,
};

pub const APP_ICON_RESOURCE_ID: u16 = 1;

const APP_ICON_ICO: &[u8] = include_bytes!("../../../assets/icon.ico");
const ICON_VERSION: u32 = 0x0003_0000;

static SMALL_ICON: OnceLock<isize> = OnceLock::new();
static BIG_ICON: OnceLock<isize> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IcoEntry<'a> {
    size: u32,
    data: &'a [u8],
}

fn parse_ico_entries(ico: &[u8]) -> Option<Vec<IcoEntry<'_>>> {
    if ico.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 {
        return None;
    }
    let dir_end = 6usize.checked_add(count.checked_mul(16)?)?;
    if ico.len() < dir_end {
        return None;
    }
    let mut entries = Vec::with_capacity(count);
    for i in 0..count {
        let base = 6 + i * 16;
        let w = if ico[base] == 0 {
            256
        } else {
            ico[base] as u32
        };
        let h = if ico[base + 1] == 0 {
            256
        } else {
            ico[base + 1] as u32
        };
        let size = u32::from_le_bytes([
            ico[base + 8],
            ico[base + 9],
            ico[base + 10],
            ico[base + 11],
        ]) as usize;
        let offset = u32::from_le_bytes([
            ico[base + 12],
            ico[base + 13],
            ico[base + 14],
            ico[base + 15],
        ]) as usize;
        let end = offset.checked_add(size)?;
        if end > ico.len() || size == 0 {
            return None;
        }
        entries.push(IcoEntry {
            size: w.max(h),
            data: &ico[offset..end],
        });
    }
    Some(entries)
}

/// Selects the best ICO image frame for `target_px`:
/// exact match first, else smallest frame >= `target_px`, else largest available frame.
fn select_ico_frame(ico: &[u8], target_px: u32) -> Option<&[u8]> {
    let entries = parse_ico_entries(ico)?;
    if let Some(exact) = entries.iter().find(|e| e.size == target_px) {
        return Some(exact.data);
    }
    if let Some(larger) = entries
        .iter()
        .filter(|e| e.size > target_px)
        .min_by_key(|e| e.size)
    {
        return Some(larger.data);
    }
    entries.iter().max_by_key(|e| e.size).map(|e| e.data)
}

fn load_icon_for_size(cx: i32, cy: i32) -> HICON {
    let cx = cx.max(16);
    let cy = cy.max(16);
    unsafe {
        let hinst = GetModuleHandleW(ptr::null());
        let handle = LoadImageW(
            hinst,
            APP_ICON_RESOURCE_ID as usize as *const u16,
            IMAGE_ICON,
            cx,
            cy,
            LR_DEFAULTCOLOR | LR_SHARED,
        );
        if !handle.is_null() {
            return handle as HICON;
        }

        if let Some(frame) = select_ico_frame(APP_ICON_ICO, cx.max(cy) as u32) {
            let icon = CreateIconFromResourceEx(
                frame.as_ptr(),
                frame.len() as u32,
                1,
                ICON_VERSION,
                cx,
                cy,
                LR_DEFAULTCOLOR,
            );
            if !icon.is_null() {
                return icon;
            }
        }

        LoadIconW(ptr::null_mut(), IDI_APPLICATION)
    }
}

/// Returns the cached process-level small icon (tray / title bar).
pub fn load_small_icon() -> HICON {
    let raw = *SMALL_ICON.get_or_init(|| unsafe {
        let cx = GetSystemMetrics(SM_CXSMICON);
        let cy = GetSystemMetrics(SM_CYSMICON);
        load_icon_for_size(cx, cy) as isize
    });
    raw as HICON
}

/// Returns the cached process-level big icon (taskbar / Alt+Tab / window class).
pub fn load_big_icon() -> HICON {
    let raw = *BIG_ICON.get_or_init(|| unsafe {
        let cx = GetSystemMetrics(SM_CXICON);
        let cy = GetSystemMetrics(SM_CYICON);
        load_icon_for_size(cx, cy) as isize
    });
    raw as HICON
}

/// Applies both `ICON_SMALL` and `ICON_BIG` to a Win32 HWND.
pub fn apply_window_icon(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = hwnd_raw as windows_sys::Win32::Foundation::HWND;
    let small = load_small_icon();
    let big = load_big_icon();
    unsafe {
        if !small.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, small as isize);
        }
        if !big.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, big as isize);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_nine_expected_ico_sizes() {
        let entries = parse_ico_entries(APP_ICON_ICO).expect("valid embedded icon.ico");
        let sizes: Vec<u32> = entries.iter().map(|e| e.size).collect();
        assert_eq!(sizes, vec![16, 20, 24, 32, 40, 48, 64, 128, 256]);
    }

    #[test]
    fn selects_exact_then_next_larger_then_max_frame() {
        let entries = parse_ico_entries(APP_ICON_ICO).expect("valid embedded icon.ico");
        let by_size = |sz: u32| entries.iter().find(|e| e.size == sz).unwrap().data;

        assert_eq!(select_ico_frame(APP_ICON_ICO, 16).unwrap(), by_size(16));
        assert_eq!(select_ico_frame(APP_ICON_ICO, 32).unwrap(), by_size(32));
        assert_eq!(select_ico_frame(APP_ICON_ICO, 256).unwrap(), by_size(256));
        assert_eq!(select_ico_frame(APP_ICON_ICO, 28).unwrap(), by_size(32));
        assert_eq!(select_ico_frame(APP_ICON_ICO, 96).unwrap(), by_size(128));
        assert_eq!(select_ico_frame(APP_ICON_ICO, 512).unwrap(), by_size(256));
    }

    #[test]
    fn rejects_invalid_ico_buffers() {
        assert!(select_ico_frame(&[], 32).is_none());
        assert!(select_ico_frame(&[0, 0, 2, 0, 1, 0], 32).is_none());
    }

    #[test]
    fn loads_non_null_small_and_big_icons() {
        assert!(!load_small_icon().is_null());
        assert!(!load_big_icon().is_null());
    }
}
