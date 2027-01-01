use crate::proto::{pb_parse, pb_string, pb_varint, PBuf, ProtoError};

pub const WS_URL: &str = "wss://frontier-audio-ime-ws.doubao.com/ocean/api/v1/ws";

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
}
