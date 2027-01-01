use std::ptr;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE,
    REG_OPTION_NON_VOLATILE, REG_SZ,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "DoubaoVoice";

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Returns the quoted executable command line used for Windows HKCU Run autostart.
pub fn autostart_command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\"", exe.display()))
}

fn read_run_value() -> Option<String> {
    let subkey = to_wide_null(RUN_KEY);
    let name = to_wide_null(RUN_NAME);
    let mut hkey: HKEY = ptr::null_mut();

    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut hkey,
        ) != 0
        {
            return None;
        }

        let mut value_type: u32 = 0;
        let mut size_bytes: u32 = 0;
        let query_len = RegQueryValueExW(
            hkey,
            name.as_ptr(),
            ptr::null(),
            &mut value_type,
            ptr::null_mut(),
            &mut size_bytes,
        );
        if query_len != 0 || value_type != REG_SZ || size_bytes == 0 {
            RegCloseKey(hkey);
            return None;
        }

        let mut buf = vec![0u8; size_bytes as usize];
        let query_data = RegQueryValueExW(
            hkey,
            name.as_ptr(),
            ptr::null(),
            &mut value_type,
            buf.as_mut_ptr(),
            &mut size_bytes,
        );
        RegCloseKey(hkey);
        if query_data != 0 {
            return None;
        }

        let u16_len = (size_bytes as usize) / 2;
        let mut units = Vec::with_capacity(u16_len);
        for chunk in buf[..u16_len * 2].chunks_exact(2) {
            units.push(u16::from_le_bytes([chunk[0], chunk[1]]));
        }
        while units.last() == Some(&0) {
            units.pop();
        }
        Some(String::from_utf16_lossy(&units))
    }
}

/// Checks whether the `DoubaoVoice` HKCU Run entry is currently registered.
pub fn autostart_enabled() -> bool {
    read_run_value().is_some()
}

/// Enables or removes the `DoubaoVoice` HKCU Run autostart registry value.
pub fn set_autostart(enabled: bool) -> bool {
    let subkey = to_wide_null(RUN_KEY);
    let name = to_wide_null(RUN_NAME);

    unsafe {
        let mut hkey: HKEY = ptr::null_mut();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            ptr::null(),
            &mut hkey,
            ptr::null_mut(),
        ) != 0
        {
            return false;
        }

        let ok = if enabled {
            if let Some(cmd) = autostart_command() {
                let wide = to_wide_null(&cmd);
                let byte_len = (wide.len() * 2) as u32;
                RegSetValueExW(
                    hkey,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    wide.as_ptr() as *const u8,
                    byte_len,
                ) == 0
            } else {
                false
            }
        } else {
            let status = RegDeleteValueW(hkey, name.as_ptr());
            // ERROR_FILE_NOT_FOUND (2) means already absent.
            status == 0 || status == 2
        };

        RegCloseKey(hkey);
        ok
    }
}

/// Updates the existing HKCU Run entry if the executable moved since registration.
pub fn refresh_autostart() {
    let Some(current) = read_run_value() else {
        return;
    };
    let Some(expected) = autostart_command() else {
        return;
    };
    if current != expected {
        let _ = set_autostart(true);
    }
}
