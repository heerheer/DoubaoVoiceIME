use crate::engine::{AsrEngineKind, DEFAULT_COMMIT_KEY, DEFAULT_HOTKEY, MIN_HOLD_DEFAULT_MS};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VoiceMode {
    #[default]
    Hold,
    HandsFree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MicMode {
    #[default]
    Always,
    Press,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PunctuationMode {
    #[default]
    KeepAll,
    RemovePeriod,
    RemoveTrailing,
    SpaceReplace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ParagraphMode {
    #[default]
    None,
    Blank,
    Single,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub voice_mode: VoiceMode,
    pub min_hold_ms: u32,
    pub hotkey: String,
    pub commit_key: String,
    pub clipboard_backup: bool,
    pub mic_device: Option<serde_json::Value>,
    pub mic_mode: MicMode,
    pub punctuation_mode: PunctuationMode,
    pub zh_space: bool,
    pub paragraph_mode: ParagraphMode,
    pub short_punct_chars: usize,
    pub show_overlay: bool,
    pub live_preview: bool,
    pub done_tip: bool,
    pub media_mute: bool,
    pub smart_text: bool,
    pub smart_hotkey: String,
    pub asr_engine: AsrEngineKind,
    pub float_visible: bool,
    pub float_pos: Option<[i32; 2]>,
    pub allow_both_alt: bool,
    pub ignored_apps: Vec<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            voice_mode: VoiceMode::Hold,
            min_hold_ms: MIN_HOLD_DEFAULT_MS,
            hotkey: DEFAULT_HOTKEY.to_string(),
            commit_key: DEFAULT_COMMIT_KEY.to_string(),
            clipboard_backup: true,
            mic_device: None,
            mic_mode: MicMode::Always,
            punctuation_mode: PunctuationMode::KeepAll,
            zh_space: true,
            paragraph_mode: ParagraphMode::None,
            short_punct_chars: 0,
            show_overlay: true,
            live_preview: true,
            done_tip: true,
            media_mute: false,
            smart_text: false,
            smart_hotkey: String::new(),
            asr_engine: AsrEngineKind::Doubao,
            float_visible: false,
            float_pos: None,
            allow_both_alt: false,
            ignored_apps: Vec::new(),
            extra: BTreeMap::new(),
        }
    }
}

/// Returns `true` when `raw` represents a bare `LALT` or `RALT` hotkey with no modifiers.
pub fn is_bare_alt_hotkey(raw: &str) -> bool {
    matches!(raw.trim().to_ascii_uppercase().as_str(), "LALT" | "RALT")
}

/// Normalizes a process name or executable path to a lowercase key without trailing `.exe`.
pub fn normalize_app_match_key(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    let base = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed).trim();
    let lower = base.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

/// Extracts a clean display name (filename only) for an ignored application entry.
pub fn normalize_app_display_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    let base = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed).trim();
    if base.is_empty() || normalize_app_match_key(base).is_empty() {
        None
    } else {
        Some(base.to_string())
    }
}

/// Returns `true` if `process_name` matches any entry in `ignored_apps`.
pub fn is_app_ignored(process_name: &str, ignored_apps: &[String]) -> bool {
    let target = normalize_app_match_key(process_name);
    if target.is_empty() {
        return false;
    }
    ignored_apps.iter().any(|entry| {
        let key = normalize_app_match_key(entry);
        !key.is_empty() && key == target
    })
}

impl Config {
    pub fn load(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(content) => {
                let raw = content.strip_prefix('\u{feff}').unwrap_or(&content);
                serde_json::from_str::<Config>(raw).unwrap_or_default()
            }
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        fs::write(path, json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_python_config() {
        let cfg = Config::default();
        assert_eq!(cfg.voice_mode, VoiceMode::Hold);
        assert_eq!(cfg.min_hold_ms, 250);
        assert_eq!(cfg.hotkey, "RALT");
        assert_eq!(cfg.commit_key, "SPACE");
        assert!(cfg.clipboard_backup);
        assert_eq!(cfg.mic_mode, MicMode::Always);
        assert_eq!(cfg.punctuation_mode, PunctuationMode::KeepAll);
        assert_eq!(cfg.paragraph_mode, ParagraphMode::None);
        assert_eq!(cfg.short_punct_chars, 0);
        assert!(cfg.show_overlay);
        assert!(cfg.live_preview);
        assert!(cfg.done_tip);
        assert!(!cfg.media_mute);
        assert!(!cfg.smart_text);
        assert_eq!(cfg.asr_engine, AsrEngineKind::Doubao);
        assert!(!cfg.allow_both_alt);
        assert!(cfg.ignored_apps.is_empty());
    }

    #[test]
    fn partial_json_and_unknown_fields_roundtrip() {
        let raw = r#"{"asr_engine": "wetype", "custom_flag": 42}"#;
        let cfg: Config = serde_json::from_str(raw).unwrap();
        assert_eq!(cfg.asr_engine, AsrEngineKind::Wetype);
        assert_eq!(cfg.hotkey, "RALT");
        assert!(cfg.live_preview);
        assert!(!cfg.allow_both_alt);
        assert!(cfg.ignored_apps.is_empty());
        assert_eq!(cfg.extra.get("custom_flag").unwrap(), &serde_json::json!(42));

        let raw_new =
            r#"{"allow_both_alt": true, "live_preview": false, "ignored_apps": ["Feishu.exe", "Lark"]}"#;
        let cfg_new: Config = serde_json::from_str(raw_new).unwrap();
        assert!(cfg_new.allow_both_alt);
        assert!(!cfg_new.live_preview);
        assert_eq!(cfg_new.ignored_apps, vec!["Feishu.exe", "Lark"]);
    }

    #[test]
    fn detects_bare_alt_hotkeys() {
        assert!(is_bare_alt_hotkey("RALT"));
        assert!(is_bare_alt_hotkey("lalt"));
        assert!(is_bare_alt_hotkey("  RALT  "));
        assert!(!is_bare_alt_hotkey("CTRL+RALT"));
        assert!(!is_bare_alt_hotkey("ALT+SPACE"));
        assert!(!is_bare_alt_hotkey("F8"));
        assert!(!is_bare_alt_hotkey(""));
    }

    #[test]
    fn normalizes_and_matches_ignored_apps() {
        assert_eq!(normalize_app_match_key("Feishu.exe"), "feishu");
        assert_eq!(
            normalize_app_match_key(r#" "C:\Apps\Feishu\Feishu.EXE" "#),
            "feishu"
        );
        assert_eq!(
            normalize_app_match_key("/Applications/Lark.exe"),
            "lark"
        );
        assert_eq!(normalize_app_match_key(".exe"), "");
        assert_eq!(normalize_app_match_key("   "), "");

        assert_eq!(
            normalize_app_display_name(r#" "C:\Apps\Feishu.exe" "#),
            Some("Feishu.exe".to_string())
        );
        assert_eq!(normalize_app_display_name(".exe"), None);
        assert_eq!(normalize_app_display_name(""), None);

        let ignored = vec!["Feishu.exe".to_string(), "lark".to_string()];
        assert!(is_app_ignored("feishu", &ignored));
        assert!(is_app_ignored("FEISHU.EXE", &ignored));
        assert!(is_app_ignored(r"C:\Program Files\Lark\Lark.exe", &ignored));
        assert!(!is_app_ignored("Weixin.exe", &ignored));
        assert!(!is_app_ignored("", &ignored));
        assert!(!is_app_ignored("feishu", &[]));
    }
}
