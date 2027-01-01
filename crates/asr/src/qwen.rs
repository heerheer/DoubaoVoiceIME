use crate::{identity, percent_encode_unreserved, AsrEngine, AsrError, AsrSession, PBuf};
use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use doubao_voice_core::AsrEngineKind;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::Sha1;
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

pub const VE: &str = "1.2.35.46";
pub const ORIGIN: &str = "https://www.qianwen.com";
pub const WS_BASE: &str = "wss://voice-input.qianwen.com/ws/v1/voice";
pub const HMAC_KEY: &[u8] = b"2d473b000fdb53e617446f805d4eaaacbb324bd16ee9f6d8237abd0ab79c5e48";
pub const AES_KEY: &[u8; 16] = b"a0a6237b2b735a54";
pub const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15 TONGYI_DESKTOP/0.1.0 QuarkPC/ime_voice";
pub const CHUNK_BYTES: usize = 3_840;
pub const LEAD_BYTES: usize = 6_400;
const DATA_FILE: &str = "qwen.json";
const MAX_PENDING_BYTES: usize = 16_000 * 2 * 30;

type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;

#[derive(Serialize, Deserialize)]
struct QwenData {
    utdid: String,
}

fn now_ms() -> u64 {
    identity::now_ms()
}

fn load_or_create_utdid() -> String {
    if let Some(data) = identity::load_data::<QwenData>(DATA_FILE) {
        if !data.utdid.is_empty() {
            return data.utdid;
        }
    }
    let hex_id = Uuid::new_v4().simple().to_string().to_ascii_uppercase();
    let utdid = format!("VK{}", &hex_id[..20]);
    let _ = identity::save_data(DATA_FILE, &QwenData { utdid: utdid.clone() });
    utdid
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QwenAuth {
    pub ut: String,
    pub chid: String,
    pub reqt: String,
    pub sign: String,
}

impl QwenAuth {
    pub fn build(utdid: &str, chid: &str, reqt_ms: u64) -> Self {
        let mut packed = vec![0x4e, 0xa4];
        let encrypted = Aes128CbcEnc::new(AES_KEY.into(), AES_KEY.into())
            .encrypt_padded_vec_mut::<Pkcs7>(utdid.as_bytes());
        packed.extend_from_slice(&encrypted);
        let ut = BASE64.encode(&packed);
        let reqt = reqt_ms.to_string();

        let sign_input = format!("{ut}{VE}{chid}{reqt}");
        let mut mac = Hmac::<Sha1>::new_from_slice(HMAC_KEY).expect("valid HMAC-SHA1 key");
        mac.update(sign_input.as_bytes());
        let sign = format!("4ea4{}", hex::encode(mac.finalize().into_bytes()));

        Self {
            ut,
            chid: chid.to_string(),
            reqt,
            sign,
        }
    }

    pub fn query(&self) -> String {
        format!(
            "chid={}&biz_id=ai_qwen_input&from=kkframenew_quark_asr&uc_param_str=vepffrprsvchut&ut={}&ve={VE}&pf=8002&pr=qwen&fr=mac&sv=release&ch=qianwen-ime",
            self.chid,
            percent_encode_unreserved(&self.ut),
        )
    }

    pub fn headers(&self) -> Vec<(&'static str, String)> {
        vec![
            ("clt-acs-ut", percent_encode_unreserved(&self.ut)),
            ("clt-acs-ve", VE.to_string()),
            ("clt-acs-kp", String::new()),
            ("clt-acs-reqt", self.reqt.clone()),
            ("clt-acs-wsgnver", "1".to_string()),
            ("clt-acs-request-params", "chid".to_string()),
            ("clt-acs-sign", self.sign.clone()),
            ("clt-acs-caer", "tlbe".to_string()),
            ("x-wpk-reqid", self.chid.clone()),
        ]
    }
}

pub fn build_attach_packet(chid: &str, reqt_ms: u64) -> Vec<u8> {
    let reqt = reqt_ms.to_string();
    let asr = json!({
        "body": {
            "bitDepth": "16",
            "channel": "mono",
            "format": "pcm",
            "maxEndSilence": "180000",
            "maxStartSilence": "180000",
            "sampleRate": "16000",
            "type": "manualStreamStop",
        },
        "chid": chid,
        "header": { "clt-acs-reqt": reqt, "ai_polish_mode": "off" },
        "param": {},
        "route": "/app/live/init",
    });
    let pipe = json!({
        "biz_data": {},
        "biz_id": "ai_command",
        "chat_client": "native",
        "client_tm": reqt,
        "endpoint_config": {},
        "from": "kkframenew_quark_asr",
        "scene": "voice_input_assistant",
        "ai_polish_mode": "off",
    });
    PBuf::new()
        .string(1, "/voice_assistant/channel/attach")
        .string(2, chid)
        .kv(3, "clt-acs-reqt", &reqt)
        .kv(5, "asrConfig", &asr.to_string())
        .kv(5, "pipelineContext", &pipe.to_string())
        .kv(5, "trigger", "local_device")
        .into_bytes()
}

fn base_packet(route: &str, chid: &str, round_id: &str, session_id: &str, reqt_ms: u64) -> PBuf {
    PBuf::new()
        .string(1, route)
        .string(2, chid)
        .kv(3, "clt-acs-reqt", &reqt_ms.to_string())
        .kv(4, "roundId", round_id)
        .kv(4, "sessionId", session_id)
}

pub fn build_audio_packet(
    chid: &str,
    round_id: &str,
    session_id: &str,
    pcm: &[u8],
    reqt_ms: u64,
) -> Vec<u8> {
    let audio = PBuf::new().string(1, "audio").string(2, "pcm").bytes(3, pcm);
    base_packet(
        "/voice_assistant/channel/asr/send",
        chid,
        round_id,
        session_id,
        reqt_ms,
    )
    .kv(5, "streamInputState", "process")
    .message(6, &audio)
    .into_bytes()
}

pub fn build_complete_packet(
    chid: &str,
    round_id: &str,
    session_id: &str,
    reqt_ms: u64,
) -> Vec<u8> {
    base_packet(
        "/voice_assistant/channel/asr/complete",
        chid,
        round_id,
        session_id,
        reqt_ms,
    )
    .into_bytes()
}

/// Recursively finds the latest non-empty `content.text` value in a Qwen JSON payload.
pub fn extract_text(value: &Value) -> Option<String> {
    let mut found = None;
    walk_text(value, &mut found);
    found
}

fn walk_text(value: &Value, out: &mut Option<String>) {
    match value {
        Value::Object(map) => {
            if let Some(text) = map
                .get("content")
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
            {
                if !text.trim().is_empty() {
                    *out = Some(text.to_string());
                }
            }
            for item in map.values() {
                walk_text(item, out);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                walk_text(item, out);
            }
        }
        _ => {}
    }
}

#[derive(Default)]
struct SharedState {
    audio: Vec<u8>,
    text: String,
    error: Option<String>,
    done: bool,
    released: bool,
}

/// Streaming Qwen cloud ASR engine (raw 16 kHz mono PCM over WSS).
#[derive(Debug, Default, Clone, Copy)]
pub struct QwenEngine;

impl QwenEngine {
    pub fn new() -> Self {
        Self
    }
}

impl AsrEngine for QwenEngine {
    fn kind(&self) -> AsrEngineKind {
        AsrEngineKind::Qwen
    }

    fn start_session(&self) -> Result<Box<dyn AsrSession>, AsrError> {
        let chid = format!("{}_1", Uuid::new_v4());
        let auth = QwenAuth::build(&load_or_create_utdid(), &chid, now_ms());
        let url = format!("{WS_BASE}?{}", auth.query());
        let mut req = url
            .as_str()
            .into_client_request()
            .map_err(|e| AsrError::Protocol(format!("qwen request error: {e}")))?;
        let headers = req.headers_mut();
        headers.insert("Cache-Control", HeaderValue::from_static("no-cache"));
        headers.insert("User-Agent", HeaderValue::from_static(UA));
        headers.insert("Origin", HeaderValue::from_static(ORIGIN));
        for (k, v) in auth.headers() {
            if let Ok(val) = HeaderValue::from_str(&v) {
                headers.insert(k, val);
            }
        }

        let (mut ws, _) = tungstenite::connect(req)
            .map_err(|e| AsrError::Network(format!("qwen connect failed: {e}")))?;
        set_read_timeout(&ws, Duration::from_millis(500));

        let attach = build_attach_packet(&auth.chid, now_ms());
        ws.send(Message::Binary(attach.into()))
            .map_err(|e| AsrError::Network(format!("qwen attach send failed: {e}")))?;

        let deadline = Instant::now() + Duration::from_secs(8);
        let mut session_id = String::new();
        let mut round_id = String::new();
        while session_id.is_empty() && Instant::now() < deadline {
            match ws.read() {
                Ok(Message::Text(raw)) => {
                    if let Ok(obj) = serde_json::from_str::<Value>(raw.as_str()) {
                        if let Some(sid) = obj
                            .get("data")
                            .and_then(|d| d.get("sessionId"))
                            .and_then(Value::as_str)
                        {
                            if !sid.is_empty() {
                                session_id = sid.to_string();
                                round_id = obj
                                    .get("data")
                                    .and_then(|d| d.get("roundId"))
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                    .map(ToOwned::to_owned)
                                    .unwrap_or_else(|| format!("ro_{sid}_0"));
                            }
                        }
                    }
                }
                Ok(Message::Binary(raw)) => {
                    if let Ok(obj) = serde_json::from_slice::<Value>(&raw) {
                        if let Some(sid) = obj
                            .get("data")
                            .and_then(|d| d.get("sessionId"))
                            .and_then(Value::as_str)
                        {
                            if !sid.is_empty() {
                                session_id = sid.to_string();
                                round_id = format!("ro_{sid}_0");
                            }
                        }
                    }
                }
                Err(tungstenite::Error::Io(ref e))
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(e) => {
                    return Err(AsrError::Network(format!("qwen attach failed: {e}")));
                }
                _ => {}
            }
        }
        if session_id.is_empty() {
            return Err(AsrError::Protocol("qwen attach missing sessionId".to_string()));
        }

        Ok(Box::new(QwenSession::spawn(
            ws, auth.chid, session_id, round_id,
        )))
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

pub struct QwenSession {
    state: Arc<(Mutex<SharedState>, Condvar)>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl QwenSession {
    fn spawn(
        mut ws: WebSocket<MaybeTlsStream<TcpStream>>,
        chid: String,
        session_id: String,
        mut round_id: String,
    ) -> Self {
        let state = Arc::new((Mutex::new(SharedState::default()), Condvar::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let st = Arc::clone(&state);
        let st_flag = Arc::clone(&stop);

        let worker = thread::spawn(move || {
            let mut pending = vec![0u8; LEAD_BYTES];
            let mut next_send = Instant::now();

            while !st_flag.load(Ordering::Relaxed) {
                let released = {
                    let mut guard = st.0.lock().unwrap();
                    if !guard.audio.is_empty() {
                        pending.append(&mut guard.audio);
                    }
                    guard.released
                };

                while pending.len() >= CHUNK_BYTES && !st_flag.load(Ordering::Relaxed) {
                    let now = Instant::now();
                    if next_send > now {
                        thread::sleep(next_send - now);
                    }
                    let chunk: Vec<u8> = pending.drain(..CHUNK_BYTES).collect();
                    let pkt = build_audio_packet(&chid, &round_id, &session_id, &chunk, now_ms());
                    if let Err(e) = ws.send(Message::Binary(pkt.into())) {
                        st.0.lock().unwrap().error = Some(format!("qwen send error: {e}"));
                        st_flag.store(true, Ordering::Relaxed);
                        break;
                    }
                    next_send = (next_send + Duration::from_millis(120))
                        .max(Instant::now() - Duration::from_millis(120));
                }

                drain_reads(&mut ws, &st, &st_flag, &mut round_id);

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
                while pending.len() >= CHUNK_BYTES {
                    let chunk: Vec<u8> = pending.drain(..CHUNK_BYTES).collect();
                    let pkt = build_audio_packet(&chid, &round_id, &session_id, &chunk, now_ms());
                    if ws.send(Message::Binary(pkt.into())).is_err() {
                        break;
                    }
                }
                if !pending.is_empty() {
                    pending.resize(CHUNK_BYTES, 0);
                    let pkt = build_audio_packet(&chid, &round_id, &session_id, &pending, now_ms());
                    let _ = ws.send(Message::Binary(pkt.into()));
                }
                let complete = build_complete_packet(&chid, &round_id, &session_id, now_ms());
                let _ = ws.send(Message::Binary(complete.into()));

                let deadline = Instant::now() + Duration::from_secs(2);
                while Instant::now() < deadline && !st_flag.load(Ordering::Relaxed) {
                    drain_reads(&mut ws, &st, &st_flag, &mut round_id);
                    if st.0.lock().unwrap().done {
                        break;
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            }

            let _ = ws.close(None);
            let (lock, cvar) = &*st;
            lock.lock().unwrap().done = true;
            cvar.notify_all();
        });

        Self {
            state,
            stop,
            worker: Some(worker),
        }
    }
}

fn drain_reads(
    ws: &mut WebSocket<MaybeTlsStream<TcpStream>>,
    state: &Arc<(Mutex<SharedState>, Condvar)>,
    stop: &Arc<AtomicBool>,
    round_id: &mut String,
) {
    loop {
        let obj: Value = match ws.read() {
            Ok(Message::Text(raw)) => match serde_json::from_str(raw.as_str()) {
                Ok(v) => v,
                Err(_) => continue,
            },
            Ok(Message::Binary(raw)) => match serde_json::from_slice(&raw) {
                Ok(v) => v,
                Err(_) => continue,
            },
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

        if let Some(new_round) = obj
            .get("data")
            .and_then(|d| d.get("newRoundId"))
            .and_then(Value::as_str)
        {
            if !new_round.is_empty() {
                *round_id = new_round.to_string();
                let (lock, cvar) = &**state;
                lock.lock().unwrap().done = true;
                cvar.notify_all();
                stop.store(true, Ordering::Relaxed);
                return;
            }
        }
        if let Some(text) = extract_text(&obj) {
            state.0.lock().unwrap().text = text;
        }
    }
}

impl AsrSession for QwenSession {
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

impl Drop for QwenSession {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{pb_parse, pb_string};

    #[test]
    fn builds_deterministic_auth_and_headers() {
        let auth = QwenAuth::build("VK0123456789ABCDEF0123", "test-chid_1", 1_700_000_000_000);
        let decoded = BASE64.decode(&auth.ut).unwrap();
        assert_eq!(&decoded[..2], &[0x4e, 0xa4]);
        assert!(auth.sign.starts_with("4ea4"));
        assert_eq!(auth.sign.len(), 4 + 40);
        assert!(auth.query().contains("chid=test-chid_1"));
        assert_eq!(auth.headers().len(), 9);
    }

    #[test]
    fn builds_attach_audio_and_complete_packets() {
        let attach = build_attach_packet("chid-1", 1234);
        let fields = pb_parse(&attach).unwrap();
        assert_eq!(pb_string(&fields, 1), "/voice_assistant/channel/attach");
        assert_eq!(pb_string(&fields, 2), "chid-1");

        let audio = build_audio_packet("chid-1", "r1", "s1", b"\x01\x02", 1235);
        let fields = pb_parse(&audio).unwrap();
        assert_eq!(pb_string(&fields, 1), "/voice_assistant/channel/asr/send");

        let done = build_complete_packet("chid-1", "r1", "s1", 1236);
        let fields = pb_parse(&done).unwrap();
        assert_eq!(pb_string(&fields, 1), "/voice_assistant/channel/asr/complete");
    }

    #[test]
    fn extracts_nested_content_text() {
        let payload = json!({
            "data": {
                "items": [
                    {"content": {"text": "你好"}},
                    {"content": {"text": "你好世界"}}
                ]
            }
        });
        assert_eq!(extract_text(&payload).as_deref(), Some("你好世界"));
    }
}
