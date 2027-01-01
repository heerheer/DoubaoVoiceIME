pub mod app_filter;
#[cfg(windows)]
pub mod autostart;
pub mod clipboard;
#[cfg(windows)]
pub mod hooks;
pub mod hotkey;
#[cfg(windows)]
pub mod icon;
pub mod inject;
#[cfg(windows)]
pub mod media_mute;
#[cfg(windows)]
pub mod overlay;
#[cfg(windows)]
pub mod tray;
#[cfg(windows)]
pub mod win32;

pub use app_filter::is_process_ignored;
pub use clipboard::{
    should_restore_after_paste, should_skip_format, ClipboardEntry, ClipboardSnapshot,
    MAX_SNAPSHOT_BYTES,
};
pub use hotkey::{HotkeySpec, Modifiers, TriggerKey};
pub use inject::{choose_inject_strategy, InjectMode, InjectStrategy};
