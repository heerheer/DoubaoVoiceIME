use crate::opus::{OpusApplication, OpusEncoder};
use crate::proto::{pkcs7_pad, pkcs7_unpad, ProtoError};
use crate::snappy::{snappy_compress, snappy_decompress};
use crate::{AsrEngine, AsrError, AsrSession};
use aes::cipher::{generic_array::GenericArray, BlockDecrypt, BlockEncrypt, KeyInit};
use aes::Aes256;
use doubao_voice_core::AsrEngineKind;
use md5::{Digest, Md5};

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

pub fn md5_upper(data: &[u8]) -> String {
    hex::encode_upper(Md5::digest(data))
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
        // WeType requires 16 kbps / complexity 9 VOIP Opus frames encoded via `app/opus.dll`.
        let _encoder = OpusEncoder::new(16_000, 9, OpusApplication::Voip, None)?;
        Err(AsrError::NotImplemented(AsrEngineKind::Wetype))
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
}
