use crate::{CHANNELS, FRAME_BYTES_40MS, SAMPLE_BYTES, SAMPLE_RATE};
use std::fmt;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WavError {
    Io(String),
    InvalidHeader,
    UnsupportedFormat {
        channels: u16,
        sample_rate: u32,
        bits_per_sample: u16,
    },
    MissingDataChunk,
}

impl fmt::Display for WavError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WavError::Io(e) => write!(f, "wav io error: {e}"),
            WavError::InvalidHeader => write!(f, "invalid RIFF/WAVE header"),
            WavError::UnsupportedFormat {
                channels,
                sample_rate,
                bits_per_sample,
            } => write!(
                f,
                "wav must be 16kHz mono 16-bit PCM (got {sample_rate}Hz, {channels}ch, {bits_per_sample}bit)"
            ),
            WavError::MissingDataChunk => write!(f, "wav missing data chunk"),
        }
    }
}

impl std::error::Error for WavError {}

#[derive(Debug, Clone)]
pub struct WavPcm16 {
    pcm: Vec<u8>,
}

impl WavPcm16 {
    pub fn from_file(path: &Path) -> Result<Self, WavError> {
        let bytes = fs::read(path).map_err(|e| WavError::Io(e.to_string()))?;
        Self::from_bytes(&bytes)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, WavError> {
        if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
            return Err(WavError::InvalidHeader);
        }
        let mut offset = 12;
        let mut format_ok = false;
        let mut data: Option<Vec<u8>> = None;

        while offset + 8 <= bytes.len() {
            let id = &bytes[offset..offset + 4];
            let size = u32::from_le_bytes([
                bytes[offset + 4],
                bytes[offset + 5],
                bytes[offset + 6],
                bytes[offset + 7],
            ]) as usize;
            let start = offset + 8;
            let end = start.saturating_add(size).min(bytes.len());

            if id == b"fmt " && end - start >= 16 {
                let audio_format = u16::from_le_bytes([bytes[start], bytes[start + 1]]);
                let channels = u16::from_le_bytes([bytes[start + 2], bytes[start + 3]]);
                let sample_rate = u32::from_le_bytes([
                    bytes[start + 4],
                    bytes[start + 5],
                    bytes[start + 6],
                    bytes[start + 7],
                ]);
                let bits_per_sample = u16::from_le_bytes([bytes[start + 14], bytes[start + 15]]);
                if audio_format != 1
                    || channels != CHANNELS
                    || sample_rate != SAMPLE_RATE
                    || bits_per_sample != (SAMPLE_BYTES as u16) * 8
                {
                    return Err(WavError::UnsupportedFormat {
                        channels,
                        sample_rate,
                        bits_per_sample,
                    });
                }
                format_ok = true;
            } else if id == b"data" {
                data = Some(bytes[start..end].to_vec());
            }

            offset = start.saturating_add(size + (size & 1));
        }

        if !format_ok {
            return Err(WavError::InvalidHeader);
        }
        let Some(pcm) = data else {
            return Err(WavError::MissingDataChunk);
        };
        Ok(Self { pcm })
    }

    pub fn pcm_bytes(&self) -> &[u8] {
        &self.pcm
    }

    pub fn frames_40ms(&self) -> impl Iterator<Item = &[u8]> {
        self.pcm.chunks(FRAME_BYTES_40MS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_wav(sample_rate: u32, channels: u16, bits: u16, pcm: &[u8]) -> Vec<u8> {
        let byte_rate = sample_rate * channels as u32 * (bits as u32 / 8);
        let block_align = channels * (bits / 8);
        let total_size = 36 + pcm.len() as u32;
        let mut out = Vec::with_capacity(44 + pcm.len());
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&total_size.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
        out.extend_from_slice(pcm);
        out
    }

    #[test]
    fn parses_valid_16k_mono_wav_into_40ms_chunks() {
        let pcm = vec![0u8; FRAME_BYTES_40MS * 2 + 100];
        let wav = WavPcm16::from_bytes(&build_wav(16_000, 1, 16, &pcm)).unwrap();
        let chunks: Vec<&[u8]> = wav.frames_40ms().collect();
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0].len(), FRAME_BYTES_40MS);
        assert_eq!(chunks[1].len(), FRAME_BYTES_40MS);
        assert_eq!(chunks[2].len(), 100);
    }

    #[test]
    fn rejects_wrong_sample_rate() {
        let wav = build_wav(44_100, 1, 16, &[0u8; 4]);
        let err = WavPcm16::from_bytes(&wav).unwrap_err();
        assert_eq!(
            err,
            WavError::UnsupportedFormat {
                channels: 1,
                sample_rate: 44_100,
                bits_per_sample: 16,
            }
        );
    }
}
