use flate2::{write::DeflateEncoder, Compression};
use serde_json::json;
use std::io::Write;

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

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::DeflateDecoder;
    use std::io::Read;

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
        let crc = u32::from_le_bytes(payload[payload.len() - 8..payload.len() - 4].try_into().unwrap());
        let raw_len = u32::from_le_bytes(payload[payload.len() - 4..].try_into().unwrap()) as usize;

        let mut raw = Vec::new();
        DeflateDecoder::new(deflated).read_to_end(&mut raw).unwrap();
        assert_eq!(raw.len(), raw_len);
        assert_eq!(crc32fast::hash(&raw), crc);
        let json_str = String::from_utf8(raw).unwrap();
        assert!(json_str.contains("\"cuid\":\"CUID|ABC\""));
    }
}
