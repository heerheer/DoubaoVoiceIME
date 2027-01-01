pub mod baidu;
pub mod doubao;
pub mod doubao_local;
pub mod identity;
pub mod ifly;
pub mod opus;
pub mod proto;
pub mod qwen;
#[cfg(windows)]
mod runtime_dlls;
pub mod smart;
pub mod snappy;
pub mod wetype;

pub use proto::{
    encode_uvarint, pb_bytes, pb_parse, pb_string, pb_varint, pkcs7_pad, pkcs7_unpad, read_varint,
    PBuf, PbField, PbValue, ProtoError,
};
pub use smart::{
    parse_smart_response, SmartOutcome, SmartRequest, SmartResponse, SCENE_TEXT_ORGANIZATION,
    SMART_ORGANIZE_URL,
};
pub use snappy::{snappy_compress, snappy_decompress, SnappyError};

use doubao_voice_core::AsrEngineKind;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsrEvent {
    Partial(String),
    Final(String),
    Error(String),
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsrError {
    NotImplemented(AsrEngineKind),
    Protocol(String),
    Network(String),
    EmptyResult,
}

impl fmt::Display for AsrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AsrError::NotImplemented(kind) => write!(f, "engine not implemented yet: {kind}"),
            AsrError::Protocol(msg) => write!(f, "protocol error: {msg}"),
            AsrError::Network(msg) => write!(f, "network error: {msg}"),
            AsrError::EmptyResult => write!(f, "empty recognition result"),
        }
    }
}

impl std::error::Error for AsrError {}

/// Active streaming ASR recognition session.
pub trait AsrSession: Send {
    fn push_pcm(&mut self, pcm_bytes: &[u8]) -> Result<(), AsrError>;
    fn finish(&mut self) -> Result<String, AsrError>;
    fn cancel(&mut self);
    fn interim_text(&self) -> Option<String> {
        None
    }
}

/// Factory interface implemented by all local and cloud ASR engines.
pub trait AsrEngine: Send + Sync {
    fn kind(&self) -> AsrEngineKind;
    fn start_session(&self) -> Result<Box<dyn AsrSession>, AsrError>;
}

/// Creates an ASR engine instance for the requested kind.
pub fn create_engine(kind: AsrEngineKind) -> Result<Box<dyn AsrEngine>, AsrError> {
    match kind {
        AsrEngineKind::Ifly => Ok(Box::new(ifly::IflyEngine::new())),
        AsrEngineKind::Qwen => Ok(Box::new(qwen::QwenEngine::new())),
        AsrEngineKind::DoubaoApi => Ok(Box::new(doubao::DoubaoApiEngine::new())),
        AsrEngineKind::Baidu => Ok(Box::new(baidu::BaiduEngine::new())),
        AsrEngineKind::Wetype => Ok(Box::new(wetype::WeChatEngine::new())),
        AsrEngineKind::Doubao => Ok(Box::new(doubao_local::DoubaoLocalEngine::new())),
    }
}

/// Returns a trimmed, owned copy when `s` contains non-whitespace characters.
pub(crate) fn non_empty_trimmed(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// RFC 3986 percent-encoding keeping unreserved characters (`-._~`).
pub(crate) fn percent_encode_unreserved(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push_str(&format!("{b:02X}"));
        }
    }
    out
}
