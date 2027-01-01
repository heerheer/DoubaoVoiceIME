use std::sync::atomic::{AtomicU32, Ordering};

/// Lock-free peak level meter storing `f32` in `[0.0, 1.0]` as raw bits.
pub struct PeakMeter {
    bits: AtomicU32,
}

impl Default for PeakMeter {
    fn default() -> Self {
        Self::new()
    }
}

impl PeakMeter {
    pub const fn new() -> Self {
        Self {
            bits: AtomicU32::new(0),
        }
    }

    pub fn update_pcm_i16_le(&self, pcm_bytes: &[u8], stride: usize) {
        self.set(compute_peak_i16_le(pcm_bytes, stride));
    }

    pub fn set(&self, level: f32) {
        self.bits
            .store(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.bits.load(Ordering::Relaxed))
    }

    pub fn reset(&self) {
        self.bits.store(0, Ordering::Relaxed);
    }
}

pub fn compute_peak_i16_le(pcm_bytes: &[u8], stride: usize) -> f32 {
    let step = stride.max(1);
    let mut peak: i32 = 0;
    for chunk in pcm_bytes.chunks_exact(2).step_by(step) {
        let sample = i16::from_le_bytes([chunk[0], chunk[1]]) as i32;
        let abs = sample.abs();
        if abs > peak {
            peak = abs;
        }
    }
    (peak as f32 / 32_768.0).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_full_scale_negative_sample() {
        let bytes = i16::MIN.to_le_bytes();
        let meter = PeakMeter::new();
        meter.update_pcm_i16_le(&bytes, 1);
        assert!((meter.get() - 1.0).abs() < f32::EPSILON);
        meter.reset();
        assert_eq!(meter.get(), 0.0);
    }

    #[test]
    fn stride_samples_expected_positions() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0i16.to_le_bytes());
        bytes.extend_from_slice(&16384i16.to_le_bytes());
        bytes.extend_from_slice(&8192i16.to_le_bytes());
        let peak = compute_peak_i16_le(&bytes, 2);
        assert!((peak - 0.25).abs() < 1e-6);
    }
}
