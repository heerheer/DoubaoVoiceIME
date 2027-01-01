use doubao_voice_core::{APP_NAME, APP_RELEASE};
use std::fs;
use std::path::{Path, PathBuf};

const OPUS_DLL: &[u8] = include_bytes!("../../../assets/opus.dll");
const AUDIOEFFECT_DLL: &[u8] = include_bytes!("../../../assets/dll/audioeffect-mt.dll");
const SSCRONET_DLL: &[u8] = include_bytes!("../../../assets/dll/sscronet.dll");

fn cache_root() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let tag = format!(
        "{APP_RELEASE}-{}-{}-{}",
        OPUS_DLL.len(),
        AUDIOEFFECT_DLL.len(),
        SSCRONET_DLL.len()
    );
    base.join(APP_NAME).join("runtime").join(tag)
}

fn ensure_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Ok(meta) = fs::metadata(path) {
        if meta.is_file() && meta.len() == bytes.len() as u64 {
            return Ok(());
        }
    }
    let Some(parent) = path.parent() else {
        return Err(format!("invalid runtime path: {}", path.display()));
    };
    fs::create_dir_all(parent)
        .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;

    let tmp_name = format!(
        "{}.tmp.{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("dll"),
        std::process::id()
    );
    let tmp_path = parent.join(tmp_name);
    fs::write(&tmp_path, bytes)
        .map_err(|e| format!("failed to write {}: {e}", tmp_path.display()))?;

    match fs::rename(&tmp_path, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            if fs::metadata(path)
                .map(|m| m.is_file() && m.len() == bytes.len() as u64)
                .unwrap_or(false)
            {
                Ok(())
            } else {
                Err(format!("failed to install {}: {err}", path.display()))
            }
        }
    }
}

/// Ensures the embedded `opus.dll` is extracted to the local runtime cache and returns its path.
pub(crate) fn ensure_opus_dll() -> Result<PathBuf, String> {
    let path = cache_root().join("opus.dll");
    ensure_file(&path, OPUS_DLL)?;
    Ok(path)
}

/// Ensures the embedded Doubao local SDK DLLs are extracted to the local runtime cache and returns their directory.
pub(crate) fn ensure_doubao_dll_dir() -> Result<PathBuf, String> {
    let dir = cache_root().join("dll");
    ensure_file(&dir.join("audioeffect-mt.dll"), AUDIOEFFECT_DLL)?;
    ensure_file(&dir.join("sscronet.dll"), SSCRONET_DLL)?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_embedded_runtime_dlls_with_exact_sizes() {
        let opus_path = ensure_opus_dll().expect("extract opus.dll");
        assert_eq!(fs::metadata(&opus_path).unwrap().len(), OPUS_DLL.len() as u64);

        let dll_dir = ensure_doubao_dll_dir().expect("extract doubao dlls");
        assert_eq!(
            fs::metadata(dll_dir.join("audioeffect-mt.dll")).unwrap().len(),
            AUDIOEFFECT_DLL.len() as u64
        );
        assert_eq!(
            fs::metadata(dll_dir.join("sscronet.dll")).unwrap().len(),
            SSCRONET_DLL.len() as u64
        );
    }
}
