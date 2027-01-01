use crate::opus::{OpusApplication, OpusEncoder};
use crate::proto::{pb_parse, pb_string, pb_varint, PBuf, ProtoError};
use crate::{identity, percent_encode_unreserved, AsrEngine, AsrError, AsrSession};
use doubao_voice_core::AsrEngineKind;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::TcpStream;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Condvar, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tungstenite::{
    client::IntoClientRequest, http::HeaderValue, stream::MaybeTlsStream, Message, WebSocket,
};
use uuid::Uuid;

pub const WS_URL: &str = "wss://frontier-audio-ime-ws.doubao.com/ocean/api/v1/ws";
pub const REGISTER_URL: &str = "https://log-klink.zijieapi.com/service/2/device_register/";
pub const APP_ID: &str = "401734";
pub const APP_KEY: &str = "OrnqKvSSrs";
pub const OK_STATUS: i32 = 20_000_000;
pub const FIRST: u64 = 1;
pub const MIDDLE: u64 = 3;
pub const LAST: u64 = 9;
pub const FRAME_BYTES: usize = 640;
const DATA_FILE: &str = "doubao_api.json";
const MAX_PENDING_BYTES: usize = 16_000 * 2 * 30;

const PHONES: &[(&str, &str, &str, &str, &str, &str, &str)] = &[
    ("google", "Pixel 7 Pro", "16", "36", "BP2A.250605.031.A2", "1080*2340", "420"),
    ("google", "Pixel 8", "15", "35", "AP4A.250205.002", "1080*2400", "420"),
    ("google", "Pixel 9", "15", "35", "AP4A.250205.002", "1080*2424", "420"),
    ("google", "Pixel 6", "14", "34", "AP2A.240805.005", "1080*2400", "420"),
    ("samsung", "SM-S9210", "14", "34", "UP1A.231005.007", "1080*2340", "480"),
    ("samsung", "SM-S9280", "14", "34", "UP1A.231005.007", "1080*2340", "450"),
    ("samsung", "SM-S9180", "14", "34", "UP1A.231005.007", "1080*2316", "450"),
    ("Xiaomi", "23127PN0CC", "14", "34", "UKQ1.230804.001", "1200*2670", "440"),
    ("Xiaomi", "2211133C", "14", "34", "UKQ1.230804.001", "1080*2400", "440"),
    ("Xiaomi", "24129PN74C", "15", "35", "AQ3A.240912.001", "1200*2670", "440"),
    ("Redmi", "23090RA98C", "14", "34", "UKQ1.231003.002", "1220*2712", "440"),
    ("Redmi", "23113RKC6C", "14", "34", "UKQ1.231003.002", "1440*3200", "560"),
    ("vivo", "V2309A", "14", "34", "UP1A.231005.007", "1260*2800", "480"),
    ("vivo", "V2324A", "14", "34", "UP1A.231005.007", "1260*2800", "480"),
    ("OPPO", "PHZ110", "14", "34", "UKQ1.231108.001", "1264*2780", "480"),
    ("OnePlus", "PJD110", "14", "34", "UKQ1.230924.001", "1440*3168", "560"),
    ("OnePlus", "PJE110", "14", "34", "UKQ1.230924.001", "1264*2780", "480"),
];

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
    pub fn random() -> Self {
        let idx = (Uuid::new_v4().as_bytes()[0] as usize) % PHONES.len();
        let (brand, model, os, api, build, resolution, dpi) = PHONES[idx];
        Self {
            brand: brand.to_string(),
            model: model.to_string(),
            os: os.to_string(),
            api: api.to_string(),
            build: build.to_string(),
            resolution: resolution.to_string(),
            dpi: dpi.to_string(),
        }
    }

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
            "openudid": format!("{now_ms:016x}"),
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
    let obj: Value =
        serde_json::from_str(raw_json).map_err(|e| AsrError::Protocol(e.to_string()))?;
    let did = obj
        .get("device_id_str")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned)
        .or_else(|| {
            obj.get("device_id")
                .map(|v| v.to_string().trim_matches('"').to_string())
        })
        .unwrap_or_default();
    if did.is_empty() || did == "0" {
        return Err(AsrError::Protocol(
            "doubao device register rejected".to_string(),
        ));
    }
    Ok(did)
}

pub fn register_device(phone: PhoneProfile) -> Result<DoubaoDevice, AsrError> {
    let now_ms = identity::now_ms();
    let cdid = Uuid::new_v4().to_string();
    let body = build_register_body(&phone, &cdid, now_ms);
    let url = format!(
        "{REGISTER_URL}?aid={APP_ID}&app_name=oime&channel=official&version_code=100406010&version_name=1.4.6&device_platform=android&os=android&ssmix=a&_rticket={now_ms}&cdid={cdid}&ac=wifi"
    );
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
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

pub fn load_or_register_device() -> Result<DoubaoDevice, AsrError> {
    if let Some(dev) = identity::load_data::<DoubaoDevice>(DATA_FILE) {
        if !dev.did.is_empty() {
            return Ok(dev);
        }
    }
    let dev = register_device(PhoneProfile::random())?;
    let _ = identity::save_data(DATA_FILE, &dev);
    Ok(dev)
}

pub fn reset_device() {
    identity::remove_data(DATA_FILE);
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
    next_index: usize,
}

impl DoubaoSentences {
    pub fn set_final(&mut self, index: usize, text: String) {
        if !text.trim().is_empty() {
            self.finals.insert(index, text);
            self.next_index = self.next_index.max(index + 1);
            self.current.clear();
        }
    }

    pub fn set_interim(&mut self, text: String) {
        self.current = text;
    }

    /// Parses a Doubao ASR result JSON payload (mirrors `_update` in `app/api_doubao.py`).
    pub fn apply_json(&mut self, raw: &str) -> Option<String> {
        let obj: Value = serde_json::from_str(raw).ok()?;
        let results = obj.get("results")?.as_array()?;
        let has_index = results
            .iter()
            .any(|r| r.as_object().is_some_and(|m| m.contains_key("index")));
        if !has_index {
            let text = results
                .first()
                .and_then(|r| r.get("text"))
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())?;
            self.finals.clear();
            self.current = text.to_string();
            return Some(text.to_string());
        }

        for result in results {
            let Some(map) = result.as_object() else {
                continue;
            };
            let Some(text) = map.get("text").and_then(Value::as_str).filter(|t| !t.is_empty())
            else {
                continue;
            };
            let nonstream = map
                .get("extra")
                .and_then(|e| e.get("nonstream_result"))
                .and_then(Value::as_bool)
                == Some(true);
            let is_interim = map.get("is_interim").and_then(Value::as_bool);
            let is_vad_finished = map.get("is_vad_finished").and_then(Value::as_bool);
            let fin = nonstream || (is_interim == Some(false) && is_vad_finished == Some(true));
            if fin {
                let index = map
                    .get("index")
                    .and_then(Value::as_u64)
                    .map(|v| v as usize)
                    .unwrap_or(self.next_index);
                self.set_final(index, text.to_string());
            } else {
                self.set_interim(text.to_string());
            }
        }
        Some(self.assembled())
    }

    pub fn assembled(&self) -> String {
        let mut parts: Vec<&str> = self.finals.values().map(String::as_str).collect();
        if !self.current.is_empty() {
            parts.push(self.current.as_str());
        }
        join_sentences(&parts)
    }
}

fn set_read_timeout(ws: &WebSocket<MaybeTlsStream<TcpStream>>, timeout: Duration) {
    match ws.get_ref() {
        MaybeTlsStream::Rustls(tls) => {
            let _ = tls.sock.set_read_timeout(Some(timeout));
        }
        MaybeTlsStream::Plain(tcp) => {
            let _ = tcp.set_read_timeout(Some(timeout));
        }
        _ => {}
    }
}

fn expect_event(
    ws: &mut WebSocket<MaybeTlsStream<TcpStream>>,
    expected: &str,
) -> Result<(), AsrError> {
    let deadline = Instant::now() + Duration::from_secs(10);
    set_read_timeout(ws, Duration::from_millis(500));
    while Instant::now() < deadline {
        let data = match ws.read() {
            Ok(Message::Binary(raw)) => raw,
            Ok(Message::Close(_)) => {
                return Err(AsrError::Network(format!(
                    "doubao closed waiting for {expected}"
                )));
            }
            Ok(_) => continue,
            Err(tungstenite::Error::Io(ref e))
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(e) => {
                return Err(AsrError::Network(format!(
                    "doubao read error waiting for {expected}: {e}"
                )));
            }
        };
        let Ok(resp) = parse_response(&data) else {
            continue;
        };
        if resp.event.ends_with("Failed") {
            return Err(AsrError::Protocol(format!(
                "doubao {} {} {}",
                resp.event, resp.status, resp.message
            )));
        }
        if resp.event == expected {
            if resp.status != OK_STATUS {
                return Err(AsrError::Protocol(format!(
                    "doubao {expected} {} {}",
                    resp.status, resp.message
                )));
            }
            return Ok(());
        }
    }
    Err(AsrError::Network(format!("doubao {expected} timeout")))
}

fn handshake() -> Result<(WebSocket<MaybeTlsStream<TcpStream>>, String), AsrError> {
    let device = load_or_register_device()?;
    let url = format!(
        "{WS_URL}?aid={APP_ID}&device_id={}",
        percent_encode_unreserved(&device.did)
    );
    let mut req = url
        .as_str()
        .into_client_request()
        .map_err(|e| AsrError::Protocol(format!("doubao request error: {e}")))?;
    let headers = req.headers_mut();
    if let Ok(ua) = HeaderValue::from_str(&device.phone.user_agent()) {
        headers.insert("User-Agent", ua);
    }
    headers.insert("proto-version", HeaderValue::from_static("v2"));
    headers.insert("x-custom-keepalive", HeaderValue::from_static("true"));

    let (mut ws, _) = tungstenite::connect(req)
        .map_err(|e| AsrError::Network(format!("doubao connect failed: {e}")))?;

    let rid = Uuid::new_v4().to_string();
    let start_task = build_request(APP_KEY, "StartTask", "", &[], &rid, 0);
    ws.send(Message::Binary(start_task.into()))
        .map_err(|e| AsrError::Network(format!("doubao StartTask failed: {e}")))?;
    expect_event(&mut ws, "TaskStarted")?;

    let session_payload = json!({
        "audio_info": { "channel": 1, "format": "speech_opus", "sample_rate": 16000 },
        "enable_punctuation": true,
        "enable_speech_rejection": true,
        "extra": {
            "app_name": "oime",
            "cell_compress_rate": 8,
            "did": device.did,
            "enable_asr_threepass": false,
            "enable_asr_twopass": true,
            "input_mode": "stream",
        },
    })
    .to_string();
    let start_session = build_request(APP_KEY, "StartSession", &session_payload, &[], &rid, 0);
    ws.send(Message::Binary(start_session.into()))
        .map_err(|e| AsrError::Network(format!("doubao StartSession failed: {e}")))?;
    expect_event(&mut ws, "SessionStarted")?;

    Ok((ws, rid))
}

fn meta_payload(ts0_ms: u64, index: u64) -> String {
    json!({
        "extra": {},
        "timestamp_ms": ts0_ms + index * 20,
    })
    .to_string()
}

#[derive(Default)]
struct SharedState {
    audio: Vec<u8>,
    text: String,
    error: Option<String>,
    done: bool,
    released: bool,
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
        let encoder = OpusEncoder::new(16_000, 5, OpusApplication::Voip, None)?;
        let (ws, rid) = match handshake() {
            Ok(res) => res,
            Err(_) => {
                reset_device();
                handshake()?
            }
        };
        Ok(Box::new(DoubaoApiSession::spawn(ws, encoder, rid)))
    }
}

pub struct DoubaoApiSession {
    state: Arc<(Mutex<SharedState>, Condvar)>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl DoubaoApiSession {
    fn spawn(
        mut ws: WebSocket<MaybeTlsStream<TcpStream>>,
        mut encoder: OpusEncoder,
        rid: String,
    ) -> Self {
        set_read_timeout(&ws, Duration::from_millis(20));
        let state = Arc::new((Mutex::new(SharedState::default()), Condvar::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let st = Arc::clone(&state);
        let st_flag = Arc::clone(&stop);

        let worker = thread::spawn(move || {
            let mut pending = Vec::new();
            let mut next_send = Instant::now();
            let mut index: u64 = 0;
            let ts0 = identity::now_ms();
            let mut sentences = DoubaoSentences::default();

            while !st_flag.load(Ordering::Relaxed) {
                let released = {
                    let mut guard = st.0.lock().unwrap();
                    if !guard.audio.is_empty() {
                        pending.append(&mut guard.audio);
                    }
                    guard.released
                };

                while pending.len() >= FRAME_BYTES && !st_flag.load(Ordering::Relaxed) {
                    let now = Instant::now();
                    if next_send > now {
                        thread::sleep(next_send - now);
                    }
                    let frame: Vec<u8> = pending.drain(..FRAME_BYTES).collect();
                    let packet = match encoder.encode(&frame) {
                        Ok(p) => p,
                        Err(e) => {
                            set_error(&st, format!("doubao opus error: {e}"));
                            st_flag.store(true, Ordering::Relaxed);
                            break;
                        }
                    };
                    let kind = if index == 0 { FIRST } else { MIDDLE };
                    let msg = build_request("", "TaskRequest", &meta_payload(ts0, index), &packet, &rid, kind);
                    if let Err(e) = ws.send(Message::Binary(msg.into())) {
                        set_error(&st, format!("doubao send error: {e}"));
                        st_flag.store(true, Ordering::Relaxed);
                        break;
                    }
                    index += 1;
                    next_send = (next_send + Duration::from_millis(20))
                        .max(Instant::now() - Duration::from_millis(20));
                }

                drain_reads(&mut ws, &mut sentences, &st, &st_flag);

                if released {
                    break;
                }
                if !st_flag.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(10));
                }
            }

            if !st_flag.load(Ordering::Relaxed) {
                {
                    let mut guard = st.0.lock().unwrap();
                    if !guard.audio.is_empty() {
                        pending.append(&mut guard.audio);
                    }
                }
                while pending.len() >= FRAME_BYTES {
                    let frame: Vec<u8> = pending.drain(..FRAME_BYTES).collect();
                    let Ok(packet) = encoder.encode(&frame) else {
                        break;
                    };
                    let kind = if index == 0 { FIRST } else { MIDDLE };
                    let msg = build_request("", "TaskRequest", &meta_payload(ts0, index), &packet, &rid, kind);
                    if ws.send(Message::Binary(msg.into())).is_err() {
                        break;
                    }
                    index += 1;
                }
                if !pending.is_empty() {
                    pending.resize(FRAME_BYTES, 0);
                    if let Ok(packet) = encoder.encode(&pending) {
                        let kind = if index == 0 { FIRST } else { MIDDLE };
                        let msg = build_request("", "TaskRequest", &meta_payload(ts0, index), &packet, &rid, kind);
                        let _ = ws.send(Message::Binary(msg.into()));
                        index += 1;
                    }
                }
                let last_msg = build_request("", "TaskRequest", &meta_payload(ts0, index), &[], &rid, LAST);
                let _ = ws.send(Message::Binary(last_msg.into()));
                let finish_msg = build_request(APP_KEY, "FinishSession", "", &[], &rid, 0);
                let _ = ws.send(Message::Binary(finish_msg.into()));

                set_read_timeout(&ws, Duration::from_millis(100));
                let wait_ms = 10_000 + index.saturating_mul(5);
                let deadline = Instant::now() + Duration::from_millis(wait_ms);
                while Instant::now() < deadline && !st_flag.load(Ordering::Relaxed) {
                    drain_reads(&mut ws, &mut sentences, &st, &st_flag);
                    if st.0.lock().unwrap().done {
                        break;
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            }

            let _ = ws.close(None);
            let final_text = sentences.assembled();
            let (lock, cvar) = &*st;
            let mut guard = lock.lock().unwrap();
            if !final_text.is_empty() {
                guard.text = final_text;
            }
            guard.done = true;
            cvar.notify_all();
        });

        Self {
            state,
            stop,
            worker: Some(worker),
        }
    }
}

fn set_error(state: &Arc<(Mutex<SharedState>, Condvar)>, msg: String) {
    let (lock, cvar) = &**state;
    let mut guard = lock.lock().unwrap();
    if guard.error.is_none() {
        guard.error = Some(msg);
    }
    guard.done = true;
    cvar.notify_all();
}

fn drain_reads(
    ws: &mut WebSocket<MaybeTlsStream<TcpStream>>,
    sentences: &mut DoubaoSentences,
    state: &Arc<(Mutex<SharedState>, Condvar)>,
    stop: &Arc<AtomicBool>,
) {
    loop {
        let data = match ws.read() {
            Ok(Message::Binary(raw)) => raw,
            Ok(Message::Close(_)) => {
                let (lock, cvar) = &**state;
                lock.lock().unwrap().done = true;
                cvar.notify_all();
                return;
            }
            Ok(_) => continue,
            Err(tungstenite::Error::Io(ref e))
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                return;
            }
            Err(_) => return,
        };
        let Ok(resp) = parse_response(&data) else {
            continue;
        };
        if !resp.result.is_empty() {
            if let Some(text) = sentences.apply_json(&resp.result) {
                state.0.lock().unwrap().text = text;
            }
        }
        if resp.event.ends_with("Failed") {
            set_error(
                state,
                format!("doubao {} {} {}", resp.event, resp.status, resp.message),
            );
            stop.store(true, Ordering::Relaxed);
            return;
        }
        if resp.event == "SessionFinished" {
            let (lock, cvar) = &**state;
            lock.lock().unwrap().done = true;
            cvar.notify_all();
            return;
        }
    }
}

impl AsrSession for DoubaoApiSession {
    fn push_pcm(&mut self, pcm_bytes: &[u8]) -> Result<(), AsrError> {
        if self.stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut guard = self.state.0.lock().unwrap();
        guard.audio.extend_from_slice(pcm_bytes);
        if guard.audio.len() > MAX_PENDING_BYTES {
            let drop_n = guard.audio.len() - MAX_PENDING_BYTES;
            guard.audio.drain(..drop_n);
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<String, AsrError> {
        self.state.0.lock().unwrap().released = true;
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        let guard = self.state.0.lock().unwrap();
        if !guard.text.trim().is_empty() {
            Ok(guard.text.clone())
        } else if let Some(err) = &guard.error {
            reset_device();
            Err(AsrError::Network(err.clone()))
        } else {
            Err(AsrError::EmptyResult)
        }
    }

    fn cancel(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }

    fn interim_text(&self) -> Option<String> {
        let guard = self.state.0.lock().ok()?;
        crate::non_empty_trimmed(&guard.text)
    }
}

impl Drop for DoubaoApiSession {
    fn drop(&mut self) {
        self.cancel();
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

    #[test]
    fn applies_indexed_and_non_indexed_result_json() {
        let mut s = DoubaoSentences::default();
        let single = r#"{"results":[{"text":"临时结果"}]}"#;
        assert_eq!(s.apply_json(single).as_deref(), Some("临时结果"));

        let s0 = r#"{"results":[{"index":0,"text":"你好","is_interim":false,"is_vad_finished":true}]}"#;
        assert_eq!(s.apply_json(s0).as_deref(), Some("你好"));

        let s1_interim = r#"{"results":[{"index":1,"text":"世","is_interim":true,"is_vad_finished":false}]}"#;
        assert_eq!(s.apply_json(s1_interim).as_deref(), Some("你好世"));

        let s1_final = r#"{"results":[{"index":1,"text":"世界","extra":{"nonstream_result":true}}]}"#;
        assert_eq!(s.apply_json(s1_final).as_deref(), Some("你好世界"));
    }
}
