pub mod config;
pub mod engine;
pub mod hotwords;
pub mod log;
pub mod text;

pub use config::{
    is_app_ignored, is_bare_alt_hotkey, normalize_app_display_name, normalize_app_match_key,
    Config, ParagraphMode, PunctuationMode, VoiceMode,
};
pub use engine::{
    AsrEngineKind, APP_DISPLAY_NAME, APP_NAME, APP_RELEASE, DEFAULT_HOTKEY, PROJECT_URL,
    SMART_MIN_CHARS, SMART_TEXT_CAP,
};
pub use hotwords::{
    add_hotword, apply_hotwords, decode_hotword_dst, ensure_hotwords_file, load_hotwords,
    HotwordRule,
};
pub use log::{append_log, log_file_path};
pub use text::{format_text, normalize_paragraphs};
