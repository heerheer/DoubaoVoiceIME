use crate::AsrError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpusApplication {
    Voip = 2048,
    Audio = 2049,
}

/// Placeholder wrapper around `libopus` (`app/opus.dll` on Windows).
///
/// The raw PCM engines (`ifly`, `qwen`) work everywhere without Opus;
/// the Opus-based engines (`doubao_api`, `baidu`, `wetype`) call into this
/// wrapper so the Windows `opus.dll` FFI backend can drop in behind a single seam.
pub struct OpusEncoder {
    pub bitrate: u32,
    pub frame_ms: u32,
    pub application: OpusApplication,
}

impl OpusEncoder {
    pub fn new(bitrate: u32, frame_ms: u32, application: OpusApplication) -> Result<Self, AsrError> {
        #[cfg(not(windows))]
        {
            let _ = (bitrate, frame_ms, application);
            Err(AsrError::Protocol(
                "opus encoder requires app/opus.dll on Windows".to_string(),
            ))
        }
        #[cfg(windows)]
        {
            Err(AsrError::Protocol(
                "opus.dll FFI backend not yet linked in Rust build".to_string(),
            ))
        }
    }

    pub fn encode_frame(&mut self, _pcm_16k_mono: &[u8]) -> Result<Vec<u8>, AsrError> {
        Err(AsrError::Protocol(
            "opus encoder not initialized".to_string(),
        ))
    }
}
