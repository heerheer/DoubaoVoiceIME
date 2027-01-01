#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeySpec {
    pub modifiers: Modifiers,
    pub trigger: TriggerKey,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerKey {
    RightAlt,
    LeftAlt,
    Space,
    Enter,
    Tab,
    MouseMiddle,
    MouseX1,
    MouseX2,
    Function(u8),
    Named(String),
}

/// Computes effective held modifiers for exact matching against `trigger`.
///
/// When the trigger key itself is `RightAlt` (or `LeftAlt`), that key must not
/// be counted as an extra held `Alt` modifier.
pub fn effective_modifiers(
    ctrl: bool,
    lalt: bool,
    ralt: bool,
    shift: bool,
    trigger: &TriggerKey,
) -> Modifiers {
    let alt = match trigger {
        TriggerKey::RightAlt => lalt,
        TriggerKey::LeftAlt => ralt,
        _ => lalt || ralt,
    };
    Modifiers { ctrl, alt, shift }
}

impl HotkeySpec {
    pub fn parse(raw: &str) -> Option<Self> {
        let mut modifiers = Modifiers::default();
        let mut trigger = None;

        for token in raw.split('+').map(|s| s.trim().to_ascii_uppercase()) {
            if token.is_empty() {
                continue;
            }
            match token.as_str() {
                "CTRL" | "CONTROL" => modifiers.ctrl = true,
                "ALT" => modifiers.alt = true,
                "SHIFT" => modifiers.shift = true,
                "RALT" => trigger = Some(TriggerKey::RightAlt),
                "LALT" => trigger = Some(TriggerKey::LeftAlt),
                "SPACE" => trigger = Some(TriggerKey::Space),
                "ENTER" | "RETURN" => trigger = Some(TriggerKey::Enter),
                "TAB" => trigger = Some(TriggerKey::Tab),
                "MBUTTON" | "MOUSE_MIDDLE" => trigger = Some(TriggerKey::MouseMiddle),
                "XBUTTON1" | "MOUSE_X1" => trigger = Some(TriggerKey::MouseX1),
                "XBUTTON2" | "MOUSE_X2" => trigger = Some(TriggerKey::MouseX2),
                other => {
                    if let Some(num_str) = other.strip_prefix('F') {
                        if let Ok(n) = num_str.parse::<u8>() {
                            if (1..=12).contains(&n) {
                                trigger = Some(TriggerKey::Function(n));
                                continue;
                            }
                        }
                    }
                    trigger = Some(TriggerKey::Named(other.to_string()));
                }
            }
        }

        Some(Self {
            modifiers,
            trigger: trigger?,
        })
    }

    pub fn matches_exact(&self, held: Modifiers, trigger: &TriggerKey) -> bool {
        self.modifiers == held && &self.trigger == trigger
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_modifier_matching_rejects_extra_modifiers() {
        let ctrl_space = HotkeySpec::parse("CTRL+SPACE").unwrap();
        assert!(ctrl_space.matches_exact(
            Modifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            &TriggerKey::Space
        ));
        assert!(!ctrl_space.matches_exact(
            Modifiers {
                ctrl: true,
                alt: false,
                shift: true,
            },
            &TriggerKey::Space
        ));

        let ralt = HotkeySpec::parse("RALT").unwrap();
        assert!(ralt.matches_exact(Modifiers::default(), &TriggerKey::RightAlt));
        assert!(!ralt.matches_exact(
            Modifiers {
                ctrl: false,
                alt: false,
                shift: true,
            },
            &TriggerKey::RightAlt
        ));
    }

    #[test]
    fn effective_modifiers_excludes_self_alt_trigger() {
        let ralt = HotkeySpec::parse("RALT").unwrap();
        let mods = effective_modifiers(false, false, true, false, &TriggerKey::RightAlt);
        assert!(ralt.matches_exact(mods, &TriggerKey::RightAlt));

        let with_lalt = effective_modifiers(false, true, true, false, &TriggerKey::RightAlt);
        assert!(!ralt.matches_exact(with_lalt, &TriggerKey::RightAlt));

        let with_shift = effective_modifiers(false, false, true, true, &TriggerKey::RightAlt);
        assert!(!ralt.matches_exact(with_shift, &TriggerKey::RightAlt));

        let lalt = HotkeySpec::parse("LALT").unwrap();
        assert!(lalt.matches_exact(
            effective_modifiers(false, true, false, false, &TriggerKey::LeftAlt),
            &TriggerKey::LeftAlt
        ));
    }
}
