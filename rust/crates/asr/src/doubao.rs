use crate::opus::{OpusApplication, OpusEncoder};
use crate::proto::{pb_parse, pb_string, pb_varint, PBuf, ProtoError};
use crate::{AsrEngine, AsrError, AsrSession};
use doubao_voice_core::AsrEngineKind;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const WS_URL: &str = "wss://frontier-audio-ime-ws.doubao.com/ocean/api/v1/ws";
pub const REGISTER_URL: &str = "https://log-klink.zijieapi.com/service/2/device_register/";
pub const APP_ID: &str = "401734";
pub const APP_KEY: &str = "OrnqKvSSrs";
pub const OK_STATUS: i32 = 20_000_000;
pub const FRAME_BYTES: usize = 640;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneProfile {
    pub brand: String,
    pub model: String,
    pub os: String,
    pub api: String,
    pub build: String,
    pub resolution: String,
    pub dpi: String,
}

impl Default for PhoneProfile {
    fn default() -> Self {
        Self {
            brand: "google".to_string(),
            model: "Pixel 8".to_string(),
            os: "15".to_string(),
            api: "35".to_string(),
            build: "AP4A.250205.002".to_string(),
            resolution: "1080*2400".to_string(),
            dpi: "420".to_string(),
        }
    }
}

impl PhoneProfile {
    pub fn user_agent(&self) -> String {
        format!(
            "com.bytedance.android.doubaoime/100406010 (Linux; U; Android {}; en_US; {}; Build/{}; Cronet/TTNetVersion:94cf429a 2025-11-17 QuicVersion:1f89f732 2025-05-08",
            self.os, self.model, self.build
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoubaoDevice {
    pub did: String,
    pub phone: PhoneProfile,
}

pub fn build_register_body(phone: &PhoneProfile, cdid: &str, now_ms: u64) -> String {
    json!({
        "magic_tag": "ss_app_log",
        "header": {
            "aid": APP_ID,
            "app_name": "oime",
            "channel": "official",
            "version_code": "100406010",
            "version_name": "1.4.6",
            "manifest_version_code": "100406010",
            "update_version_code": "100406010",
            "package": "com.bytedance.android.doubaoime",
            "device_platform": "android",
            "os": "android",
            "os_api": phone.api,
            "os_version": phone.os,
            "device_type": phone.model,
            "device_brand": phone.brand,
            "device_model": phone.model,
            "resolution": phone.resolution,
            "dpi": phone.dpi,
            "language": "zh",
            "timezone": "8",
            "access": "wifi",
            "rom": phone.build,
            "rom_version": phone.build,
            "device_id": 0,
            "install_id": 0,
            "cdid": cdid,
            "openudid": format!("{:016x}", now_ms),
            "clientudid": Uuid::new_v4().to_string(),
            "region": "CN",
            "tz_name": "Asia/Shanghai",
            "tz_offset": 28800,
            "sim_region": "cn",
            "carrier_region": "cn",
            "cpu_abi": "arm64-v8a",
            "build_serial": "unknown",
            "not_request_sender": 0,
            "sig_hash": "",
            "google_aid": "",
            "mc": "",
            "serial_number": "",
        },
        "_gen_time": now_ms,
    })
    .to_string()
}

pub fn parse_register_response(raw_json: &str) -> Result<String, AsrError> {
    let obj: serde_json::Value =
        serde_json::from_str(raw_json).map_err(|e| AsrError::Protocol(e.to_string()))?;
    let did = obj
        .get("device_id_str")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned)
        .or_else(|| obj.get("device_id").map(|v| v.to_string().trim_matches('"').to_string()))
        .unwrap_or_default();
    if did.is_empty() || did == "0" {
        return Err(AsrError::Protocol("doubao device register rejected".to_string()));
    }
    Ok(did)
}

pub fn register_device(phone: PhoneProfile) -> Result<DoubaoDevice, AsrError> {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let cdid = Uuid::new_v4().to_string();
    let body = build_register_body(&phone, &cdid, now_ms);
    let url = format!(
        "{REGISTER_URL}?aid={APP_ID}&app_name=oime&channel=official&version_code=100406010&version_name=1.4.6&device_platform=android&os=android&ssmix=a&_rticket={now_ms}&cdid={cdid}&ac=wifi"
    );
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .build()
        .into();
    let mut resp = agent
        .post(&url)
        .header("User-Agent", &phone.user_agent())
        .header("Content-Type", "application/json")
        .send(body)
        .map_err(|e| AsrError::Network(e.to_string()))?;
    let raw = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| AsrError::Network(e.to_string()))?;
    let did = parse_register_response(&raw)?;
    Ok(DoubaoDevice { did, phone })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoubaoResponse {
    pub event: String,
    pub status: i32,
    pub message: String,
    pub result: String,
}

/// Encodes a Doubao cloud ASR protobuf request frame.
pub fn build_request(
    token: &str,
    method: &str,
    payload: &str,
    audio: &[u8],
    rid: &str,
    frame: u64,
) -> Vec<u8> {
    let mut pb = PBuf::new();
    if !token.is_empty() {
        pb = pb.string(2, token);
    }
    pb = pb.string(3, "ASR").string(5, method);
    if !payload.is_empty() {
        pb = pb.string(6, payload);
    }
    if !audio.is_empty() {
        pb = pb.bytes(7, audio);
    }
    pb = pb.string(8, rid);
    if frame != 0 {
        pb = pb.varint(9, frame);
    }
    pb.into_bytes()
}

/// Decodes a Doubao cloud ASR protobuf response frame.
pub fn parse_response(data: &[u8]) -> Result<DoubaoResponse, ProtoError> {
    let fields = pb_parse(data)?;
    let raw_status = pb_varint(&fields, 5).unwrap_or(0);
    let status = (raw_status & 0xFFFF_FFFF) as i32;
    Ok(DoubaoResponse {
        event: pb_string(&fields, 4),
        status,
        message: pb_string(&fields, 6),
        result: pb_string(&fields, 7),
    })
}

fn is_cjk(ch: char) -> bool {
    let code = ch as u32;
    (0x2E80..=0x9FFF).contains(&code)
        || (0xF900..=0xFAFF).contains(&code)
        || (0xFF00..=0xFFEF).contains(&code)
}

/// Joins recognized sentences, inserting a space between adjacent non-CJK tokens.
pub fn join_sentences(parts: &[&str]) -> String {
    let mut out = String::new();
    for text in parts {
        if text.is_empty() {
            continue;
        }
        if let (Some(prev), Some(next)) = (out.chars().last(), text.chars().next()) {
            if !is_cjk(prev) && !is_cjk(next) {
                out.push(' ');
            }
        }
        out.push_str(text);
    }
    out
}

/// Tracks multi-sentence final/interim results by index.
#[derive(Debug, Default)]
pub struct DoubaoSentences {
    finals: BTreeMap<usize, String>,
    current: String,
}

impl DoubaoSentences {
    pub fn set_final(&mut self, index: usize, text: String) {
        if !text.trim().is_empty() {
            self.finals.insert(index, text);
            self.current.clear();
        }
    }

    pub fn set_interim(&mut self, text: String) {
        self.current = text;
    }

    pub fn assembled(&self) -> String {
        let mut parts: Vec<&str> = self.finals.values().map(String::as_str).collect();
        if !self.current.is_empty() {
            parts.push(self.current.as_str());
        }
        join_sentences(&parts)
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct DoubaoApiEngine;

impl DoubaoApiEngine {
    pub fn new() -> Self {
        Self
    }
}

impl AsrEngine for DoubaoApiEngine {
    fn kind(&self) -> AsrEngineKind {
        AsrEngineKind::DoubaoApi
    }

    fn start_session(&self) -> Result<Box<dyn AsrSession>, AsrError> {
        // Doubao cloud API requires 16 kbps / complexity 5 VOIP Opus frames via `app/opus.dll`.
        let _encoder = OpusEncoder::new(16_000, 5, OpusApplication::Voip, None)?;
        Err(AsrError::NotImplemented(AsrEngineKind::DoubaoApi))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_and_response_roundtrip() {
        let req = build_request("tok", "SendAudio", "", b"\x01\x02", "rid-1", 3);
        let fields = pb_parse(&req).unwrap();
        assert_eq!(pb_string(&fields, 2), "tok");
        assert_eq!(pb_string(&fields, 3), "ASR");
        assert_eq!(pb_string(&fields, 5), "SendAudio");
        assert_eq!(pb_string(&fields, 8), "rid-1");
        assert_eq!(pb_varint(&fields, 9), Some(3));

        let resp_raw = PBuf::new()
            .string(4, "ASRResult")
            .varint(5, 0xFFFF_FFFF)
            .string(6, "err")
            .string(7, "你好")
            .into_bytes();
        let resp = parse_response(&resp_raw).unwrap();
        assert_eq!(resp.event, "ASRResult");
        assert_eq!(resp.status, -1);
        assert_eq!(resp.message, "err");
        assert_eq!(resp.result, "你好");
    }

    #[test]
    fn joins_cjk_without_space_and_latin_with_space() {
        assert_eq!(join_sentences(&["你好", "世界"]), "你好世界");
        assert_eq!(join_sentences(&["hello", "world"]), "hello world");
        assert_eq!(join_sentences(&["你好", "world"]), "你好world");
    }

    #[test]
    fn parses_device_register_response() {
        assert_eq!(
            parse_register_response(r#"{"device_id_str":"1234567890"}"#).unwrap(),
            "1234567890"
        );
        assert!(parse_register_response(r#"{"device_id":0}"#).is_err());
    }

    #[test]
    fn tracks_final_and_interim_sentences() {
        let mut s = DoubaoSentences::default();
        s.set_final(0, "你好".to_string());
        s.set_interim("世界".to_string());
        assert_eq!(s.assembled(), "你好世界");
    }
}
