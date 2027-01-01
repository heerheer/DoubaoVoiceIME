use crate::opus::{OpusApplication, OpusEncoder};
use crate::{identity, AsrEngine, AsrError, AsrSession};
use doubao_voice_core::AsrEngineKind;
use flate2::{write::DeflateEncoder, Compression};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use rustls_pki_types::ServerName;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Condvar, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const HOST: &str = "vse.baidu.com";
pub const BASE: &str = "/v2";
pub const VER: &str = "4.8.3.285";
pub const PID: u32 = 597;
pub const KEY: &str = "com.baidu.input_nlu";
pub const APP: &str = "com.baidu.input";
pub const PACK: usize = 8;
pub const FRAME_BYTES: usize = 640;
pub const LEAD_BYTES: usize = 6_400;
pub const REALTIME_LOG: &[u8] = b"{\"realtime-log\":\"INPUT&a1&13.3.16.2&0&com.baidu.input\"}";
const DATA_FILE: &str = "baidu.json";
const MAX_PENDING_BYTES: usize = 16_000 * 2 * 30;
const MAX_FRAME_LEN: usize = 1_000_000;

#[derive(Serialize, Deserialize)]
struct BaiduData {
    cuid: String,
}

pub fn load_or_create_cuid() -> String {
    if let Some(saved) = identity::load_data::<BaiduData>(DATA_FILE) {
        if !saved.cuid.is_empty() {
            return saved.cuid;
        }
    }
    let cuid = format!(
        "{}|{}",
        Uuid::new_v4().simple().to_string().to_ascii_uppercase(),
        identity::rand_lower(9).to_ascii_uppercase()
    );
    let _ = identity::save_data(DATA_FILE, &BaiduData { cuid: cuid.clone() });
    cuid
}

/// Wraps a payload with `<I (len + 1) | typ | payload`.
pub fn pack_packet(typ: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + payload.len());
    out.extend_from_slice(&((payload.len() as u32) + 1).to_le_bytes());
    out.push(typ);
    out.extend_from_slice(payload);
    out
}

/// Builds the deflated start packet matching `_start_pkt` in `app/api_baidu.py`.
pub fn build_start_packet(sn: &str, cuid: &str) -> Vec<u8> {
    let obj = json!({
        "key": KEY,
        "appid": PID,
        "pam": "",
        "vp_pam": "",
        "wwd": "",
        "ctl": "{\"s_wake\":true,\"s_sdk_vad_mode\":1,\"s_link_switch\":\"ws\"}",
        "cuid": cuid,
        "sdk_vad_mode": 0,
        "pfm": "",
        "ver": VER,
        "use_mapping": 0,
        "map_multi_info": "",
        "pid": PID,
        "smr": 16000,
        "trig": 0,
        "enable_combined_tts": 1,
        "sn": sn,
        "lsn": sn,
        "rgn_id": "",
        "app": APP,
        "offline_auth_ctrl": 0,
        "cid": 0,
        "prop_list": [10005],
        "debug": 0,
        "msn": sn,
        "crt": 0,
        "dep": "{\"pkg\":\"com.apple.mobilenotes\"}",
        "cookie": "",
        "masr": 0,
        "midx": 1,
        "fun": 537198592,
    });
    let raw = obj.to_string().into_bytes();
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(&raw).expect("deflate write");
    let deflated = encoder.finish().expect("deflate finish");
    let crc = crc32fast::hash(&raw);

    let mut payload = Vec::with_capacity(10 + deflated.len() + 8);
    payload.extend_from_slice(b"u{");
    payload.extend_from_slice(&[8, 0, 0, 0, 0, 0, 0, 3]);
    payload.extend_from_slice(&deflated);
    payload.extend_from_slice(&crc.to_le_bytes());
    payload.extend_from_slice(&(raw.len() as u32).to_le_bytes());
    pack_packet(0, &payload)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaiduDownEvent {
    Ignore,
    Text { text: String, is_final: bool },
    Error(String),
    Done,
}

/// Parses a single Baidu `/v2/down` frame (`typ` + JSON body).
pub fn parse_down_frame(typ: u8, body: &[u8]) -> BaiduDownEvent {
    if typ == 243 {
        return BaiduDownEvent::Done;
    }
    if typ == 244 || body.is_empty() {
        return BaiduDownEvent::Ignore;
    }
    let Ok(obj) = serde_json::from_slice::<Value>(body) else {
        return BaiduDownEvent::Ignore;
    };
    let is_final = obj.get("result_type").and_then(Value::as_str) == Some("TS_RESULT_TYPE_ONEBSET");
    if let Some(word) = obj
        .get("result")
        .and_then(|r| r.get("word"))
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_str)
    {
        return BaiduDownEvent::Text {
            text: word.to_string(),
            is_final,
        };
    }
    let err_no = obj.get("err_no").and_then(Value::as_i64).unwrap_or(0);
    if err_no != 0 {
        let msg = obj
            .get("err_msg")
            .and_then(Value::as_str)
            .unwrap_or("baidu server error")
            .to_string();
        return BaiduDownEvent::Error(format!("{err_no}: {msg}"));
    }
    if is_final {
        BaiduDownEvent::Done
    } else {
        BaiduDownEvent::Ignore
    }
}

/// Builds an Opus audio batch packet (`first` prepends `0x44 0x00 0x00 0x00`).
pub fn build_audio_batch_packet(encoded_frames: &[Vec<u8>], first: bool) -> Vec<u8> {
    let total: usize = encoded_frames.iter().map(Vec::len).sum();
    let mut payload = Vec::with_capacity(total + if first { 4 } else { 0 });
    if first {
        payload.extend_from_slice(&[0x44, 0x00, 0x00, 0x00]);
    }
    for frame in encoded_frames {
        payload.extend_from_slice(frame);
    }
    pack_packet(1, &payload)
}

fn tls_config() -> Arc<ClientConfig> {
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let cfg = ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("valid TLS protocol versions")
    .with_root_certificates(roots)
    .with_no_client_auth();
    Arc::new(cfg)
}

fn open_tls_stream(
    host: &str,
    port: u16,
    read_timeout: Duration,
) -> Result<StreamOwned<ClientConnection, TcpStream>, AsrError> {
    let addr = format!("{host}:{port}")
        .to_socket_addrs()
        .map_err(|e| AsrError::Network(format!("baidu dns failed: {e}")))?
        .next()
        .ok_or_else(|| AsrError::Network("baidu dns returned no address".to_string()))?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(10))
        .map_err(|e| AsrError::Network(format!("baidu connect failed: {e}")))?;
    let _ = tcp.set_read_timeout(Some(read_timeout));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(10)));
    let server_name = ServerName::try_from(host.to_string())
        .map_err(|e| AsrError::Protocol(format!("invalid server name: {e}")))?;
    let conn = ClientConnection::new(tls_config(), server_name)
        .map_err(|e| AsrError::Network(format!("baidu tls init failed: {e}")))?;
    Ok(StreamOwned::new(conn, tcp))
}

fn write_chunk<W: Write>(writer: &mut W, data: &[u8]) -> io::Result<()> {
    write!(writer, "{:X}\r\n", data.len())?;
    writer.write_all(data)?;
    writer.write_all(b"\r\n")?;
    writer.flush()
}

/// Streaming HTTP/1.1 response body reader that transparently decodes chunked transfer encoding.
pub struct HttpStreamReader<R: Read> {
    inner: BufReader<R>,
    chunked: bool,
    chunk_remaining: usize,
    eof: bool,
}

impl<R: Read> HttpStreamReader<R> {
    pub fn from_stream(stream: R) -> io::Result<Self> {
        let mut inner = BufReader::new(stream);
        let mut status_line = String::new();
        if inner.read_line(&mut status_line)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "empty HTTP response",
            ));
        }
        let status_code = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        if status_code != 200 {
            return Err(io::Error::other(format!("HTTP {status_code}: {}", status_line.trim())));
        }

        let mut chunked = false;
        loop {
            let mut line = String::new();
            let n = inner.read_line(&mut line)?;
            if n == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                if k.trim().eq_ignore_ascii_case("transfer-encoding")
                    && v.to_ascii_lowercase().contains("chunked")
                {
                    chunked = true;
                }
            }
        }

        Ok(Self {
            inner,
            chunked,
            chunk_remaining: 0,
            eof: false,
        })
    }

    fn read_chunk_size(&mut self) -> io::Result<usize> {
        let mut line = String::new();
        if self.inner.read_line(&mut line)? == 0 {
            return Ok(0);
        }
        let trimmed = line.trim();
        let size_hex = trimmed.split(';').next().unwrap_or("").trim();
        usize::from_str_radix(size_hex, 16).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid chunk size {size_hex:?}: {e}"),
            )
        })
    }

    fn consume_crlf(&mut self) -> io::Result<()> {
        let mut crlf = [0u8; 2];
        self.inner.read_exact(&mut crlf)
    }
}

impl<R: Read> Read for HttpStreamReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.eof || buf.is_empty() {
            return Ok(0);
        }
        if !self.chunked {
            let n = self.inner.read(buf)?;
            if n == 0 {
                self.eof = true;
            }
            return Ok(n);
        }

        while self.chunk_remaining == 0 {
            let size = self.read_chunk_size()?;
            if size == 0 {
                self.eof = true;
                return Ok(0);
            }
            self.chunk_remaining = size;
        }

        let to_read = buf.len().min(self.chunk_remaining);
        let n = self.inner.read(&mut buf[..to_read])?;
        if n == 0 {
            self.eof = true;
            return Ok(0);
        }
        self.chunk_remaining -= n;
        if self.chunk_remaining == 0 {
            self.consume_crlf()?;
        }
        Ok(n)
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

#[derive(Debug, Default, Clone, Copy)]
pub struct BaiduEngine;

impl BaiduEngine {
    pub fn new() -> Self {
        Self
    }
}

impl AsrEngine for BaiduEngine {
    fn kind(&self) -> AsrEngineKind {
        AsrEngineKind::Baidu
    }

    fn start_session(&self) -> Result<Box<dyn AsrSession>, AsrError> {
        // Baidu requires 32 kbps / complexity 10 / CBR (vbr=0) Opus frames via `app/opus.dll`.
        let encoder = OpusEncoder::new(32_000, 10, OpusApplication::Audio, Some(0))?;
        let cuid = load_or_create_cuid();
        let sn = Uuid::new_v4().simple().to_string();

        let mut down = open_tls_stream(HOST, 443, Duration::from_secs(10))?;
        let down_req = format!(
            "POST {BASE}/down?sn={sn} HTTP/1.1\r\nHost: {HOST}\r\nContent-Type: text/json\r\nAccept-Encoding: identity\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        down.write_all(down_req.as_bytes())
            .and_then(|_| down.flush())
            .map_err(|e| AsrError::Network(format!("baidu down request failed: {e}")))?;

        let mut up = open_tls_stream(HOST, 443, Duration::from_secs(10))?;
        let up_req = format!(
            "POST {BASE}/up?sn={sn} HTTP/1.1\r\nHost: {HOST}\r\nContent-Type: application/octet-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
        );
        up.write_all(up_req.as_bytes())
            .and_then(|_| write_chunk(&mut up, &build_start_packet(&sn, &cuid)))
            .and_then(|_| write_chunk(&mut up, &pack_packet(5, REALTIME_LOG)))
            .map_err(|e| AsrError::Network(format!("baidu up start failed: {e}")))?;

        Ok(Box::new(BaiduSession::spawn(down, up, encoder)))
    }
}

pub struct BaiduSession {
    state: Arc<(Mutex<SharedState>, Condvar)>,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    sender: Option<JoinHandle<()>>,
}

impl BaiduSession {
    fn spawn(
        down: StreamOwned<ClientConnection, TcpStream>,
        mut up: StreamOwned<ClientConnection, TcpStream>,
        mut encoder: OpusEncoder,
    ) -> Self {
        let state = Arc::new((Mutex::new(SharedState::default()), Condvar::new()));
        let stop = Arc::new(AtomicBool::new(false));

        let st_read = Arc::clone(&state);
        let stop_read = Arc::clone(&stop);
        let reader = thread::spawn(move || {
            let mut http = match HttpStreamReader::from_stream(down) {
                Ok(r) => r,
                Err(e) => {
                    if !stop_read.load(Ordering::Relaxed) {
                        set_error(&st_read, format!("baidu down HTTP error: {e}"));
                    }
                    return;
                }
            };
            while !stop_read.load(Ordering::Relaxed) {
                let mut head = [0u8; 4];
                if let Err(e) = http.read_exact(&mut head) {
                    if !stop_read.load(Ordering::Relaxed) {
                        set_error(&st_read, format!("baidu down read error: {e}"));
                    }
                    break;
                }
                let frame_len = u32::from_le_bytes(head) as usize;
                if frame_len == 0 || frame_len > MAX_FRAME_LEN {
                    set_error(&st_read, format!("baidu invalid frame len: {frame_len}"));
                    break;
                }
                let mut frame = vec![0u8; frame_len];
                if let Err(e) = http.read_exact(&mut frame) {
                    if !stop_read.load(Ordering::Relaxed) {
                        set_error(&st_read, format!("baidu frame read error: {e}"));
                    }
                    break;
                }
                match parse_down_frame(frame[0], &frame[1..]) {
                    BaiduDownEvent::Ignore => {}
                    BaiduDownEvent::Text { text, is_final } => {
                        let (lock, cvar) = &*st_read;
                        let mut guard = lock.lock().unwrap();
                        guard.text = text;
                        if is_final {
                            guard.done = true;
                            cvar.notify_all();
                            break;
                        }
                    }
                    BaiduDownEvent::Error(msg) => {
                        set_error(&st_read, msg);
                        break;
                    }
                    BaiduDownEvent::Done => {
                        let (lock, cvar) = &*st_read;
                        lock.lock().unwrap().done = true;
                        cvar.notify_all();
                        break;
                    }
                }
            }
            let (lock, cvar) = &*st_read;
            lock.lock().unwrap().done = true;
            cvar.notify_all();
        });

        let st_send = Arc::clone(&state);
        let stop_send = Arc::clone(&stop);
        let sender = thread::spawn(move || {
            let mut pending = vec![0u8; LEAD_BYTES];
            let mut batch: Vec<Vec<u8>> = Vec::with_capacity(PACK);
            let mut first = true;
            let mut next_send = Instant::now();

            while !stop_send.load(Ordering::Relaxed) {
                let released = {
                    let mut guard = st_send.0.lock().unwrap();
                    if !guard.audio.is_empty() {
                        pending.append(&mut guard.audio);
                    }
                    guard.released
                };

                while pending.len() >= FRAME_BYTES && !stop_send.load(Ordering::Relaxed) {
                    let frame: Vec<u8> = pending.drain(..FRAME_BYTES).collect();
                    let encoded = match encoder.encode_baidu(&frame) {
                        Ok(p) => p,
                        Err(e) => {
                            set_error(&st_send, format!("baidu opus error: {e}"));
                            stop_send.store(true, Ordering::Relaxed);
                            break;
                        }
                    };
                    batch.push(encoded);
                    if batch.len() >= PACK {
                        let now = Instant::now();
                        if next_send > now {
                            thread::sleep(next_send - now);
                        }
                        let pkt = build_audio_batch_packet(&batch, first);
                        first = false;
                        batch.clear();
                        if let Err(e) = write_chunk(&mut up, &pkt) {
                            set_error(&st_send, format!("baidu send error: {e}"));
                            stop_send.store(true, Ordering::Relaxed);
                            break;
                        }
                        next_send = (next_send + Duration::from_millis(160))
                            .max(Instant::now() - Duration::from_millis(160));
                    }
                }

                if released {
                    break;
                }
                if !stop_send.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(10));
                }
            }

            if !stop_send.load(Ordering::Relaxed) {
                {
                    let mut guard = st_send.0.lock().unwrap();
                    if !guard.audio.is_empty() {
                        pending.append(&mut guard.audio);
                    }
                }
                while pending.len() >= FRAME_BYTES {
                    let frame: Vec<u8> = pending.drain(..FRAME_BYTES).collect();
                    if let Ok(encoded) = encoder.encode_baidu(&frame) {
                        batch.push(encoded);
                    }
                }
                if !pending.is_empty() {
                    pending.resize(FRAME_BYTES, 0);
                    if let Ok(encoded) = encoder.encode_baidu(&pending) {
                        batch.push(encoded);
                    }
                }
                while batch.len() >= PACK {
                    let slice: Vec<Vec<u8>> = batch.drain(..PACK).collect();
                    let pkt = build_audio_batch_packet(&slice, first);
                    first = false;
                    if write_chunk(&mut up, &pkt).is_err() {
                        break;
                    }
                }
                if !batch.is_empty() {
                    let pkt = build_audio_batch_packet(&batch, first);
                    let _ = write_chunk(&mut up, &pkt);
                }
                let _ = write_chunk(&mut up, &pack_packet(9, &[]));
                let _ = write_chunk(&mut up, &pack_packet(7, &[]));
                let _ = up.write_all(b"0\r\n\r\n").and_then(|_| up.flush());

                let (lock, cvar) = &*st_send;
                let guard = lock.lock().unwrap();
                let _ = cvar.wait_timeout_while(guard, Duration::from_secs(8), |s| !s.done);
            }
            stop_send.store(true, Ordering::Relaxed);
        });

        Self {
            state,
            stop,
            reader: Some(reader),
            sender: Some(sender),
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

impl AsrSession for BaiduSession {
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
        if let Some(handle) = self.sender.take() {
            let _ = handle.join();
        }
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.reader.take() {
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
        {
            let (lock, cvar) = &*self.state;
            lock.lock().unwrap().done = true;
            cvar.notify_all();
        }
        if let Some(handle) = self.sender.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
    }

    fn interim_text(&self) -> Option<String> {
        let guard = self.state.0.lock().ok()?;
        crate::non_empty_trimmed(&guard.text)
    }
}

impl Drop for BaiduSession {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::DeflateDecoder;
    use std::io::Cursor;

    #[test]
    fn start_packet_header_deflate_and_crc_are_valid() {
        let pkt = build_start_packet("sn123", "CUID|ABC");
        let body_len = u32::from_le_bytes(pkt[0..4].try_into().unwrap()) as usize;
        assert_eq!(body_len, pkt.len() - 4);
        assert_eq!(pkt[4], 0);
        let payload = &pkt[5..];
        assert_eq!(&payload[0..2], b"u{");
        assert_eq!(&payload[2..10], &[8, 0, 0, 0, 0, 0, 0, 3]);

        let deflated = &payload[10..payload.len() - 8];
        let crc =
            u32::from_le_bytes(payload[payload.len() - 8..payload.len() - 4].try_into().unwrap());
        let raw_len = u32::from_le_bytes(payload[payload.len() - 4..].try_into().unwrap()) as usize;

        let mut raw = Vec::new();
        DeflateDecoder::new(deflated).read_to_end(&mut raw).unwrap();
        assert_eq!(raw.len(), raw_len);
        assert_eq!(crc32fast::hash(&raw), crc);
        let json_str = String::from_utf8(raw).unwrap();
        assert!(json_str.contains("\"cuid\":\"CUID|ABC\""));
    }

    #[test]
    fn parses_downlink_text_error_and_done_frames() {
        assert_eq!(parse_down_frame(243, b""), BaiduDownEvent::Done);
        assert_eq!(parse_down_frame(244, b"{}"), BaiduDownEvent::Ignore);
        assert_eq!(
            parse_down_frame(
                1,
                r#"{"result":{"word":["你好百度"]},"result_type":"TS_RESULT_TYPE_ONEBSET"}"#
                    .as_bytes()
            ),
            BaiduDownEvent::Text {
                text: "你好百度".to_string(),
                is_final: true
            }
        );
        assert_eq!(
            parse_down_frame(1, br#"{"err_no":3001,"err_msg":"bad request"}"#),
            BaiduDownEvent::Error("3001: bad request".to_string())
        );
    }

    #[test]
    fn http_stream_reader_decodes_chunked_frames() {
        let json = r#"{"result":{"word":["你好"]},"result_type":"TS_RESULT_TYPE_ONEBSET"}"#;
        let frame = pack_packet(1, json.as_bytes());
        let mut raw_http = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        let split = frame.len() / 2;
        write!(raw_http, "{:X}\r\n", split).unwrap();
        raw_http.extend_from_slice(&frame[..split]);
        raw_http.extend_from_slice(b"\r\n");
        write!(raw_http, "{:X}\r\n", frame.len() - split).unwrap();
        raw_http.extend_from_slice(&frame[split..]);
        raw_http.extend_from_slice(b"\r\n0\r\n\r\n");

        let mut reader = HttpStreamReader::from_stream(Cursor::new(raw_http)).unwrap();
        let mut head = [0u8; 4];
        reader.read_exact(&mut head).unwrap();
        let len = u32::from_le_bytes(head) as usize;
        let mut body = vec![0u8; len];
        reader.read_exact(&mut body).unwrap();
        assert_eq!(
            parse_down_frame(body[0], &body[1..]),
            BaiduDownEvent::Text {
                text: "你好".to_string(),
                is_final: true
            }
        );
    }

    #[test]
    fn http_stream_reader_handles_non_chunked_body() {
        let raw_http = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec();
        let mut reader = HttpStreamReader::from_stream(Cursor::new(raw_http)).unwrap();
        let mut out = String::new();
        reader.read_to_string(&mut out).unwrap();
        assert_eq!(out, "hello");
    }
}
