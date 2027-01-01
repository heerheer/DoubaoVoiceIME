use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

pub const APP_NAME: &str = "DouNaiTypeless";
pub const APP_DISPLAY_NAME: &str = "豆奶语音输入";
pub const APP_RELEASE: &str = env!("CARGO_PKG_VERSION");
pub const PROJECT_URL: &str = "https://github.com/yc-2018/DoubaoVoiceIME";
pub const DEFAULT_HOTKEY: &str = "RALT";
pub const DEFAULT_COMMIT_KEY: &str = "SPACE";
pub const MIN_HOLD_VALUES: &[u32] = &[0, 150, 250, 400];
pub const MIN_HOLD_DEFAULT_MS: u32 = 250;
pub const SHORT_PUNCT_VALUES: &[usize] = &[0, 6, 8, 12, 20];
pub const SMART_TEXT_CAP: usize = 12_000;
pub const SMART_MIN_CHARS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AsrEngineKind {
    #[default]
    Doubao,
    DoubaoApi,
    Qwen,
    Wetype,
    Baidu,
    Ifly,
}

impl AsrEngineKind {
    pub const ALL: &'static [AsrEngineKind] = &[
        AsrEngineKind::Doubao,
        AsrEngineKind::DoubaoApi,
        AsrEngineKind::Qwen,
        AsrEngineKind::Wetype,
        AsrEngineKind::Baidu,
        AsrEngineKind::Ifly,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            AsrEngineKind::Doubao => "doubao",
            AsrEngineKind::DoubaoApi => "doubao_api",
            AsrEngineKind::Qwen => "qwen",
            AsrEngineKind::Wetype => "wetype",
            AsrEngineKind::Baidu => "baidu",
            AsrEngineKind::Ifly => "ifly",
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            AsrEngineKind::Doubao => "豆包",
            AsrEngineKind::DoubaoApi => "豆包 API",
            AsrEngineKind::Qwen => "千问",
            AsrEngineKind::Wetype => "微信输入法",
            AsrEngineKind::Baidu => "百度输入法",
            AsrEngineKind::Ifly => "讯飞输入法",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AsrEngineKind::Doubao => "豆包输入法（本地 DLL）",
            AsrEngineKind::DoubaoApi => "豆包（云端 API）",
            AsrEngineKind::Qwen => "千问（云端 API）",
            AsrEngineKind::Wetype => "微信输入法（云端 API）",
            AsrEngineKind::Baidu => "百度输入法（云端 API）",
            AsrEngineKind::Ifly => "讯飞输入法（云端 API）",
        }
    }
}

impl fmt::Display for AsrEngineKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AsrEngineKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "doubao" => Ok(AsrEngineKind::Doubao),
            "doubao_api" => Ok(AsrEngineKind::DoubaoApi),
            "qwen" => Ok(AsrEngineKind::Qwen),
            "wetype" => Ok(AsrEngineKind::Wetype),
            "baidu" => Ok(AsrEngineKind::Baidu),
            "ifly" => Ok(AsrEngineKind::Ifly),
            other => Err(format!("unknown ASR engine: {other}")),
        }
    }
}
