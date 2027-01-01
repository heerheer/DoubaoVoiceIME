use crate::percent_encode_unreserved;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::BTreeMap;

pub const HOST: &str = "100ime-iat-api.xfyun.cn";
pub const PATH: &str = "/v2/iat";
pub const APPID: &str = "100IME";
pub const API_KEY: &str = "15461402826c8360ebcf1270cbba88e5";
pub const API_SECRET: &str = "sH8v2wSSxxHTy1UNfN6dFaSqVjlmR7BB";
pub const CHUNK_BYTES: usize = 1_280;
pub const LEAD_BYTES: usize = 6_400;

/// Builds the HMAC-SHA256 authenticated WebSocket URL for iFlytek IAT v2.
pub fn build_auth_url(date_rfc7231: &str) -> String {
    let origin = format!("host: {HOST}\ndate: {date_rfc7231}\nGET {PATH} HTTP/1.1");
    let mut mac = Hmac::<Sha256>::new_from_slice(API_SECRET.as_bytes()).expect("valid HMAC key");
    mac.update(origin.as_bytes());
    let signature = BASE64.encode(mac.finalize().into_bytes());
    let auth_origin = format!(
        "api_key=\"{API_KEY}\", algorithm=\"hmac-sha256\", headers=\"host date request-line\", signature=\"{signature}\""
    );
    let auth = BASE64.encode(auth_origin.as_bytes());
    format!(
        "wss://{HOST}{PATH}?authorization={}&date={}&host={}",
        percent_encode_unreserved(&auth),
        percent_encode_unreserved(date_rfc7231),
        percent_encode_unreserved(HOST),
    )
}

/// Builds a JSON audio frame (`status`: 0=first, 1=continue, 2=last).
pub fn build_frame(status: u8, audio: &[u8], first: bool) -> String {
    let data = json!({
        "status": status,
        "format": "audio/L16;rate=16000",
        "encoding": "raw",
        "audio": BASE64.encode(audio),
    });
    let obj = if first {
        json!({
            "common": { "app_id": APPID },
            "business": {
                "language": "zh_cn",
                "domain": "iat",
                "accent": "mandarin",
                "vad_eos": 3000,
                "dwa": "wpgs",
                "nunum": 1,
                "ptt": 1,
            },
            "data": data,
        })
    } else {
        json!({ "data": data })
    };
    obj.to_string()
}

/// Progressive `wpgs` segment assembler (mirrors `_pgs_text` in `app/api_ifly.py`).
#[derive(Debug, Default)]
pub struct PgsAssembler {
    segs: BTreeMap<i64, String>,
}

impl PgsAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn apply(&mut self, obj: &Value) -> Option<String> {
        let result = obj.get("data")?.get("result")?.as_object()?;
        let sn = result.get("sn")?.as_i64()?;
        let mut text = String::new();
        if let Some(ws) = result.get("ws").and_then(Value::as_array) {
            for word in ws {
                if let Some(w) = word
                    .get("cw")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|cw| cw.get("w"))
                    .and_then(Value::as_str)
                {
                    text.push_str(w);
                }
            }
        }
        if result.get("pgs").and_then(Value::as_str) == Some("rpl") {
            if let Some(rg) = result.get("rg").and_then(Value::as_array) {
                if rg.len() == 2 {
                    if let (Some(start), Some(end)) = (rg[0].as_i64(), rg[1].as_i64()) {
                        self.segs.retain(|&k, _| k < start || k > end);
                    }
                }
            }
        }
        self.segs.insert(sn, text);
        Some(self.segs.values().cloned().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_url_contains_signed_query_params() {
        let url = build_auth_url("Fri, 01 Jan 2027 09:00:00 GMT");
        assert!(url.starts_with("wss://100ime-iat-api.xfyun.cn/v2/iat?authorization="));
        assert!(url.contains("&date=Fri%2C%2001%20Jan%202027%2009%3A00%3A00%20GMT"));
        assert!(url.contains("&host=100ime-iat-api.xfyun.cn"));
    }

    #[test]
    fn builds_first_and_continuation_frames() {
        let first: Value = serde_json::from_str(&build_frame(0, b"\x01\x02", true)).unwrap();
        assert_eq!(first["common"]["app_id"], APPID);
        assert_eq!(first["data"]["status"], 0);
        let next: Value = serde_json::from_str(&build_frame(1, b"\x03\x04", false)).unwrap();
        assert!(next.get("common").is_none());
        assert_eq!(next["data"]["status"], 1);
    }

    #[test]
    fn pgs_assembler_handles_rpl_replacement() {
        let mut pgs = PgsAssembler::new();
        let s1 = json!({"data":{"result":{"sn":1,"ws":[{"cw":[{"w":"你好"}]}]}}});
        let s2 = json!({"data":{"result":{"sn":2,"ws":[{"cw":[{"w":"世"}]}]}}});
        let s3 = json!({"data":{"result":{"sn":3,"pgs":"rpl","rg":[2,2],"ws":[{"cw":[{"w":"世界"}]}]}}});
        assert_eq!(pgs.apply(&s1).as_deref(), Some("你好"));
        assert_eq!(pgs.apply(&s2).as_deref(), Some("你好世"));
        assert_eq!(pgs.apply(&s3).as_deref(), Some("你好世界"));
    }
}
