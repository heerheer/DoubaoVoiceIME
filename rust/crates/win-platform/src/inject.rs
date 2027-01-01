#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InjectMode {
    #[default]
    Auto,
    Unicode,
    Paste,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjectStrategy {
    UnicodeDirect,
    UnicodeSlowQt,
    ClipboardPasteWithSnapshot,
}

pub fn is_qt_window_class(window_class: &str) -> bool {
    window_class.starts_with("Qt5") || window_class.starts_with("Qt6")
}

pub fn choose_inject_strategy(
    mode: InjectMode,
    window_class: &str,
    snapshot_ok: bool,
) -> InjectStrategy {
    match mode {
        InjectMode::Unicode => {
            if is_qt_window_class(window_class) {
                InjectStrategy::UnicodeSlowQt
            } else {
                InjectStrategy::UnicodeDirect
            }
        }
        InjectMode::Paste => InjectStrategy::ClipboardPasteWithSnapshot,
        InjectMode::Auto => {
            if is_qt_window_class(window_class) {
                if snapshot_ok {
                    InjectStrategy::ClipboardPasteWithSnapshot
                } else {
                    InjectStrategy::UnicodeSlowQt
                }
            } else {
                InjectStrategy::UnicodeDirect
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wechat_qt_uses_snapshot_paste_when_available() {
        assert_eq!(
            choose_inject_strategy(InjectMode::Auto, "Qt51514QWindowIcon", true),
            InjectStrategy::ClipboardPasteWithSnapshot
        );
        assert_eq!(
            choose_inject_strategy(InjectMode::Auto, "Qt51514QWindowIcon", false),
            InjectStrategy::UnicodeSlowQt
        );
        assert_eq!(
            choose_inject_strategy(InjectMode::Auto, "Edit", true),
            InjectStrategy::UnicodeDirect
        );
    }
}
