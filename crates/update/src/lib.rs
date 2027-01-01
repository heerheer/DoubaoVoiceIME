use doubao_voice_core::APP_NAME;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const UPDATE_REPO: &str = "heerheer/DoubaoVoiceIME";
pub const RELEASE_API_URL: &str =
    "https://api.github.com/repos/heerheer/DoubaoVoiceIME/releases/latest";
pub const ALLOWED_DOWNLOAD_PREFIX: &str =
    "https://github.com/heerheer/DoubaoVoiceIME/releases/download/";
pub const ASSET_NAME: &str = "DouNaiTypeless.exe";
pub const SHA256SUMS_NAME: &str = "SHA256SUMS.txt";
pub const APPLY_SCRIPT_NAME: &str = "apply.cmd";
pub const NEW_EXE_NAME: &str = "DouNaiTypeless.exe.new";
const USER_AGENT: &str = "DouNaiTypeless-Updater";
const CHUNK_SIZE: usize = 64 * 1024;
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl SemVer {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        let without_prefix = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        let mut parts = without_prefix.split('.');
        let major = parse_part(parts.next(), raw)?;
        let minor = parse_part(parts.next(), raw)?;
        let patch = parse_part(parts.next(), raw)?;
        if parts.next().is_some() {
            return Err(format!("无效的版本号: {raw}"));
        }
        Ok(Self {
            major,
            minor,
            patch,
        })
    }
}

fn parse_part(part: Option<&str>, raw: &str) -> Result<u64, String> {
    let Some(p) = part else {
        return Err(format!("无效的版本号: {raw}"));
    };
    if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("无效的版本号: {raw}"));
    }
    p.parse::<u64>()
        .map_err(|_| format!("无效的版本号: {raw}"))
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: SemVer,
    pub html_url: String,
    pub body: String,
    pub download_url: String,
    pub size: u64,
    pub sha256: Option<String>,
    pub checksums_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheck {
    UpToDate { current: SemVer },
    Available { current: SemVer, latest: ReleaseInfo },
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

/// Validates that a download URL belongs to this repository's HTTPS release downloads.
pub fn validate_download_url(url: &str) -> Result<(), String> {
    if url.starts_with(ALLOWED_DOWNLOAD_PREFIX) {
        Ok(())
    } else {
        Err(format!("不允许的下载地址: {url}"))
    }
}

fn normalize_sha256(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let hex_part = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
        .unwrap_or(trimmed);
    if hex_part.len() == 64 && hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex_part.to_ascii_lowercase())
    } else {
        None
    }
}

/// Parses a `SHA256SUMS.txt` file and returns the lowercase SHA256 hex digest for `filename`.
pub fn parse_sha256sums(content: &str, filename: &str) -> Option<String> {
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        let clean_name = name.trim_start_matches('*');
        if clean_name == filename {
            if let Some(norm) = normalize_sha256(hash) {
                return Some(norm);
            }
        }
    }
    None
}

/// Parses a GitHub `releases/latest` JSON payload into a validated [`ReleaseInfo`].
pub fn parse_release_json(json: &str) -> Result<ReleaseInfo, String> {
    let rel: GithubRelease =
        serde_json::from_str(json).map_err(|e| format!("解析 Release 信息失败: {e}"))?;
    if rel.draft || rel.prerelease {
        return Err("跳过草稿或预发布版本".to_string());
    }
    let version = SemVer::parse(&rel.tag_name)?;
    let exe_asset = rel
        .assets
        .iter()
        .find(|a| a.name == ASSET_NAME)
        .ok_or_else(|| format!("Release {} 中未找到 {ASSET_NAME}", rel.tag_name))?;

    validate_download_url(&exe_asset.browser_download_url)?;

    let sha256 = exe_asset.digest.as_deref().and_then(normalize_sha256);
    let checksums_url = rel
        .assets
        .iter()
        .find(|a| a.name == SHA256SUMS_NAME)
        .map(|a| a.browser_download_url.clone())
        .filter(|url| validate_download_url(url).is_ok());

    Ok(ReleaseInfo {
        tag_name: rel.tag_name,
        version,
        html_url: rel.html_url,
        body: rel.body.unwrap_or_default(),
        download_url: exe_asset.browser_download_url.clone(),
        size: exe_asset.size,
        sha256,
        checksums_url,
    })
}

/// Returns `%LOCALAPPDATA%\DouNaiTypeless\update` (or a temp fallback).
pub fn update_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join(APP_NAME).join("update")
}

/// Removes leftover `.old` backup and `apply.cmd` files from previous updates.
pub fn cleanup_update_artifacts(exe_path: Option<&Path>) {
    let dir = update_dir();
    let _ = fs::remove_file(dir.join(APPLY_SCRIPT_NAME));
    let _ = fs::remove_file(dir.join(NEW_EXE_NAME));
    if let Some(exe) = exe_path {
        let old = old_exe_path(exe);
        let _ = fs::remove_file(old);
    }
}

pub fn old_exe_path(exe_path: &Path) -> PathBuf {
    let mut s = exe_path.as_os_str().to_os_string();
    s.push(".old");
    PathBuf::from(s)
}

fn build_agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build()
        .new_agent()
}

/// Checks GitHub Releases for a newer stable version than `current_version`.
pub fn check_for_update(current_version: &str) -> Result<UpdateCheck, String> {
    let current = SemVer::parse(current_version)?;
    let agent = build_agent(HTTP_TIMEOUT);
    let mut resp = agent
        .get(RELEASE_API_URL)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("网络请求失败: {e}"))?;

    let status = resp.status().as_u16();
    if status == 403 || status == 429 {
        return Err("GitHub API 请求过于频繁，请稍后再试".to_string());
    }
    if status == 404 {
        return Ok(UpdateCheck::UpToDate { current });
    }
    if !(200..300).contains(&status) {
        return Err(format!("检查更新失败 (HTTP {status})"));
    }

    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("读取响应失败: {e}"))?;
    let latest = parse_release_json(&body)?;
    if latest.version > current {
        Ok(UpdateCheck::Available { current, latest })
    } else {
        Ok(UpdateCheck::UpToDate { current })
    }
}

fn resolve_expected_sha256(agent: &ureq::Agent, info: &ReleaseInfo) -> Result<String, String> {
    if let Some(hash) = &info.sha256 {
        return Ok(hash.clone());
    }
    let Some(url) = &info.checksums_url else {
        return Err("Release 缺少 SHA256 校验信息，已中止安装".to_string());
    };
    validate_download_url(url)?;
    let mut resp = agent
        .get(url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|e| format!("下载校验文件失败: {e}"))?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("下载校验文件失败 (HTTP {status})"));
    }
    let text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("读取校验文件失败: {e}"))?;
    parse_sha256sums(&text, ASSET_NAME)
        .ok_or_else(|| format!("{SHA256SUMS_NAME} 中未找到 {ASSET_NAME} 的校验值"))
}

/// Downloads the release binary to `%LOCALAPPDATA%\DouNaiTypeless\update\DouNaiTypeless.exe.new`
/// and verifies both file size and SHA256 digest. Deletes the file on any failure.
pub fn download_and_verify(
    info: &ReleaseInfo,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<PathBuf, String> {
    validate_download_url(&info.download_url)?;
    let agent = build_agent(DOWNLOAD_TIMEOUT);
    let expected_sha256 = resolve_expected_sha256(&agent, info)?;

    let dir = update_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("创建更新目录失败: {e}"))?;
    let dest = dir.join(NEW_EXE_NAME);
    let _ = fs::remove_file(&dest);

    let mut resp = agent
        .get(&info.download_url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|e| format!("下载更新失败: {e}"))?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("下载更新失败 (HTTP {status})"));
    }

    let content_length = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let total = if info.size > 0 {
        info.size
    } else {
        content_length
    };

    let mut reader = resp.body_mut().as_reader();
    let result = write_and_verify_stream(&mut reader, &dest, info.size, total, &expected_sha256, &mut on_progress);
    if result.is_err() {
        let _ = fs::remove_file(&dest);
    }
    result.map(|()| dest)
}

/// Writes bytes from `reader` to `dest`, updating `on_progress`, then verifies size and SHA256.
pub fn write_and_verify_stream(
    reader: &mut impl Read,
    dest: &Path,
    expected_size: u64,
    progress_total: u64,
    expected_sha256: &str,
    on_progress: &mut impl FnMut(u64, u64),
) -> Result<(), String> {
    let expected_hash = normalize_sha256(expected_sha256)
        .ok_or_else(|| format!("无效的 SHA256 校验值: {expected_sha256}"))?;

    let mut file = File::create(dest).map_err(|e| format!("创建临时文件失败: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; CHUNK_SIZE];
    let mut downloaded: u64 = 0;

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("读取下载流失败: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("写入更新文件失败: {e}"))?;
        hasher.update(&buf[..n]);
        downloaded += n as u64;
        on_progress(downloaded, progress_total);
    }
    file.flush().map_err(|e| format!("刷新更新文件失败: {e}"))?;
    drop(file);

    if expected_size > 0 && downloaded != expected_size {
        let _ = fs::remove_file(dest);
        return Err(format!(
            "文件大小校验失败：期望 {expected_size} 字节，实际 {downloaded} 字节"
        ));
    }

    let actual_hash = hex::encode(hasher.finalize());
    if actual_hash != expected_hash {
        let _ = fs::remove_file(dest);
        return Err(format!(
            "SHA256 校验失败：期望 {expected_hash}，实际 {actual_hash}"
        ));
    }

    Ok(())
}

/// Generates the local Windows `apply.cmd` script that replaces the running exe,
/// rolls back on failure, restarts the app, and removes itself.
pub fn build_apply_script(exe_path: &Path, new_exe_path: &Path) -> String {
    let exe = exe_path.display().to_string();
    let old = old_exe_path(exe_path).display().to_string();
    let new = new_exe_path.display().to_string();
    let lines = [
        "@echo off",
        "setlocal EnableExtensions",
        &format!("set \"TARGET={exe}\""),
        &format!("set \"BACKUP={old}\""),
        &format!("set \"NEWFILE={new}\""),
        &format!("set \"EXENAME={ASSET_NAME}\""),
        "ping -n 2 127.0.0.1 >nul",
        "taskkill /IM \"%EXENAME%\" >nul 2>&1",
        "ping -n 2 127.0.0.1 >nul",
        "taskkill /IM \"%EXENAME%\" /F >nul 2>&1",
        "set /a RETRIES=0",
        ":wait_unlock",
        "if exist \"%BACKUP%\" del /F /Q \"%BACKUP%\" >nul 2>&1",
        "move /Y \"%TARGET%\" \"%BACKUP%\" >nul 2>&1",
        "if not errorlevel 1 goto install_new",
        "set /a RETRIES+=1",
        "if %RETRIES% GEQ 10 goto failed",
        "ping -n 2 127.0.0.1 >nul",
        "goto wait_unlock",
        ":install_new",
        "move /Y \"%NEWFILE%\" \"%TARGET%\" >nul 2>&1",
        "if errorlevel 1 goto rollback",
        "start \"\" \"%TARGET%\"",
        "ping -n 2 127.0.0.1 >nul",
        "del /F /Q \"%BACKUP%\" >nul 2>&1",
        "(goto) 2>nul & del /F /Q \"%~f0\"",
        ":rollback",
        "if exist \"%BACKUP%\" move /Y \"%BACKUP%\" \"%TARGET%\" >nul 2>&1",
        "start \"\" \"%TARGET%\"",
        ":failed",
        "(goto) 2>nul & del /F /Q \"%~f0\"",
    ];
    let mut script = lines.join("\r\n");
    script.push_str("\r\n");
    script
}

/// Writes `apply.cmd` to `%LOCALAPPDATA%\DouNaiTypeless\update\apply.cmd` and spawns it hidden.
pub fn launch_apply_script(exe_path: &Path, new_exe_path: &Path) -> Result<PathBuf, String> {
    let dir = update_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("创建更新目录失败: {e}"))?;
    let script_path = dir.join(APPLY_SCRIPT_NAME);
    let content = build_apply_script(exe_path, new_exe_path);
    fs::write(&script_path, content.as_bytes())
        .map_err(|e| format!("写入更新脚本失败: {e}"))?;

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        Command::new("cmd.exe")
            .args(["/C", &script_path.to_string_lossy()])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("启动更新脚本失败: {e}"))?;
    }

    Ok(script_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn parses_and_compares_semver() {
        let a = SemVer::parse("v2.4.2").unwrap();
        let b = SemVer::parse("2.4.10").unwrap();
        let c = SemVer::parse("V2.5.0").unwrap();
        let d = SemVer::parse("3.0.0").unwrap();
        assert_eq!(a.to_string(), "2.4.2");
        assert!(a < b);
        assert!(b < c);
        assert!(c < d);

        assert!(SemVer::parse("2.4").is_err());
        assert!(SemVer::parse("2.4.2-beta.1").is_err());
        assert!(SemVer::parse("").is_err());
        assert!(SemVer::parse("v2.x.0").is_err());
    }

    #[test]
    fn parses_valid_release_json_with_digest() {
        let json = r#"{
            "tag_name": "v2.5.0",
            "html_url": "https://github.com/heerheer/DoubaoVoiceIME/releases/tag/v2.5.0",
            "body": "Bug fixes",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "DouNaiTypeless.exe",
                    "browser_download_url": "https://github.com/heerheer/DoubaoVoiceIME/releases/download/v2.5.0/DouNaiTypeless.exe",
                    "size": 123456,
                    "digest": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/heerheer/DoubaoVoiceIME/releases/download/v2.5.0/SHA256SUMS.txt",
                    "size": 86
                }
            ]
        }"#;

        let info = parse_release_json(json).unwrap();
        assert_eq!(info.version, SemVer::parse("2.5.0").unwrap());
        assert_eq!(info.size, 123456);
        assert_eq!(
            info.sha256.as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert!(info.checksums_url.is_some());
    }

    #[test]
    fn rejects_prerelease_and_disallowed_download_url() {
        let prerelease = r#"{
            "tag_name": "v2.5.0",
            "draft": false,
            "prerelease": true,
            "assets": [{
                "name": "DouNaiTypeless.exe",
                "browser_download_url": "https://github.com/heerheer/DoubaoVoiceIME/releases/download/v2.5.0/DouNaiTypeless.exe"
            }]
        }"#;
        assert!(parse_release_json(prerelease).is_err());

        let evil_url = r#"{
            "tag_name": "v2.5.0",
            "draft": false,
            "prerelease": false,
            "assets": [{
                "name": "DouNaiTypeless.exe",
                "browser_download_url": "https://evil.example.com/DouNaiTypeless.exe"
            }]
        }"#;
        assert!(parse_release_json(evil_url).is_err());
    }

    #[test]
    fn parses_sha256sums_lines() {
        let digest = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let content = format!(
            "# comment\n{digest}  DouNaiTypeless.exe\nbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb *other.zip\n"
        );
        assert_eq!(
            parse_sha256sums(&content, "DouNaiTypeless.exe").as_deref(),
            Some(digest)
        );
        assert_eq!(parse_sha256sums(&content, "missing.exe"), None);
    }

    #[test]
    fn stream_verification_deletes_file_on_checksum_or_size_mismatch() {
        let data = b"hello updater";
        let good_hash = hex::encode(Sha256::digest(data));
        let dest = std::env::temp_dir().join(format!(
            "dounai_update_verify_{}.new",
            std::process::id()
        ));

        let mut progress_calls = 0usize;
        write_and_verify_stream(
            &mut Cursor::new(data),
            &dest,
            data.len() as u64,
            data.len() as u64,
            &good_hash,
            &mut |_, _| progress_calls += 1,
        )
        .unwrap();
        assert!(dest.exists());
        assert!(progress_calls >= 1);
        let _ = fs::remove_file(&dest);

        let bad_hash = "0".repeat(64);
        let err = write_and_verify_stream(
            &mut Cursor::new(data),
            &dest,
            data.len() as u64,
            data.len() as u64,
            &bad_hash,
            &mut |_, _| {},
        );
        assert!(err.is_err());
        assert!(!dest.exists(), "bad checksum must delete downloaded file");

        let err_size = write_and_verify_stream(
            &mut Cursor::new(data),
            &dest,
            999,
            999,
            &good_hash,
            &mut |_, _| {},
        );
        assert!(err_size.is_err());
        assert!(!dest.exists(), "size mismatch must delete downloaded file");
    }

    #[test]
    fn builds_apply_script_with_rollback_and_restart() {
        let exe = Path::new(r"C:\Apps\DouNaiTypeless.exe");
        let new_exe = Path::new(r"C:\Users\me\AppData\Local\DouNaiTypeless\update\DouNaiTypeless.exe.new");
        let script = build_apply_script(exe, new_exe);
        assert!(script.contains("\r\n"));
        assert!(script.contains(r#"set "TARGET=C:\Apps\DouNaiTypeless.exe""#));
        assert!(script.contains(r#"set "BACKUP=C:\Apps\DouNaiTypeless.exe.old""#));
        assert!(script.contains("taskkill /IM \"%EXENAME%\" /F"));
        assert!(script.contains("move /Y \"%TARGET%\" \"%BACKUP%\""));
        assert!(script.contains("move /Y \"%NEWFILE%\" \"%TARGET%\""));
        assert!(script.contains(":rollback"));
        assert!(script.contains("start \"\" \"%TARGET%\""));
        assert!(script.contains("del /F /Q \"%~f0\""));
    }
}
