use crate::AsrError;
use serde::{Deserialize, Serialize};

pub const SMART_ORGANIZE_URL: &str =
    "https://ime.oceancloudapi.com/api/v2/ai/text_organization?aid=685343&device_platform=windows&os=windows&channel=release";
pub const SCENE_TEXT_ORGANIZATION: u32 = 6;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SmartRequest<'a> {
    pub query: &'a str,
    pub scene: u32,
    pub stream: bool,
    pub space_at_cn_en_nb: u8,
}

impl<'a> SmartRequest<'a> {
    pub fn new(query: &'a str) -> Self {
        Self {
            query,
            scene: SCENE_TEXT_ORGANIZATION,
            stream: false,
            space_at_cn_en_nb: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SmartResponse {
    pub code: i64,
    #[serde(default)]
    pub msg: String,
    #[serde(default)]
    pub data: Option<SmartData>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SmartData {
    #[serde(default)]
    pub no_rewrite: bool,
    #[serde(default)]
    pub content: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SmartOutcome {
    Rewritten(String),
    NoRewrite,
}

pub fn parse_smart_response(raw_json: &str) -> Result<SmartOutcome, AsrError> {
    let resp: SmartResponse =
        serde_json::from_str(raw_json).map_err(|e| AsrError::Protocol(e.to_string()))?;
    if resp.code != 0 {
        return Err(AsrError::Protocol(format!("{} {}", resp.code, resp.msg)));
    }
    let Some(data) = resp.data else {
        return Err(AsrError::EmptyResult);
    };
    if data.no_rewrite {
        return Ok(SmartOutcome::NoRewrite);
    }
    match data.content {
        Some(content) if !content.trim().is_empty() => Ok(SmartOutcome::Rewritten(content)),
        _ => Err(AsrError::EmptyResult),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rewritten_and_no_rewrite_responses() {
        let rewritten = r#"{"code":0,"msg":"ok","data":{"no_rewrite":false,"content":"你好，世界。"}}"#;
        assert_eq!(
            parse_smart_response(rewritten).unwrap(),
            SmartOutcome::Rewritten("你好，世界。".to_string())
        );

        let unchanged = r#"{"code":0,"msg":"ok","data":{"no_rewrite":true}}"#;
        assert_eq!(
            parse_smart_response(unchanged).unwrap(),
            SmartOutcome::NoRewrite
        );
    }

    #[test]
    fn rejects_api_error_code() {
        let err = parse_smart_response(r#"{"code":500,"msg":"server busy"}"#).unwrap_err();
        assert_eq!(err, AsrError::Protocol("500 server busy".to_string()));
    }
}
