/// Maximum total byte budget for a full-format clipboard snapshot (PR #25).
pub const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;

pub const CF_TEXT: u32 = 1;
pub const CF_BITMAP: u32 = 2;
pub const CF_DIB: u32 = 8;
pub const CF_OEMTEXT: u32 = 7;
pub const CF_UNICODETEXT: u32 = 13;
pub const CF_ENHMETAFILE: u32 = 14;
pub const CF_LOCALE: u32 = 16;
pub const CF_DIBV5: u32 = 17;

pub fn should_skip_format(
    format_id: u32,
    format_name: Option<&str>,
    has_unicode_text: bool,
    has_dibv5: bool,
) -> bool {
    if matches!(format_id, CF_BITMAP | CF_ENHMETAFILE) {
        return true;
    }
    if has_unicode_text && matches!(format_id, CF_TEXT | CF_OEMTEXT | CF_LOCALE) {
        return true;
    }
    if has_dibv5 && format_id == CF_DIB {
        return true;
    }
    if let Some(name) = format_name {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "dataobject" | "ole private data" | "embed source" | "embedded object" | "link source"
        ) {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardEntry {
    pub format_id: u32,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClipboardSnapshot {
    entries: Vec<ClipboardEntry>,
    total_bytes: usize,
}

impl ClipboardSnapshot {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn try_push(&mut self, entry: ClipboardEntry) -> bool {
        let Some(next) = self.total_bytes.checked_add(entry.bytes.len()) else {
            return false;
        };
        if next > MAX_SNAPSHOT_BYTES {
            return false;
        }
        self.total_bytes = next;
        self.entries.push(entry);
        true
    }

    pub fn entries(&self) -> &[ClipboardEntry] {
        &self.entries
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

pub fn should_restore_after_paste(seq_after_write: u32, seq_now: u32) -> bool {
    seq_after_write == seq_now
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_gdi_synthesized_and_ole_formats() {
        assert!(should_skip_format(CF_BITMAP, None, false, false));
        assert!(should_skip_format(CF_ENHMETAFILE, None, false, false));
        assert!(should_skip_format(CF_TEXT, None, true, false));
        assert!(!should_skip_format(CF_TEXT, None, false, false));
        assert!(should_skip_format(CF_DIB, None, false, true));
        assert!(!should_skip_format(CF_DIB, None, false, false));
        assert!(should_skip_format(49161, Some("Ole Private Data"), false, false));
        assert!(!should_skip_format(49161, Some("HTML Format"), false, false));
    }

    #[test]
    fn enforces_snapshot_size_cap_and_sequence_guard() {
        let mut snap = ClipboardSnapshot::new();
        assert!(snap.try_push(ClipboardEntry {
            format_id: CF_UNICODETEXT,
            bytes: vec![0; 16],
        }));
        assert!(!snap.try_push(ClipboardEntry {
            format_id: CF_DIBV5,
            bytes: vec![0; MAX_SNAPSHOT_BYTES],
        }));
        assert_eq!(snap.entries().len(), 1);
        assert!(should_restore_after_paste(12, 12));
        assert!(!should_restore_after_paste(12, 13));
    }
}
