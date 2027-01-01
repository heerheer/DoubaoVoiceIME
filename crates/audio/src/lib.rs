pub mod buffer;
pub mod capture;
pub mod meter;
pub mod wav;

pub use buffer::PreRollBuffer;
pub use capture::pcm_convert_to_16k_mono_i16_le;
#[cfg(feature = "capture")]
pub use capture::{list_input_devices, CaptureError, MicCapture};
pub use meter::{compute_peak_i16_le, PeakMeter};
pub use wav::{WavError, WavPcm16};

use std::sync::Arc;

/// Target ASR capture format: 16 kHz, mono, signed 16-bit little-endian PCM.
pub const SAMPLE_RATE: u32 = 16_000;
pub const CHANNELS: u16 = 1;
pub const SAMPLE_BYTES: usize = 2;
/// 40 ms chunk size (640 samples * 2 bytes), matching `wav_pusher` in `app/voice_ime.py`.
pub const FRAME_BYTES_40MS: usize = 1_280;
/// 150 ms pre-roll ring buffer capacity, matching `Mic.pre` in `app/voice_ime.py`.
pub const PRE_ROLL_BYTES: usize = 4_800;

/// Consumer of raw 16 kHz mono 16-bit LE PCM audio chunks.
pub trait AudioSink: Send + Sync {
    fn push(&self, pcm_bytes: &[u8]);
}

/// Broadcasts PCM chunks to multiple sinks (used by multi-engine comparison testing).
#[derive(Default)]
pub struct AudioFanout {
    sinks: Vec<Arc<dyn AudioSink>>,
}

impl AudioFanout {
    pub fn new(sinks: Vec<Arc<dyn AudioSink>>) -> Self {
        Self { sinks }
    }

    pub fn push(&self, pcm_bytes: &[u8]) {
        for sink in &self.sinks {
            sink.push(pcm_bytes);
        }
    }

    pub fn len(&self) -> usize {
        self.sinks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sinks.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct VecSink(Mutex<Vec<u8>>);

    impl AudioSink for VecSink {
        fn push(&self, pcm_bytes: &[u8]) {
            self.0.lock().unwrap().extend_from_slice(pcm_bytes);
        }
    }

    #[test]
    fn fanout_delivers_to_all_sinks() {
        let a = Arc::new(VecSink(Mutex::new(Vec::new())));
        let b = Arc::new(VecSink(Mutex::new(Vec::new())));
        let fanout = AudioFanout::new(vec![a.clone(), b.clone()]);
        fanout.push(&[1, 2, 3, 4]);
        assert_eq!(*a.0.lock().unwrap(), vec![1, 2, 3, 4]);
        assert_eq!(*b.0.lock().unwrap(), vec![1, 2, 3, 4]);
    }
}
