use crate::percent_encode_unreserved;
use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use hmac::{Hmac, Mac};
use sha1::Sha1;

pub const VE: &str = "1.2.35.46";
pub const ORIGIN: &str = "https://www.qianwen.com";
pub const HMAC_KEY: &[u8] = b"2d473b000fdb53e617446f805d4eaaacbb324bd16ee9f6d8237abd0ab79c5e48";
pub const AES_KEY: &[u8; 16] = b"a0a6237b2b735a54";
pub const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15 TONGYI_DESKTOP/0.1.0 QuarkPC/ime_voice";
pub const CHUNK_BYTES: usize = 3_840;
pub const LEAD_BYTES: usize = 6_400;

type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
