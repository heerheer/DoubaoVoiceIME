use crate::opus::{OpusApplication, OpusEncoder};
use crate::proto::{pb_bytes, pb_parse, pb_string, pb_varint, pkcs7_pad, pkcs7_unpad, PBuf, ProtoError};
use crate::snappy::{snappy_compress, snappy_decompress};
use crate::{identity, AsrEngine, AsrError, AsrSession};
use aes::cipher::{generic_array::GenericArray, BlockDecrypt, BlockEncrypt, KeyInit};
use aes::Aes256;
use doubao_voice_core::AsrEngineKind;
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::HashMap;
use std::net::TcpStream;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tungstenite::{
    client::IntoClientRequest, http::HeaderValue, stream::MaybeTlsStream, Message, WebSocket,
};
use uuid::Uuid;

pub const HOST: &str = "wetype.weixin.qq.com";
pub const SIGN_KEY: &str = "zN7rB3bL4pO8jW1o";
pub const BOOT_KEY: &[u8; 32] = b"D4Y5U3Y2M0C0T7N4P1P7O2N6E1I2Y1U6";
pub const VERSION: &str = "2.2.3(657)";
pub const OS_TYPE: &str = "5";
pub const PLATFORM: &str = "2";
pub const DEVICE_MODEL: &str = "Mac16,12";
pub const CMD_DH: u32 = 2_147_483_646;
pub const CMD_UIN: u32 = 0x7FFF_FDFD;
pub const CMD_NOTIFY: u32 = 8_074;
pub const CMD_VOICE: u32 = 4_548;
pub const PACKETS_PER_REQUEST: usize = 6;
pub const FRAME_BYTES: usize = 640;
pub const LEAD_BYTES: usize = 6_400;
const DATA_FILE: &str = "wetype.json";
const MAX_PENDING_BYTES: usize = 16_000 * 2 * 30;

// secp128r1 domain parameters matching `_PointOps` in `app/api_wetype.py`.
const SECP128R1_P: u128 = 0xFFFFFFFD_FFFFFFFF_FFFFFFFF_FFFFFFFF;
const SECP128R1_A: u128 = 0xFFFFFFFD_FFFFFFFF_FFFFFFFF_FFFFFFFC;
const SECP128R1_N: u128 = 0xFFFFFFFE_00000000_75A30D1B_9038A115;
const SECP128R1_G: (u128, u128) = (
    0x161FF752_8B899B2D_0C28607C_A52C5B86,
    0xCF5AC839_5BAFEB13_C02DA292_DDED7A83,
);

fn mod_add(a: u128, b: u128, m: u128) -> u128 {
    let a = a % m;
    let b = b % m;
    if a >= m - b {
        a - (m - b)
    } else {
        a + b
    }
}

fn mod_sub(a: u128, b: u128, m: u128) -> u128 {
    let a = a % m;
    let b = b % m;
    if a >= b {
        a - b
    } else {
        m - (b - a)
    }
}

fn mod_mul(mut a: u128, mut b: u128, m: u128) -> u128 {
    let mut res = 0u128;
    a %= m;
    while b > 0 {
        if b & 1 == 1 {
            res = mod_add(res, a, m);
        }
        a = mod_add(a, a, m);
        b >>= 1;
    }
    res
}

fn mod_pow(mut base: u128, mut exp: u128, m: u128) -> u128 {
    let mut res = 1u128;
    base %= m;
    while exp > 0 {
        if exp & 1 == 1 {
            res = mod_mul(res, base, m);
        }
        base = mod_mul(base, base, m);
        exp >>= 1;
    }
    res
}

fn mod_inv(a: u128, p: u128) -> u128 {
    mod_pow(a, p - 2, p)
}

fn point_add(p: Option<(u128, u128)>, q: Option<(u128, u128)>) -> Option<(u128, u128)> {
    let (x1, y1) = match p {
        Some(pt) => pt,
        None => return q,
    };
    let (x2, y2) = match q {
        Some(pt) => pt,
        None => return p,
    };
    if x1 == x2 && mod_add(y1, y2, SECP128R1_P) == 0 {
        return None;
    }
    let slope = if (x1, y1) == (x2, y2) {
        let x1_sq = mod_mul(x1, x1, SECP128R1_P);
        let num = mod_add(mod_mul(3, x1_sq, SECP128R1_P), SECP128R1_A, SECP128R1_P);
        let den = mod_mul(2, y1, SECP128R1_P);
        mod_mul(num, mod_inv(den, SECP128R1_P), SECP128R1_P)
    } else {
        let num = mod_sub(y2, y1, SECP128R1_P);
        let den = mod_sub(x2, x1, SECP128R1_P);
        mod_mul(num, mod_inv(den, SECP128R1_P), SECP128R1_P)
    };
    let x3 = mod_sub(
        mod_sub(mod_mul(slope, slope, SECP128R1_P), x1, SECP128R1_P),
        x2,
        SECP128R1_P,
    );
    let y3 = mod_sub(
        mod_mul(slope, mod_sub(x1, x3, SECP128R1_P), SECP128R1_P),
        y1,
        SECP128R1_P,
    );
    Some((x3, y3))
}

fn point_mul(mut k: u128, mut point: (u128, u128)) -> Option<(u128, u128)> {
    let mut result = None;
    let mut addend = Some(point);
    while k > 0 {
        if k & 1 == 1 {
            result = point_add(result, addend);
        }
        addend = point_add(addend, addend);
        point = addend.unwrap_or(point);
        k >>= 1;
    }
    let _ = point;
    result
}

pub fn ecdh_keypair() -> (u128, String) {
    let raw = u128::from_be_bytes(*Uuid::new_v4().as_bytes());
    let k = (raw % (SECP128R1_N - 1)) + 1;
    let (x, y) = point_mul(k, SECP128R1_G).expect("valid secp128r1 scalar");
    (k, format!("04{x:032X}{y:032X}"))
}

pub fn ecdh_shared_x(secret: u128, pub_hex: &str) -> Result<String, AsrError> {
    if pub_hex.len() != 66 || !pub_hex.starts_with("04") {
        return Err(AsrError::Protocol("invalid wetype server public key".to_string()));
    }
    let x = u128::from_str_radix(&pub_hex[2..34], 16)
        .map_err(|_| AsrError::Protocol("invalid wetype pubkey x".to_string()))?;
    let y = u128::from_str_radix(&pub_hex[34..66], 16)
        .map_err(|_| AsrError::Protocol("invalid wetype pubkey y".to_string()))?;
    let (sx, _) = point_mul(secret, (x, y))
        .ok_or_else(|| AsrError::Protocol("wetype ECDH produced point at infinity".to_string()))?;
    Ok(format!("{sx:032X}"))
}

pub fn md5_upper(data: &[u8]) -> String {
    hex::encode_upper(Md5::digest(data))
}

fn sha256_upper(data: &[u8]) -> String {
    hex::encode_upper(Sha256::digest(data))
}

pub fn aes256_ecb_encrypt(key: &[u8; 32], plaintext: &[u8]) -> Vec<u8> {
    let cipher = Aes256::new(GenericArray::from_slice(key));
    let mut buf = pkcs7_pad(plaintext);
    for block in buf.chunks_exact_mut(16) {
        cipher.encrypt_block(GenericArray::from_mut_slice(block));
    }
    buf
}

pub fn aes256_ecb_decrypt(key: &[u8; 32], ciphertext: &[u8]) -> Result<Vec<u8>, ProtoError> {
    if ciphertext.is_empty() || ciphertext.len() % 16 != 0 {
        return Err(ProtoError::InvalidPadding);
    }
    let cipher = Aes256::new(GenericArray::from_slice(key));
    let mut buf = ciphertext.to_vec();
    for block in buf.chunks_exact_mut(16) {
        cipher.decrypt_block(GenericArray::from_mut_slice(block));
    }
    Ok(pkcs7_unpad(&buf)?.to_vec())
}

/// Compresses and encrypts a WeType protobuf body with Snappy + AES-256-ECB.
pub fn seal_body(key: &[u8; 32], raw_protobuf: &[u8]) -> Vec<u8> {
    let compressed = snappy_compress(raw_protobuf);
    aes256_ecb_encrypt(key, &compressed)
}

/// Decrypts and decompresses a WeType response body with AES-256-ECB + Snappy.
pub fn open_body(key: &[u8; 32], sealed: &[u8]) -> Result<Vec<u8>, AsrError> {
    let compressed =
        aes256_ecb_decrypt(key, sealed).map_err(|e| AsrError::Protocol(e.to_string()))?;
    snappy_decompress(&compressed).map_err(|e| AsrError::Protocol(e.to_string()))
}

pub fn frame_opus_packets(seq: u64, packets: &[Vec<u8>]) -> Vec<u8> {
    let mut framed = Vec::new();
    if seq == 1 {
        framed.extend_from_slice(b"#!OPUS_RAW_V1\x02\x01\x00");
    }
    for pkt in packets {
        framed.extend_from_slice(&(pkt.len() as u16).to_le_bytes());
        framed.extend_from_slice(pkt);
    }
    framed
}

pub fn build_voice_packet(
    voice_id: &str,
    payload: Option<&[u8]>,
    seq: u64,
    total: u64,
    is_end: bool,
) -> Vec<u8> {
    let mut inner = PBuf::new().string(2, voice_id);
    if let Some(p) = payload.filter(|b| !b.is_empty()) {
        inner = inner.bytes(4, p);
    }
    inner = inner.varint(5, 5);
    if is_end {
        inner = inner.varint(6, 1);
    }
    inner = inner.varint(7, seq);
    if total > 0 {
        inner = inner.varint(11, total);
    }
    inner.varint(22, 1).varint(23, 1).varint(24, 1).into_bytes()
}

#[derive(Serialize, Deserialize)]
struct WeTypeData {
    device: String,
    uin: String,
}

struct RoundtripReply {
    status: u64,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

struct WeTypeClient {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    task: u32,
    uin: String,
    device: String,
    session_key: Option<[u8; 32]>,
    server_public: String,
    uin_token: String,
}

impl WeTypeClient {
    fn open() -> Result<Self, AsrError> {
        let url = format!("wss://{HOST}/");
        let mut req = url
            .as_str()
            .into_client_request()
            .map_err(|e| AsrError::Protocol(format!("wetype request error: {e}")))?;
        req.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_static("wxws_pb"),
        );
        let (ws, _) = tungstenite::connect(req)
            .map_err(|e| AsrError::Network(format!("wetype connect failed: {e}")))?;
        match ws.get_ref() {
            MaybeTlsStream::Rustls(tls) => {
                let _ = tls.sock.set_read_timeout(Some(Duration::from_secs(15)));
            }
            MaybeTlsStream::Plain(tcp) => {
                let _ = tcp.set_read_timeout(Some(Duration::from_secs(15)));
            }
            _ => {}
        }

        let mut client = Self {
            ws,
            task: 0,
            uin: "0".to_string(),
            device: String::new(),
            session_key: None,
            server_public: String::new(),
            uin_token: String::new(),
        };
        if let Err(err) = client.handshake() {
            client.close();
            return Err(err);
        }
        Ok(client)
    }

    fn key(&self) -> Result<&[u8; 32], AsrError> {
        self.session_key
            .as_ref()
            .ok_or_else(|| AsrError::Protocol("wetype session key missing".to_string()))
    }

    fn handshake(&mut self) -> Result<(), AsrError> {
        self.roundtrip("/timestamp", &[], 0, "1", "")?;
        let saved = identity::load_data::<WeTypeData>(DATA_FILE);
        if let Some(ref data) = saved {
            if !data.device.is_empty() && !data.uin.is_empty() {
                self.device = data.device.clone();
                self.uin = data.uin.clone();
                if self.exchange_key(false).is_err() {
                    self.register()?;
                }
            } else {
                self.register()?;
            }
        } else {
            self.register()?;
        }

        let changed = match saved {
            Some(d) => d.device != self.device || d.uin != self.uin,
            None => true,
        };
        if changed {
            let _ = identity::save_data(
                DATA_FILE,
                &WeTypeData {
                    device: self.device.clone(),
                    uin: self.uin.clone(),
                },
            );
        }

        let notify_body = aes256_ecb_encrypt(self.key()?, &[]);
        self.roundtrip("/api_v2", &notify_body, CMD_NOTIFY, "1", "")?;
        Ok(())
    }

    fn exchange_key(&mut self, need_uin: bool) -> Result<(), AsrError> {
        let (secret, public) = ecdh_keypair();
        let mut req = PBuf::new().string(1, &public).string(2, &public);
        if need_uin {
            req = req.varint(3, 1);
        }
        req = req.string(4, &self.device);
        if !need_uin {
            let uin_num = self.uin.parse::<u64>().unwrap_or(0);
            req = req.varint(5, uin_num);
        }
        req = req.string(7, "").string(8, DEVICE_MODEL).string(9, "");
        let enc_req = aes256_ecb_encrypt(BOOT_KEY, req.as_bytes());
        let body = self.request("/oauth_pubkey_v2", &enc_req, CMD_DH, "")?;
        let plain = aes256_ecb_decrypt(BOOT_KEY, &body)
            .map_err(|e| AsrError::Protocol(format!("wetype dh decrypt failed: {e}")))?;
        let fields = pb_parse(&plain).map_err(|e| AsrError::Protocol(e.to_string()))?;
        let server = pb_string(&fields, 2);
        let token = pb_string(&fields, 4);
        if server.is_empty() || (need_uin && token.is_empty()) {
            return Err(AsrError::Protocol("wetype key exchange incomplete".to_string()));
        }
        let shared = ecdh_shared_x(secret, &server)?;
        let key_bytes: [u8; 32] = shared
            .as_bytes()
            .try_into()
            .map_err(|_| AsrError::Protocol("wetype shared key length mismatch".to_string()))?;
        self.session_key = Some(key_bytes);
        self.server_public = server;
        self.uin_token = token;
        Ok(())
    }

    fn register(&mut self) -> Result<(), AsrError> {
        self.uin = "0".to_string();
        let pad_len = 17usize.saturating_sub(DEVICE_MODEL.len());
        let body = format!(
            "MAC{}{}{}",
            "0".repeat(pad_len),
            DEVICE_MODEL,
            identity::rand_lower(12)
        );
        self.device = format!("{body}{}", md5_upper(format!("{body}{SIGN_KEY}").as_bytes()));
        self.exchange_key(true)?;
        let req = PBuf::new()
            .string(1, &self.device)
            .string(2, &self.server_public)
            .string(4, &self.uin_token);
        let enc_req = aes256_ecb_encrypt(self.key()?, req.as_bytes());
        let token = self.uin_token.clone();
        let reply = self.request("/gen_uin_v2", &enc_req, CMD_UIN, &token)?;
        let plain = aes256_ecb_decrypt(self.key()?, &reply)
            .map_err(|e| AsrError::Protocol(format!("wetype uin decrypt failed: {e}")))?;
        let fields = pb_parse(&plain).map_err(|e| AsrError::Protocol(e.to_string()))?;
        let issued = pb_varint(&fields, 2).unwrap_or(0);
        if issued == 0 {
            return Err(AsrError::Protocol("wetype did not issue UIN".to_string()));
        }
        self.uin = issued.to_string();
        Ok(())
    }

    fn voice(&mut self, inner: &[u8]) -> Result<(String, String), AsrError> {
        let outer = PBuf::new().bytes(1, inner);
        let body = seal_body(self.key()?, outer.as_bytes());
        let reply = self.roundtrip("/api_v2", &body, CMD_VOICE, "2", "")?;
        if reply.status != 200 || reply.body.is_empty() {
            return Err(AsrError::Protocol(format!(
                "wetype voice HTTP status {}",
                reply.status
            )));
        }
        let mut plain = aes256_ecb_decrypt(self.key()?, &reply.body)
            .map_err(|e| AsrError::Protocol(e.to_string()))?;
        let compress = reply
            .headers
            .get("Kb-CompressionType")
            .or_else(|| reply.headers.get("CompressionType"))
            .map(String::as_str);
        if compress == Some("2") {
            plain = snappy_decompress(&plain).map_err(|e| AsrError::Protocol(e.to_string()))?;
        }
        let top = pb_parse(&plain).map_err(|e| AsrError::Protocol(e.to_string()))?;
        let payload = pb_bytes(&top, 1).unwrap_or(&plain);
        let fields = pb_parse(payload).map_err(|e| AsrError::Protocol(e.to_string()))?;
        Ok((pb_string(&fields, 4), pb_string(&fields, 14)))
    }

    fn request(&mut self, path: &str, body: &[u8], cmd: u32, token: &str) -> Result<Vec<u8>, AsrError> {
        let reply = self.roundtrip(path, body, cmd, "1", token)?;
        if reply.status != 200 || reply.body.is_empty() {
            return Err(AsrError::Protocol(format!(
                "wetype {path} status {}",
                reply.status
            )));
        }
        Ok(reply.body)
    }

    fn roundtrip(
        &mut self,
        path: &str,
        body: &[u8],
        cmd: u32,
        compress: &str,
        token: &str,
    ) -> Result<RoundtripReply, AsrError> {
        let dh = cmd == CMD_DH;
        let gen_uin = cmd == CMD_UIN;
        if !(dh || gen_uin) {
            self.task = self.task.wrapping_add(1);
        }
        let task_id = if dh || gen_uin { cmd } else { self.task };
        let trace = identity::rand_lower(16);
        let digest = md5_upper(body);
        let ts = identity::now_ms().to_string();
        let cmd_str = cmd.to_string();
        let task_str = task_id.to_string();

        let sign_input = if dh {
            format!("{OS_TYPE}{VERSION}{PLATFORM}{ts}{digest}{trace}{cmd_str}{SIGN_KEY}")
        } else if gen_uin {
            format!("{OS_TYPE}{VERSION}{PLATFORM}{ts}{digest}{token}{trace}{cmd_str}{SIGN_KEY}")
        } else {
            format!(
                "{OS_TYPE}{VERSION}{PLATFORM}{cmd_str}0{ts}{digest}{}{trace}{task_str}{SIGN_KEY}",
                self.uin
            )
        };
        let sign = sha256_upper(sign_input.as_bytes());

        let mut headers: Vec<(&str, String)> = Vec::new();
        if !token.is_empty() {
            headers.push(("Kb-GenUinToken", token.to_string()));
        }
        headers.push(("Kb-Uin", self.uin.clone()));
        if dh || gen_uin {
            headers.push(("Kb-DeviceCodeRestrictionV2", "1".to_string()));
        }
        if !dh {
            if let Some(key) = &self.session_key {
                let suffix = std::str::from_utf8(&key[key.len() - 4..]).unwrap_or("");
                headers.push(("Kb-SharedKeySuffix", suffix.to_string()));
            }
            headers.push(("Kb-CmdId", cmd_str));
            headers.push(("Kb-SubCmdId", "0".to_string()));
        }
        headers.push(("Kb-OsType", OS_TYPE.to_string()));
        headers.push(("Kb-Version", VERSION.to_string()));
        headers.push(("Kb-SystemVersion", "27.0.0".to_string()));
        headers.push(("Kb-PackageType", "3".to_string()));
        headers.push(("Use_DebugNet", "0".to_string()));
        headers.push(("Kb-TimeStamp", ts));
        headers.push(("Kb-BodyMd5", digest));
        headers.push(("Kb-TraceId", trace));
        headers.push(("Kb-TaskId", task_str));
        headers.push(("Kb-Scene", "2".to_string()));
        headers.push(("Kb-Sign", sign));
        headers.push(("Content-Length", body.len().to_string()));
        headers.push(("Kb-CompressionType", compress.to_string()));
        headers.push(("Content-Type", "application/octet-stream".to_string()));
        headers.push(("HOST", HOST.to_string()));

        let mut http = PBuf::new().string(1, "POST").string(3, path).string(4, "");
        for (k, v) in headers {
            http = http.kv(5, k, &v);
        }
        http = http.bytes(6, body);
        let frame = PBuf::new()
            .varint(1, 0)
            .varint(2, 0)
            .varint(3, task_id as u64)
            .message(5, &http)
            .into_bytes();

        self.ws
            .send(Message::Binary(frame.into()))
            .map_err(|e| AsrError::Network(format!("wetype send failed: {e}")))?;

        let raw = loop {
            match self.ws.read() {
                Ok(Message::Binary(b)) => break b,
                Ok(Message::Close(_)) => {
                    return Err(AsrError::Network("wetype closed connection".to_string()));
                }
                Ok(_) => continue,
                Err(e) => {
                    return Err(AsrError::Network(format!("wetype recv failed: {e}")));
                }
            }
        };

        let top = pb_parse(&raw).map_err(|e| AsrError::Protocol(e.to_string()))?;
        let payload = pb_bytes(&top, 4).unwrap_or(&[]);
        let fields = pb_parse(payload).map_err(|e| AsrError::Protocol(e.to_string()))?;
        let mut reply_headers = HashMap::new();
        for f in &fields {
            if f.number == 5 {
                continue;
            }
            if let crate::proto::PbValue::Bytes(val) = f.value {
                if let Ok(kv) = pb_parse(val) {
                    let k = pb_string(&kv, 1);
                    let v = pb_string(&kv, 2);
                    if !k.is_empty() {
                        reply_headers.insert(k, v);
                    }
                }
            }
        }
        Ok(RoundtripReply {
            status: pb_varint(&fields, 2).unwrap_or(0),
            headers: reply_headers,
            body: pb_bytes(&fields, 5).unwrap_or(&[]).to_vec(),
        })
    }

    fn close(&mut self) {
        let _ = self.ws.close(None);
    }
}

#[derive(Default)]
struct SharedState {
    audio: Vec<u8>,
    text: String,
    polished: String,
    error: Option<String>,
    released: bool,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct WeChatEngine;

impl WeChatEngine {
    pub fn new() -> Self {
        Self
    }
}

impl AsrEngine for WeChatEngine {
    fn kind(&self) -> AsrEngineKind {
        AsrEngineKind::Wetype
    }

    fn start_session(&self) -> Result<Box<dyn AsrSession>, AsrError> {
        // Matches `common.OpusEncoder(64000, 9)` (default APPLICATION_AUDIO) in `app/api_wetype.py`.
        let encoder = OpusEncoder::new(64_000, 9, OpusApplication::Audio, None)?;
        let client = WeTypeClient::open()?;
        Ok(Box::new(WeChatSession::spawn(client, encoder)))
    }
}

pub struct WeChatSession {
    state: Arc<Mutex<SharedState>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl WeChatSession {
    fn spawn(mut client: WeTypeClient, mut encoder: OpusEncoder) -> Self {
        let state = Arc::new(Mutex::new(SharedState::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let st = Arc::clone(&state);
        let st_flag = Arc::clone(&stop);
        let voice_id = Uuid::new_v4().simple().to_string();

        let worker = thread::spawn(move || {
            let mut pending = vec![0u8; LEAD_BYTES];
            let mut packets: Vec<Vec<u8>> = Vec::new();
            let mut seq: u64 = 0;
            let mut total: u64 = 0;

            let upload = |client: &mut WeTypeClient,
                              pkts: &[Vec<u8>],
                              is_end: bool,
                              seq: &mut u64,
                              total: &mut u64|
             -> Result<(), AsrError> {
                *seq += 1;
                let framed = frame_opus_packets(*seq, pkts);
                *total += framed.len() as u64;
                let pkt = build_voice_packet(&voice_id, Some(&framed), *seq, *total, is_end);
                let (text, polished) = client.voice(&pkt)?;
                let mut guard = st.lock().unwrap();
                if !text.is_empty() {
                    guard.text = text;
                }
                if !polished.is_empty() {
                    guard.polished = polished;
                }
                Ok(())
            };

            while !st_flag.load(Ordering::Relaxed) {
                let released = {
                    let mut guard = st.lock().unwrap();
                    if !guard.audio.is_empty() {
                        pending.append(&mut guard.audio);
                    }
                    guard.released
                };

                while pending.len() >= FRAME_BYTES {
                    let frame: Vec<u8> = pending.drain(..FRAME_BYTES).collect();
                    match encoder.encode(&frame) {
                        Ok(enc) => packets.push(enc),
                        Err(e) => {
                            st.lock().unwrap().error = Some(format!("wetype opus error: {e}"));
                            st_flag.store(true, Ordering::Relaxed);
                            break;
                        }
                    }
                }

                while packets.len() >= PACKETS_PER_REQUEST && !st_flag.load(Ordering::Relaxed) {
                    let batch: Vec<Vec<u8>> = packets.drain(..PACKETS_PER_REQUEST).collect();
                    if let Err(e) = upload(&mut client, &batch, false, &mut seq, &mut total) {
                        st.lock().unwrap().error = Some(e.to_string());
                        st_flag.store(true, Ordering::Relaxed);
                        break;
                    }
                }

                if released {
                    break;
                }
                if !st_flag.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(10));
                }
            }

            if !st_flag.load(Ordering::Relaxed) {
                {
                    let mut guard = st.lock().unwrap();
                    if !guard.audio.is_empty() {
                        pending.append(&mut guard.audio);
                    }
                }
                while pending.len() >= FRAME_BYTES {
                    let frame: Vec<u8> = pending.drain(..FRAME_BYTES).collect();
                    if let Ok(enc) = encoder.encode(&frame) {
                        packets.push(enc);
                    }
                }
                while packets.len() >= PACKETS_PER_REQUEST {
                    let batch: Vec<Vec<u8>> = packets.drain(..PACKETS_PER_REQUEST).collect();
                    if upload(&mut client, &batch, false, &mut seq, &mut total).is_err() {
                        break;
                    }
                }
                let _ = upload(&mut client, &packets, true, &mut seq, &mut total);

                for _ in 0..8 {
                    if st_flag.load(Ordering::Relaxed) || !st.lock().unwrap().polished.is_empty() {
                        break;
                    }
                    let deadline = Instant::now() + Duration::from_millis(250);
                    while Instant::now() < deadline && !st_flag.load(Ordering::Relaxed) {
                        thread::sleep(Duration::from_millis(20));
                    }
                    if st_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    let pkt = build_voice_packet(&voice_id, None, 0, total, true);
                    match client.voice(&pkt) {
                        Ok((text, polished)) => {
                            let mut guard = st.lock().unwrap();
                            if !text.is_empty() {
                                guard.text = text;
                            }
                            if !polished.is_empty() {
                                guard.polished = polished;
                            }
                        }
                        Err(_) => break,
                    }
                }
            }

            client.close();
            st_flag.store(true, Ordering::Relaxed);
        });

        Self {
            state,
            stop,
            worker: Some(worker),
        }
    }
}

impl AsrSession for WeChatSession {
    fn push_pcm(&mut self, pcm_bytes: &[u8]) -> Result<(), AsrError> {
        if self.stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut guard = self.state.lock().unwrap();
        guard.audio.extend_from_slice(pcm_bytes);
        if guard.audio.len() > MAX_PENDING_BYTES {
            let drop_n = guard.audio.len() - MAX_PENDING_BYTES;
            guard.audio.drain(..drop_n);
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<String, AsrError> {
        self.state.lock().unwrap().released = true;
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        let guard = self.state.lock().unwrap();
        let chosen = if !guard.polished.trim().is_empty() {
            &guard.polished
        } else {
            &guard.text
        };
        if !chosen.trim().is_empty() {
            Ok(chosen.clone())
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
        let guard = self.state.lock().ok()?;
        crate::non_empty_trimmed(&guard.polished)
            .or_else(|| crate::non_empty_trimmed(&guard.text))
    }
}

impl Drop for WeChatSession {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes256_ecb_and_md5_roundtrip() {
        let ct = aes256_ecb_encrypt(BOOT_KEY, b"wetype-voice-test");
        let pt = aes256_ecb_decrypt(BOOT_KEY, &ct).unwrap();
        assert_eq!(pt, b"wetype-voice-test");
        assert_eq!(md5_upper(b"abc"), "900150983CD24FB0D6963F7D28E17F72");
    }

    #[test]
    fn seal_and_open_body_roundtrip() {
        let raw = b"\x08\x01\x12\x0cwetype-hello";
        let sealed = seal_body(BOOT_KEY, raw);
        let opened = open_body(BOOT_KEY, &sealed).unwrap();
        assert_eq!(opened, raw);
    }

    #[test]
    fn secp128r1_matches_python_golden_vector_and_commutativity() {
        let (x7, y7) = point_mul(7, SECP128R1_G).unwrap();
        let pub7 = format!("04{x7:032X}{y7:032X}");
        assert_eq!(
            pub7,
            "0470416BB15D70A474DE75BD2340D215F2E4361E1EEFB356C57CEE5C841A4687BE"
        );
        assert_eq!(
            ecdh_shared_x(13, &pub7).unwrap(),
            "59B3CCEA531C66268325309BD0317ED7"
        );
        assert!(point_mul(SECP128R1_N, SECP128R1_G).is_none());

        let (k1, p1) = ecdh_keypair();
        let (k2, p2) = ecdh_keypair();
        assert_eq!(ecdh_shared_x(k1, &p2).unwrap(), ecdh_shared_x(k2, &p1).unwrap());
    }

    #[test]
    fn frames_opus_packets_and_builds_voice_protobuf() {
        let first = frame_opus_packets(1, &[vec![0xaa, 0xbb, 0xcc]]);
        assert!(first.starts_with(b"#!OPUS_RAW_V1\x02\x01\x00"));
        assert_eq!(&first[first.len() - 5..], &[3, 0, 0xaa, 0xbb, 0xcc]);

        let next = frame_opus_packets(2, &[vec![1, 2]]);
        assert_eq!(next, vec![2, 0, 1, 2]);

        let pkt = build_voice_packet("vid123", Some(&next), 2, 10, true);
        let fields = pb_parse(&pkt).unwrap();
        assert_eq!(pb_string(&fields, 2), "vid123");
        assert_eq!(pb_bytes(&fields, 4), Some(next.as_slice()));
        assert_eq!(pb_varint(&fields, 5), Some(5));
        assert_eq!(pb_varint(&fields, 6), Some(1));
        assert_eq!(pb_varint(&fields, 7), Some(2));
        assert_eq!(pb_varint(&fields, 11), Some(10));
    }
}
