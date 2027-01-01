use crate::AsrError;

pub const OPUS_APPLICATION_VOIP: i32 = 2048;
pub const OPUS_APPLICATION_AUDIO: i32 = 2049;
pub const OPUS_SET_BITRATE: i32 = 4002;
pub const OPUS_SET_COMPLEXITY: i32 = 4010;
pub const OPUS_SET_VBR: i32 = 4006;
pub const OPUS_GET_FINAL_RANGE: i32 = 4036;
pub const OPUS_SAMPLE_RATE: i32 = 16_000;
pub const OPUS_CHANNELS: i32 = 1;
#[cfg(windows)]
const OPUS_MAX_PACKET: usize = 4_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpusApplication {
    Voip = OPUS_APPLICATION_VOIP as isize,
    Audio = OPUS_APPLICATION_AUDIO as isize,
}

/// Formats a Baidu Opus packet as `>II` (`len`, `final_range`) followed by encoded bytes.
pub fn format_baidu_opus_packet(encoded: &[u8], final_range: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + encoded.len());
    out.extend_from_slice(&(encoded.len() as u32).to_be_bytes());
    out.extend_from_slice(&final_range.to_be_bytes());
    out.extend_from_slice(encoded);
    out
}

#[cfg(windows)]
mod imp {
    use super::*;
    use libloading::{Library, Symbol};
    use std::ffi::{c_int, c_void};
    use std::path::PathBuf;

    type FnCreate = unsafe extern "C" fn(c_int, c_int, c_int, *mut c_int) -> *mut c_void;
    type FnEncode = unsafe extern "C" fn(*mut c_void, *const i16, c_int, *mut u8, c_int) -> c_int;
    type FnCtlSet = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;
    type FnCtlGetU32 = unsafe extern "C" fn(*mut c_void, c_int, *mut u32) -> c_int;
    type FnDestroy = unsafe extern "C" fn(*mut c_void);

    fn find_opus_dll() -> Option<PathBuf> {
        let mut candidates = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join("opus.dll"));
            }
        }
        candidates.push(PathBuf::from("opus.dll"));
        candidates.push(PathBuf::from("assets/opus.dll"));
        candidates.push(PathBuf::from("../assets/opus.dll"));
        candidates.push(PathBuf::from("../../assets/opus.dll"));
        candidates.into_iter().find(|p| p.is_file())
    }

    pub struct OpusEncoder {
        lib: Library,
        enc: *mut c_void,
        buf: Vec<u8>,
    }

    unsafe impl Send for OpusEncoder {}

    impl OpusEncoder {
        pub fn new(
            bitrate: i32,
            complexity: i32,
            application: OpusApplication,
            vbr: Option<i32>,
        ) -> Result<Self, AsrError> {
            let path = match find_opus_dll() {
                Some(p) => p,
                None => crate::runtime_dlls::ensure_opus_dll().map_err(|e| {
                    AsrError::Protocol(format!("missing opus.dll and extraction failed: {e}"))
                })?,
            };
            let lib = unsafe { Library::new(&path) }
                .map_err(|e| AsrError::Protocol(format!("failed to load opus.dll: {e}")))?;

            let mut err: c_int = 0;
            let enc = unsafe {
                let create: Symbol<FnCreate> = lib
                    .get(b"opus_encoder_create\0")
                    .map_err(|e| AsrError::Protocol(format!("missing opus_encoder_create: {e}")))?;
                create(OPUS_SAMPLE_RATE, OPUS_CHANNELS, application as c_int, &mut err)
            };
            if enc.is_null() || err != 0 {
                return Err(AsrError::Protocol(format!(
                    "opus_encoder_create failed with code {err}"
                )));
            }

            unsafe {
                let ctl: Symbol<FnCtlSet> = lib
                    .get(b"opus_encoder_ctl\0")
                    .map_err(|e| AsrError::Protocol(format!("missing opus_encoder_ctl: {e}")))?;
                ctl(enc, OPUS_SET_BITRATE, bitrate);
                ctl(enc, OPUS_SET_COMPLEXITY, complexity);
                if let Some(v) = vbr {
                    ctl(enc, OPUS_SET_VBR, v);
                }
            }

            Ok(Self {
                lib,
                enc,
                buf: vec![0u8; OPUS_MAX_PACKET],
            })
        }

        pub fn encode(&mut self, pcm_16k_mono: &[u8]) -> Result<Vec<u8>, AsrError> {
            let samples = pcm_16k_mono.len() / 2;
            let pcm_i16: Vec<i16> = pcm_16k_mono
                .chunks_exact(2)
                .map(|c| i16::from_le_bytes([c[0], c[1]]))
                .collect();
            let written = unsafe {
                let encode: Symbol<FnEncode> = self
                    .lib
                    .get(b"opus_encode\0")
                    .map_err(|e| AsrError::Protocol(format!("missing opus_encode: {e}")))?;
                encode(
                    self.enc,
                    pcm_i16.as_ptr(),
                    samples as c_int,
                    self.buf.as_mut_ptr(),
                    self.buf.len() as c_int,
                )
            };
            if written <= 0 {
                return Err(AsrError::Protocol(format!("opus_encode failed: {written}")));
            }
            Ok(self.buf[..written as usize].to_vec())
        }

        pub fn encode_baidu(&mut self, pcm_16k_mono: &[u8]) -> Result<Vec<u8>, AsrError> {
            let encoded = self.encode(pcm_16k_mono)?;
            let mut rng: u32 = 0;
            unsafe {
                let ctl: Symbol<FnCtlGetU32> = self
                    .lib
                    .get(b"opus_encoder_ctl\0")
                    .map_err(|e| AsrError::Protocol(format!("missing opus_encoder_ctl: {e}")))?;
                ctl(self.enc, OPUS_GET_FINAL_RANGE, &mut rng);
            }
            Ok(format_baidu_opus_packet(&encoded, rng))
        }
    }

    impl Drop for OpusEncoder {
        fn drop(&mut self) {
            if !self.enc.is_null() {
                unsafe {
                    if let Ok(destroy) = self.lib.get::<FnDestroy>(b"opus_encoder_destroy\0") {
                        destroy(self.enc);
                    }
                }
                self.enc = std::ptr::null_mut();
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub struct OpusEncoder;

    impl OpusEncoder {
        pub fn new(
            _bitrate: i32,
            _complexity: i32,
            _application: OpusApplication,
            _vbr: Option<i32>,
        ) -> Result<Self, AsrError> {
            Err(AsrError::Protocol(
                "opus encoder requires assets/opus.dll on Windows".to_string(),
            ))
        }

        pub fn encode(&mut self, _pcm_16k_mono: &[u8]) -> Result<Vec<u8>, AsrError> {
            Err(AsrError::Protocol(
                "opus encoder requires assets/opus.dll on Windows".to_string(),
            ))
        }

        pub fn encode_baidu(&mut self, _pcm_16k_mono: &[u8]) -> Result<Vec<u8>, AsrError> {
            Err(AsrError::Protocol(
                "opus encoder requires assets/opus.dll on Windows".to_string(),
            ))
        }
    }
}

pub use imp::OpusEncoder;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_baidu_opus_packet_big_endian() {
        let pkt = format_baidu_opus_packet(&[0xaa, 0xbb, 0xcc], 0x1234_5678);
        assert_eq!(
            pkt,
            vec![0, 0, 0, 3, 0x12, 0x34, 0x56, 0x78, 0xaa, 0xbb, 0xcc]
        );
    }
}
