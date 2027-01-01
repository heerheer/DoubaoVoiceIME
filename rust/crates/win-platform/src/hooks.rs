use crate::hotkey::{effective_modifiers, HotkeySpec, Modifiers, TriggerKey};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_F1, VK_F12, VK_LMENU, VK_RETURN, VK_RMENU,
    VK_SHIFT, VK_SPACE, VK_TAB,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    WM_XBUTTONDOWN, WM_XBUTTONUP,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookEvent {
    HotkeyDown,
    HotkeyUp,
    CommitNow,
    Cancel,
}

struct HookContext {
    spec: HotkeySpec,
    commit_key: Option<TriggerKey>,
    tx: Sender<HookEvent>,
    hotkey_active: bool,
}

static HOOK_CTX: OnceLock<Mutex<HookContext>> = OnceLock::new();

fn held_modifiers_for(trigger: &TriggerKey) -> Modifiers {
    unsafe {
        let ctrl = (GetAsyncKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0;
        let lalt = (GetAsyncKeyState(VK_LMENU as i32) as u16 & 0x8000) != 0;
        let ralt = (GetAsyncKeyState(VK_RMENU as i32) as u16 & 0x8000) != 0;
        let shift = (GetAsyncKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0;
        effective_modifiers(ctrl, lalt, ralt, shift, trigger)
    }
}

fn vk_to_trigger(vk: u16) -> Option<TriggerKey> {
    match vk {
        x if x == VK_RMENU => Some(TriggerKey::RightAlt),
        x if x == VK_LMENU => Some(TriggerKey::LeftAlt),
        x if x == VK_SPACE => Some(TriggerKey::Space),
        x if x == VK_RETURN => Some(TriggerKey::Enter),
        x if x == VK_TAB => Some(TriggerKey::Tab),
        x if (VK_F1..=VK_F12).contains(&x) => Some(TriggerKey::Function((x - VK_F1 + 1) as u8)),
        0x30..=0x39 | 0x41..=0x5A => Some(TriggerKey::Named(((vk as u8) as char).to_string())),
        _ => None,
    }
}

/// Updates the active hotkey and commit-now trigger live without restarting hooks.
pub fn update_hotkey(spec: HotkeySpec, commit_key: Option<TriggerKey>) {
    if let Some(mutex) = HOOK_CTX.get() {
        if let Ok(mut ctx) = mutex.lock() {
            ctx.spec = spec;
            ctx.commit_key = commit_key;
            ctx.hotkey_active = false;
        }
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam as *const KBDLLHOOKSTRUCT);
        let msg = wparam as u32;
        let is_down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
        let is_up = matches!(msg, WM_KEYUP | WM_SYSKEYUP);
        let vk = info.vkCode as u16;

        if let Some(mutex) = HOOK_CTX.get() {
            if let Ok(mut ctx) = mutex.lock() {
                if is_down && vk == VK_ESCAPE && ctx.hotkey_active {
                    ctx.hotkey_active = false;
                    let _ = ctx.tx.send(HookEvent::Cancel);
                } else if let Some(trigger) = vk_to_trigger(vk) {
                    if is_down && ctx.hotkey_active && ctx.commit_key.as_ref() == Some(&trigger) {
                        ctx.hotkey_active = false;
                        let _ = ctx.tx.send(HookEvent::CommitNow);
                    } else if is_down && !ctx.hotkey_active {
                        let held = held_modifiers_for(&trigger);
                        if ctx.spec.matches_exact(held, &trigger) {
                            ctx.hotkey_active = true;
                            let _ = ctx.tx.send(HookEvent::HotkeyDown);
                        }
                    } else if is_up && ctx.hotkey_active && ctx.spec.trigger == trigger {
                        ctx.hotkey_active = false;
                        let _ = ctx.tx.send(HookEvent::HotkeyUp);
                    }
                }
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam as *const MSLLHOOKSTRUCT);
        let msg = wparam as u32;
        let (trigger, is_down) = match msg {
            WM_MBUTTONDOWN => (Some(TriggerKey::MouseMiddle), true),
            WM_MBUTTONUP => (Some(TriggerKey::MouseMiddle), false),
            WM_XBUTTONDOWN | WM_XBUTTONUP => {
                let xbtn = ((info.mouseData >> 16) & 0xFFFF) as u16;
                let trig = if xbtn == 1 {
                    Some(TriggerKey::MouseX1)
                } else if xbtn == 2 {
                    Some(TriggerKey::MouseX2)
                } else {
                    None
                };
                (trig, msg == WM_XBUTTONDOWN)
            }
            _ => (None, false),
        };

        if let (Some(trigger), Some(mutex)) = (trigger, HOOK_CTX.get()) {
            if let Ok(mut ctx) = mutex.lock() {
                if is_down && !ctx.hotkey_active {
                    let held = held_modifiers_for(&trigger);
                    if ctx.spec.matches_exact(held, &trigger) {
                        ctx.hotkey_active = true;
                        let _ = ctx.tx.send(HookEvent::HotkeyDown);
                    }
                } else if !is_down && ctx.hotkey_active && ctx.spec.trigger == trigger {
                    ctx.hotkey_active = false;
                    let _ = ctx.tx.send(HookEvent::HotkeyUp);
                }
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

/// Runs the blocking Win32 low-level keyboard & mouse hook message pump on the current thread.
pub fn run_hook_loop(
    spec: HotkeySpec,
    commit_key: Option<TriggerKey>,
    tx: Sender<HookEvent>,
) -> Result<(), String> {
    let _ = HOOK_CTX.set(Mutex::new(HookContext {
        spec,
        commit_key,
        tx,
        hotkey_active: false,
    }));

    unsafe {
        let hmod = GetModuleHandleW(std::ptr::null());
        let kb_hook: HHOOK = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), hmod, 0);
        if kb_hook.is_null() {
            return Err("SetWindowsHookExW(WH_KEYBOARD_LL) failed".to_string());
        }
        let ms_hook: HHOOK = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hmod, 0);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        if !ms_hook.is_null() {
            UnhookWindowsHookEx(ms_hook);
        }
        UnhookWindowsHookEx(kb_hook);
    }
    Ok(())
}
