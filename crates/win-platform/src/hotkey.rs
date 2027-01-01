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

    pub fn is_bare_alt(&self) -> bool {
        self.modifiers == Modifiers::default()
            && matches!(self.trigger, TriggerKey::LeftAlt | TriggerKey::RightAlt)
    }

    pub fn matches_trigger(&self, trigger: &TriggerKey, allow_both_alt: bool) -> bool {
        &self.trigger == trigger
            || (allow_both_alt
                && self.is_bare_alt()
                && matches!(trigger, TriggerKey::LeftAlt | TriggerKey::RightAlt))
    }

    pub fn matches_exact_with_options(
        &self,
        held: Modifiers,
        trigger: &TriggerKey,
        allow_both_alt: bool,
    ) -> bool {
        self.modifiers == held && self.matches_trigger(trigger, allow_both_alt)
    }

    pub fn matches_exact(&self, held: Modifiers, trigger: &TriggerKey) -> bool {
        self.matches_exact_with_options(held, trigger, false)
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

    #[test]
    fn allow_both_alt_matches_either_bare_alt_only() {
        let ralt = HotkeySpec::parse("RALT").unwrap();
        assert!(ralt.is_bare_alt());
        assert!(!ralt.matches_exact_with_options(
            Modifiers::default(),
            &TriggerKey::LeftAlt,
            false
        ));
        assert!(ralt.matches_exact_with_options(
            Modifiers::default(),
            &TriggerKey::LeftAlt,
            true
        ));
        assert!(ralt.matches_exact_with_options(
            Modifiers::default(),
            &TriggerKey::RightAlt,
            true
        ));
        assert!(!ralt.matches_exact_with_options(
            Modifiers {
                ctrl: false,
                alt: false,
                shift: true,
            },
            &TriggerKey::LeftAlt,
            true
        ));
        assert!(!ralt.matches_exact_with_options(
            Modifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            &TriggerKey::LeftAlt,
            true
        ));

        let lalt = HotkeySpec::parse("LALT").unwrap();
        assert!(lalt.is_bare_alt());
        assert!(lalt.matches_exact_with_options(
            Modifiers::default(),
            &TriggerKey::RightAlt,
            true
        ));
        assert!(lalt.matches_exact_with_options(
            Modifiers::default(),
            &TriggerKey::LeftAlt,
            true
        ));

        for raw in ["CTRL+SPACE", "F8", "CTRL+RALT"] {
            let spec = HotkeySpec::parse(raw).unwrap();
            assert!(!spec.is_bare_alt());
            assert!(!spec.matches_exact_with_options(
                Modifiers::default(),
                &TriggerKey::LeftAlt,
                true
            ));
            assert!(!spec.matches_exact_with_options(
                Modifiers::default(),
                &TriggerKey::RightAlt,
                true
            ));
        }
    }
}
