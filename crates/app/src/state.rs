#![allow(dead_code)]

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppState {
    Idle,
    Listening { started_ms: u64 },
    Recognizing { partial: String },
    Organizing { raw_text: String },
    Injecting { text: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEvent {
    HotkeyPressed { now_ms: u64 },
    HotkeyReleased { now_ms: u64, min_hold_ms: u64 },
    CommitNow,
    Cancel,
    PartialText(String),
    FinalText { text: String, smart_enabled: bool },
    SmartDone(String),
    InjectDone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEffect {
    None,
    StartCapture,
    StopCaptureAndRecognize,
    CancelSession,
    RunSmartOrganize(String),
    InjectText(String),
}

impl AppState {
    pub fn transition(self, event: AppEvent) -> (Self, AppEffect) {
        match (self, event) {
            (AppState::Idle, AppEvent::HotkeyPressed { now_ms }) => (
                AppState::Listening { started_ms: now_ms },
                AppEffect::StartCapture,
            ),
            (
                AppState::Listening { started_ms },
                AppEvent::HotkeyReleased {
                    now_ms,
                    min_hold_ms,
                },
            ) => {
                if now_ms.saturating_sub(started_ms) < min_hold_ms {
                    (AppState::Idle, AppEffect::CancelSession)
                } else {
                    (
                        AppState::Recognizing {
                            partial: String::new(),
                        },
                        AppEffect::StopCaptureAndRecognize,
                    )
                }
            }
            (AppState::Listening { .. }, AppEvent::PartialText(text)) => (
                AppState::Recognizing { partial: text },
                AppEffect::None,
            ),
            (AppState::Recognizing { .. }, AppEvent::PartialText(text)) => (
                AppState::Recognizing { partial: text },
                AppEffect::None,
            ),
            (AppState::Recognizing { partial }, AppEvent::CommitNow) if !partial.is_empty() => (
                AppState::Injecting {
                    text: partial.clone(),
                },
                AppEffect::InjectText(partial),
            ),
            (
                AppState::Recognizing { .. } | AppState::Listening { .. },
                AppEvent::FinalText {
                    text,
                    smart_enabled,
                },
            ) => {
                if text.trim().is_empty() {
                    (AppState::Idle, AppEffect::None)
                } else if smart_enabled {
                    (
                        AppState::Organizing {
                            raw_text: text.clone(),
                        },
                        AppEffect::RunSmartOrganize(text),
                    )
                } else {
                    (
                        AppState::Injecting { text: text.clone() },
                        AppEffect::InjectText(text),
                    )
                }
            }
            (AppState::Organizing { .. }, AppEvent::SmartDone(text)) => (
                AppState::Injecting { text: text.clone() },
                AppEffect::InjectText(text),
            ),
            (AppState::Injecting { .. }, AppEvent::InjectDone) => (AppState::Idle, AppEffect::None),
            (_, AppEvent::Cancel) => (AppState::Idle, AppEffect::CancelSession),
            (state, _) => (state, AppEffect::None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_tap_is_ignored_below_min_hold() {
        let (state, eff) = AppState::Idle.transition(AppEvent::HotkeyPressed { now_ms: 100 });
        assert_eq!(eff, AppEffect::StartCapture);
        let (state, eff) = state.transition(AppEvent::HotkeyReleased {
            now_ms: 250,
            min_hold_ms: 250,
        });
        assert_eq!(state, AppState::Idle);
        assert_eq!(eff, AppEffect::CancelSession);
    }

    #[test]
    fn full_flow_with_commit_now() {
        let (state, _) = AppState::Idle.transition(AppEvent::HotkeyPressed { now_ms: 0 });
        let (state, eff) = state.transition(AppEvent::HotkeyReleased {
            now_ms: 500,
            min_hold_ms: 250,
        });
        assert_eq!(eff, AppEffect::StopCaptureAndRecognize);
        let (state, _) = state.transition(AppEvent::PartialText("你好世界".to_string()));
        let (state, eff) = state.transition(AppEvent::CommitNow);
        assert_eq!(eff, AppEffect::InjectText("你好世界".to_string()));
        let (state, eff) = state.transition(AppEvent::InjectDone);
        assert_eq!(state, AppState::Idle);
        assert_eq!(eff, AppEffect::None);
    }
}
