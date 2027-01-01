use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static LOG_LOCK: Mutex<()> = Mutex::new(());

/// Converts a UNIX timestamp in seconds (UTC) into `(year, month, day, hour, minute, second)`
/// using Howard Hinnant's civil-from-days algorithm.
pub fn unix_secs_to_ymd_hms(secs: u64) -> (i32, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let hour = (sod / 3_600) as u32;
    let min = ((sod % 3_600) / 60) as u32;
    let sec = (sod % 60) as u32;

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = (if m <= 2 { y + 1 } else { y }) as i32;

    (year, m, d, hour, min, sec)
}

/// Returns the daily rotating log file path (`<log_dir>/voice_ime-YYYY-MM-DD.log`).
pub fn log_file_path(log_dir: &Path, unix_secs: u64) -> PathBuf {
    let (y, m, d, _, _, _) = unix_secs_to_ymd_hms(unix_secs);
    log_dir.join(format!("voice_ime-{y:04}-{m:02}-{d:02}.log"))
}

/// Appends a timestamped line (`HH:MM:SS <msg>`) to today's log file under a global mutex.
pub fn append_log(log_dir: &Path, msg: &str) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let (_, _, _, h, min, s) = unix_secs_to_ymd_hms(secs);
    let path = log_file_path(log_dir, secs);

    if let Ok(_guard) = LOG_LOCK.lock() {
        if fs::create_dir_all(log_dir).is_ok() {
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(file, "{h:02}:{min:02}:{s:02} {msg}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_known_epoch_and_path() {
        // 2027-01-01 00:00:00 UTC = 1798761600
        let secs = 1_798_761_600u64;
        assert_eq!(unix_secs_to_ymd_hms(secs), (2027, 1, 1, 0, 0, 0));
        let path = log_file_path(Path::new("logs"), secs);
        assert_eq!(path, Path::new("logs").join("voice_ime-2027-01-01.log"));
    }

    #[test]
    fn appends_log_line_to_daily_file() {
        let dir = std::env::temp_dir().join(format!(
            "doubao_voice_log_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        append_log(&dir, "daemon started");
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let content = fs::read_to_string(log_file_path(&dir, secs)).unwrap();
        assert!(content.contains("daemon started"));
        let _ = fs::remove_dir_all(&dir);
    }
}
