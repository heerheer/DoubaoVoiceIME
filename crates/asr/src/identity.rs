use serde::{de::DeserializeOwned, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// Returns the directory used to persist engine device identity files.
///
/// Mirrors frozen Windows behavior in `app/api_common.py`: prefers the
/// executable directory when `config.json` or `opus.dll` resides alongside the
/// binary, and otherwise falls back to the current working directory.
pub fn data_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if dir.join("config.json").exists() || dir.join("opus.dll").exists() {
                return dir.to_path_buf();
            }
        }
    }
    PathBuf::from(".")
}

pub fn load_data_at<T: DeserializeOwned>(dir: &Path, name: &str) -> Option<T> {
    let raw = fs::read_to_string(dir.join(name)).ok()?;
    serde_json::from_str::<T>(&raw).ok()
}

pub fn load_data<T: DeserializeOwned>(name: &str) -> Option<T> {
    load_data_at(&data_dir(), name)
}

pub fn save_data_at<T: Serialize>(dir: &Path, name: &str, value: &T) -> io::Result<()> {
    let json = serde_json::to_string(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    fs::write(dir.join(name), json)
}

pub fn save_data<T: Serialize>(name: &str, value: &T) -> io::Result<()> {
    save_data_at(&data_dir(), name, value)
}

pub fn remove_data_at(dir: &Path, name: &str) {
    let _ = fs::remove_file(dir.join(name));
}

pub fn remove_data(name: &str) {
    remove_data_at(&data_dir(), name);
}

/// Generates `len` random ASCII lowercase letters (`a..=z`) using UUID v4 entropy.
pub fn rand_lower(len: usize) -> String {
    let mut out = String::with_capacity(len);
    while out.len() < len {
        for &b in Uuid::new_v4().as_bytes() {
            if out.len() == len {
                break;
            }
            out.push((b'a' + (b % 26)) as char);
        }
    }
    out
}

/// Current UNIX epoch timestamp in milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct Sample {
        id: String,
    }

    #[test]
    fn saves_loads_and_removes_json_data() {
        let dir = std::env::temp_dir().join(format!(
            "doubao_voice_identity_test_{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let sample = Sample {
            id: "dev-123".to_string(),
        };
        save_data_at(&dir, "test.json", &sample).unwrap();
        let loaded: Sample = load_data_at(&dir, "test.json").unwrap();
        assert_eq!(loaded, sample);

        remove_data_at(&dir, "test.json");
        assert!(load_data_at::<Sample>(&dir, "test.json").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rand_lower_produces_exact_length_ascii_lowercase() {
        let s = rand_lower(16);
        assert_eq!(s.len(), 16);
        assert!(s.bytes().all(|b| b.is_ascii_lowercase()));
        assert_eq!(rand_lower(0), "");
        assert_eq!(rand_lower(35).len(), 35);
    }
}
