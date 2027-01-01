use crate::proto::{pkcs7_pad, pkcs7_unpad, ProtoError};
use aes::cipher::{generic_array::GenericArray, BlockDecrypt, BlockEncrypt, KeyInit};
use aes::Aes256;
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
}
