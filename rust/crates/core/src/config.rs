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
    pub done_tip: bool,
    pub media_mute: bool,
    pub smart_text: bool,
    pub smart_hotkey: String,
    pub asr_engine: AsrEngineKind,
    pub float_visible: bool,
    pub float_pos: Option<[i32; 2]>,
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
            done_tip: true,
            media_mute: false,
            smart_text: false,
            smart_hotkey: String::new(),
            asr_engine: AsrEngineKind::Doubao,
            float_visible: false,
            float_pos: None,
            extra: BTreeMap::new(),
        }
    }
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
        assert!(cfg.done_tip);
        assert!(!cfg.media_mute);
        assert!(!cfg.smart_text);
        assert_eq!(cfg.asr_engine, AsrEngineKind::Doubao);
    }

    #[test]
    fn partial_json_and_unknown_fields_roundtrip() {
        let raw = r#"{"asr_engine": "wetype", "custom_flag": 42}"#;
        let cfg: Config = serde_json::from_str(raw).unwrap();
        assert_eq!(cfg.asr_engine, AsrEngineKind::Wetype);
        assert_eq!(cfg.hotkey, "RALT");
        assert_eq!(cfg.extra.get("custom_flag").unwrap(), &serde_json::json!(42));
    }
}
