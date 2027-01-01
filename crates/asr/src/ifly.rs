use crate::{percent_encode_unreserved, AsrEngine, AsrError, AsrSession};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use doubao_voice_core::AsrEngineKind;
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::BTreeMap;
use std::net::TcpStream;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Condvar, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};
use tungstenite::{stream::MaybeTlsStream, Message, WebSocket};

pub const HOST: &str = "100ime-iat-api.xfyun.cn";
pub const PATH: &str = "/v2/iat";
pub const APPID: &str = "100IME";
pub const API_KEY: &str = "15461402826c8360ebcf1270cbba88e5";
pub const API_SECRET: &str = "sH8v2wSSxxHTy1UNfN6dFaSqVjlmR7BB";
pub const CHUNK_BYTES: usize = 1_280;
pub const LEAD_BYTES: usize = 6_400;
const MAX_PENDING_BYTES: usize = 16_000 * 2 * 30;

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

#[derive(Default)]
struct SharedState {
    audio: Vec<u8>,
    text: String,
    error: Option<String>,
    done: bool,
    released: bool,
}

/// Streaming iFlytek IAT v2 cloud ASR engine.
#[derive(Debug, Default, Clone, Copy)]
pub struct IflyEngine;

impl IflyEngine {
    pub fn new() -> Self {
        Self
    }
}

impl AsrEngine for IflyEngine {
    fn kind(&self) -> AsrEngineKind {
        AsrEngineKind::Ifly
    }

    fn start_session(&self) -> Result<Box<dyn AsrSession>, AsrError> {
        let date = httpdate::fmt_http_date(SystemTime::now());
        let url = build_auth_url(&date);
        let (ws, _) = tungstenite::connect(url.as_str())
            .map_err(|e| AsrError::Network(format!("ifly connect failed: {e}")))?;
        if let MaybeTlsStream::Rustls(tls) = ws.get_ref() {
            let _ = tls.sock.set_read_timeout(Some(Duration::from_millis(500)));
        } else if let MaybeTlsStream::Plain(tcp) = ws.get_ref() {
            let _ = tcp.set_read_timeout(Some(Duration::from_millis(500)));
        }
        Ok(Box::new(IflySession::spawn(ws)))
    }
}

pub struct IflySession {
    state: Arc<(Mutex<SharedState>, Condvar)>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl IflySession {
    fn spawn(mut ws: WebSocket<MaybeTlsStream<TcpStream>>) -> Self {
        let state = Arc::new((Mutex::new(SharedState::default()), Condvar::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let st = Arc::clone(&state);
        let st_flag = Arc::clone(&stop);

        let worker = thread::spawn(move || {
            let mut pending = vec![0u8; LEAD_BYTES];
            let mut first = true;
            let mut next_send = Instant::now();
            let mut pgs = PgsAssembler::new();

            while !st_flag.load(Ordering::Relaxed) {
                let released = {
                    let (lock, _) = &*st;
                    let mut guard = lock.lock().unwrap();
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
                    let status = if first { 0 } else { 1 };
                    let frame = build_frame(status, &chunk, first);
                    first = false;
                    if let Err(e) = ws.send(Message::Text(frame.into())) {
                        set_error(&st, format!("ifly send error: {e}"));
                        st_flag.store(true, Ordering::Relaxed);
                        break;
                    }
                    next_send = (next_send + Duration::from_millis(40))
                        .max(Instant::now() - Duration::from_millis(40));
                }

                drain_reads(&mut ws, &mut pgs, &st, &st_flag);

                if released {
                    break;
                }
                if !st_flag.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(10));
                }
            }

            if !st_flag.load(Ordering::Relaxed) {
                {
                    let (lock, _) = &*st;
                    let mut guard = lock.lock().unwrap();
                    if !guard.audio.is_empty() {
                        pending.append(&mut guard.audio);
                    }
                }
                while pending.len() >= CHUNK_BYTES {
                    let chunk: Vec<u8> = pending.drain(..CHUNK_BYTES).collect();
                    let frame = build_frame(if first { 0 } else { 1 }, &chunk, first);
                    first = false;
                    if ws.send(Message::Text(frame.into())).is_err() {
                        break;
                    }
                }
                if !pending.is_empty() {
                    let frame = build_frame(if first { 0 } else { 1 }, &pending, first);
                    first = false;
                    let _ = ws.send(Message::Text(frame.into()));
                }
                let _ = ws.send(Message::Text(build_frame(2, &[], first).into()));

                let deadline = Instant::now() + Duration::from_secs(4);
                while Instant::now() < deadline && !st_flag.load(Ordering::Relaxed) {
                    drain_reads(&mut ws, &mut pgs, &st, &st_flag);
                    let is_done = st.0.lock().unwrap().done;
                    if is_done {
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
    pgs: &mut PgsAssembler,
    state: &Arc<(Mutex<SharedState>, Condvar)>,
    stop: &Arc<AtomicBool>,
) {
    loop {
        match ws.read() {
            Ok(Message::Text(raw)) => {
                let Ok(obj) = serde_json::from_str::<Value>(raw.as_str()) else {
                    continue;
                };
                if obj.get("code").and_then(Value::as_i64).unwrap_or(0) != 0 {
                    let msg = obj
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("ifly server error")
                        .to_string();
                    set_error(state, msg);
                    stop.store(true, Ordering::Relaxed);
                    return;
                }
                if let Some(text) = pgs.apply(&obj) {
                    state.0.lock().unwrap().text = text;
                }
                if obj
                    .get("data")
                    .and_then(|d| d.get("status"))
                    .and_then(Value::as_i64)
                    == Some(2)
                {
                    let (lock, cvar) = &**state;
                    lock.lock().unwrap().done = true;
                    cvar.notify_all();
                    return;
                }
            }
            Ok(Message::Close(_)) => {
                let (lock, cvar) = &**state;
                lock.lock().unwrap().done = true;
                cvar.notify_all();
                return;
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(ref e))
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                return;
            }
            Err(_) => {
                return;
            }
        }
    }
}

impl AsrSession for IflySession {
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
        {
            let mut guard = self.state.0.lock().unwrap();
            guard.released = true;
        }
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

impl Drop for IflySession {
    fn drop(&mut self) {
        self.cancel();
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
