/// Normalizes a process name or executable path to a lowercase key without trailing `.exe`.
pub fn normalize_process_key(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    let base = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed).trim();
    let lower = base.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

/// Returns `true` if `process_name` matches any entry in `ignored_apps`.
pub fn is_process_ignored(process_name: &str, ignored_apps: &[String]) -> bool {
    let target = normalize_process_key(process_name);
    if target.is_empty() {
        return false;
    }
    ignored_apps.iter().any(|entry| {
        let key = normalize_process_key(entry);
        !key.is_empty() && key == target
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_ignored_processes_case_and_extension_insensitively() {
        let ignored = vec![
            "Feishu.exe".to_string(),
            r"C:\Apps\Lark\Lark.exe".to_string(),
            "".to_string(),
        ];
        assert!(is_process_ignored("Feishu.exe", &ignored));
        assert!(is_process_ignored("feishu", &ignored));
        assert!(is_process_ignored("FEISHU.EXE", &ignored));
        assert!(is_process_ignored("lark", &ignored));
        assert!(is_process_ignored(r"D:\Lark\Lark.exe", &ignored));
        assert!(!is_process_ignored("Weixin.exe", &ignored));
        assert!(!is_process_ignored("", &ignored));
        assert!(!is_process_ignored(".exe", &ignored));
    }
}
