use crate::SAMPLE_RATE;

/// Converts interleaved normalized `f32` PCM (`[-1.0, 1.0]`) of any sample rate
/// and channel count into 16 kHz mono signed 16-bit little-endian PCM bytes.
pub fn pcm_convert_to_16k_mono_i16_le(
    samples: &[f32],
    src_rate: u32,
    src_channels: usize,
) -> Vec<u8> {
    if samples.is_empty() || src_rate == 0 || src_channels == 0 {
        return Vec::new();
    }
    let frames = samples.len() / src_channels;
    if frames == 0 {
        return Vec::new();
    }

    let mono: Vec<f32> = samples
        .chunks_exact(src_channels)
        .map(|frame| frame.iter().copied().sum::<f32>() / src_channels as f32)
        .collect();

    if src_rate == SAMPLE_RATE {
        let mut out = Vec::with_capacity(mono.len() * 2);
        for s in mono {
            let v = (s.clamp(-1.0, 1.0) * 32_767.0).round() as i16;
            out.extend_from_slice(&v.to_le_bytes());
        }
        return out;
    }

    let out_len = ((frames as u64 * SAMPLE_RATE as u64) / src_rate as u64).max(1) as usize;
    let ratio = src_rate as f64 / SAMPLE_RATE as f64;
    let mut out = Vec::with_capacity(out_len * 2);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        let s0 = mono[idx.min(mono.len() - 1)];
        let s1 = mono[(idx + 1).min(mono.len() - 1)];
        let interpolated = s0 + (s1 - s0) * frac;
        let v = (interpolated.clamp(-1.0, 1.0) * 32_767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

#[cfg(feature = "capture")]
mod imp {
    use super::pcm_convert_to_16k_mono_i16_le;
    use crate::{AudioSink, PeakMeter, PreRollBuffer, PRE_ROLL_BYTES};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{Device, SampleFormat, Stream, StreamConfig};
    use std::fmt;
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum CaptureError {
        NoInputDevice,
        DeviceNotFound(String),
        ConfigError(String),
        StreamError(String),
    }

    impl fmt::Display for CaptureError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                CaptureError::NoInputDevice => write!(f, "no audio input device available"),
                CaptureError::DeviceNotFound(name) => write!(f, "input device not found: {name}"),
                CaptureError::ConfigError(e) => write!(f, "audio config error: {e}"),
                CaptureError::StreamError(e) => write!(f, "audio stream error: {e}"),
            }
        }
    }

    impl std::error::Error for CaptureError {}

    pub fn list_input_devices() -> Vec<String> {
        let host = cpal::default_host();
        let Ok(devices) = host.input_devices() else {
            return Vec::new();
        };
        devices.filter_map(|d| d.name().ok()).collect()
    }

    fn resolve_device(name: Option<&str>) -> Result<Device, CaptureError> {
        let host = cpal::default_host();
        if let Some(target) = name.filter(|s| !s.is_empty()) {
            let devices = host
                .input_devices()
                .map_err(|e| CaptureError::ConfigError(e.to_string()))?;
            for dev in devices {
                if let Ok(dev_name) = dev.name() {
                    if dev_name == target {
                        return Ok(dev);
                    }
                }
            }
            return Err(CaptureError::DeviceNotFound(target.to_string()));
        }
        host.default_input_device()
            .ok_or(CaptureError::NoInputDevice)
    }

    /// Live `cpal` microphone capture stream with lock-free peak meter and pre-roll ring buffer.
    pub struct MicCapture {
        _stream: Stream,
        pre_roll: Arc<Mutex<PreRollBuffer>>,
        sink: Arc<Mutex<Option<Arc<dyn AudioSink>>>>,
    }

    impl MicCapture {
        pub fn open(device_name: Option<&str>, meter: Arc<PeakMeter>) -> Result<Self, CaptureError> {
            let device = resolve_device(device_name)?;
            let supported = device
                .default_input_config()
                .map_err(|e| CaptureError::ConfigError(e.to_string()))?;
            let config: StreamConfig = supported.clone().into();
            let src_rate = config.sample_rate.0;
            let src_channels = config.channels as usize;

            let pre_roll = Arc::new(Mutex::new(PreRollBuffer::new(PRE_ROLL_BYTES)));
            let sink: Arc<Mutex<Option<Arc<dyn AudioSink>>>> = Arc::new(Mutex::new(None));

            let pre_cb = Arc::clone(&pre_roll);
            let sink_cb = Arc::clone(&sink);
            let meter_cb = Arc::clone(&meter);

            let on_pcm = move |pcm: Vec<u8>| {
                if pcm.is_empty() {
                    return;
                }
                meter_cb.update_pcm_i16_le(&pcm, 2);
                if let Ok(mut rb) = pre_cb.lock() {
                    rb.push(&pcm);
                }
                let active_sink = sink_cb.lock().ok().and_then(|g| g.clone());
                if let Some(s) = active_sink {
                    s.push(&pcm);
                }
            };

            let err_fn = |err| {
                eprintln!("cpal capture error: {err}");
            };

            let stream = match supported.sample_format() {
                SampleFormat::F32 => {
                    let cb = on_pcm.clone();
                    device.build_input_stream(
                        &config,
                        move |data: &[f32], _| {
                            cb(pcm_convert_to_16k_mono_i16_le(data, src_rate, src_channels));
                        },
                        err_fn,
                        None,
                    )
                }
                SampleFormat::I16 => {
                    let cb = on_pcm.clone();
                    device.build_input_stream(
                        &config,
                        move |data: &[i16], _| {
                            let f32s: Vec<f32> =
                                data.iter().map(|&s| s as f32 / 32_768.0).collect();
                            cb(pcm_convert_to_16k_mono_i16_le(&f32s, src_rate, src_channels));
                        },
                        err_fn,
                        None,
                    )
                }
                SampleFormat::U16 => {
                    let cb = on_pcm.clone();
                    device.build_input_stream(
                        &config,
                        move |data: &[u16], _| {
                            let f32s: Vec<f32> = data
                                .iter()
                                .map(|&s| (s as f32 - 32_768.0) / 32_768.0)
                                .collect();
                            cb(pcm_convert_to_16k_mono_i16_le(&f32s, src_rate, src_channels));
                        },
                        err_fn,
                        None,
                    )
                }
                other => {
                    return Err(CaptureError::ConfigError(format!(
                        "unsupported sample format: {other:?}"
                    )));
                }
            }
            .map_err(|e| CaptureError::StreamError(e.to_string()))?;

            stream
                .play()
                .map_err(|e| CaptureError::StreamError(e.to_string()))?;

            Ok(Self {
                _stream: stream,
                pre_roll,
                sink,
            })
        }

        /// Attaches an active ASR sink and immediately flushes the 150 ms pre-roll buffer.
        pub fn attach(&self, target: Arc<dyn AudioSink>) {
            let pre = self
                .pre_roll
                .lock()
                .map(|rb| rb.snapshot())
                .unwrap_or_default();
            if let Ok(mut guard) = self.sink.lock() {
                *guard = Some(Arc::clone(&target));
            }
            if !pre.is_empty() {
                target.push(&pre);
            }
        }

        pub fn detach(&self) {
            if let Ok(mut guard) = self.sink.lock() {
                *guard = None;
            }
        }
    }
}

#[cfg(feature = "capture")]
pub use imp::{list_input_devices, CaptureError, MicCapture};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downsamples_stereo_48k_to_mono_16k_i16_le() {
        // 48 kHz -> 16 kHz is 3:1; 6 stereo frames (12 samples) -> 2 mono 16-bit samples (4 bytes)
        let stereo_48k = [0.5f32, 0.5, 0.5, 0.5, 0.5, 0.5, -0.5, -0.5, -0.5, -0.5, -0.5, -0.5];
        let out = pcm_convert_to_16k_mono_i16_le(&stereo_48k, 48_000, 2);
        assert_eq!(out.len(), 4);
        let s0 = i16::from_le_bytes([out[0], out[1]]);
        let s1 = i16::from_le_bytes([out[2], out[3]]);
        assert!(s0 > 15_000);
        assert!(s1 < -15_000);
    }

    #[test]
    fn passthrough_mono_16k_clamps_full_scale() {
        let out = pcm_convert_to_16k_mono_i16_le(&[1.5, -1.5, 0.0], 16_000, 1);
        assert_eq!(out.len(), 6);
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), i16::MAX);
        assert_eq!(i16::from_le_bytes([out[2], out[3]]), -i16::MAX);
        assert_eq!(i16::from_le_bytes([out[4], out[5]]), 0);
    }
}
