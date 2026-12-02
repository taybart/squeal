//! Translate GPUI keystrokes into nvim `nvim_input` notation.
//!
//! GPUI on macOS gives us:
//! - `key`: the base key. Letters stay lowercase with `shift` set; shifted
//!   punctuation is already resolved (shift-; arrives as key ":" with shift cleared).
//! - `key_char`: the text the keystroke would type (None when ctrl/cmd held).

use gpui::Keystroke;

pub struct KeyOpts {
    /// Treat Option as Meta (<M-x>) instead of typing the macOS special char.
    pub option_as_meta: bool,
}

fn named(key: &str) -> Option<String> {
    let n = match key {
        "enter" => "CR",
        "escape" => "Esc",
        "backspace" => "BS",
        "tab" => "Tab",
        "space" => "Space",
        "delete" => "Del",
        "insert" => "Insert",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        k if k.len() > 1 && k.starts_with('f') && k[1..].chars().all(|c| c.is_ascii_digit()) => {
            return Some(format!("F{}", &k[1..]));
        }
        _ => return None,
    };
    Some(n.to_string())
}

/// Characters that must be spelled out inside `<...>` or as plain input.
fn escape_char(s: &str) -> Option<&'static str> {
    match s {
        "<" => Some("lt"),
        "\\" => Some("Bslash"),
        "|" => Some("Bar"),
        _ => None,
    }
}

pub fn to_nvim(ks: &Keystroke, opts: &KeyOpts) -> Option<String> {
    let m = &ks.modifiers;
    let meta = m.alt && opts.option_as_meta;

    if let Some(name) = named(&ks.key) {
        let mut prefix = String::new();
        if m.control {
            prefix.push_str("C-");
        }
        if meta || m.alt {
            prefix.push_str("M-");
        }
        if m.platform {
            prefix.push_str("D-");
        }
        if m.shift {
            prefix.push_str("S-");
        }
        if prefix.is_empty() && name == "Space" {
            return Some(" ".into());
        }
        return Some(format!("<{prefix}{name}>"));
    }

    // Plain typing: use the produced text (handles shift, option-chars, layouts).
    if !m.control && !m.platform && !meta {
        let text = ks.key_char.as_deref().unwrap_or(&ks.key);
        if text.is_empty() {
            return None;
        }
        return Some(match text {
            "<" => "<lt>".into(),
            t => t.to_string(),
        });
    }

    // Chorded: build <C-…>/<M-…>/<D-…> from the base key.
    let key = ks.key.as_str();
    if key.is_empty() {
        return None;
    }
    let is_letter = key.len() == 1 && key.chars().all(|c| c.is_ascii_alphabetic());
    let mut prefix = String::new();
    if m.control {
        prefix.push_str("C-");
    }
    if meta {
        prefix.push_str("M-");
    }
    if m.platform {
        prefix.push_str("D-");
    }
    let body = if is_letter && m.shift {
        if m.control || m.platform {
            // nvim distinguishes <C-S-a> from <C-a> in GUIs.
            prefix.push_str("S-");
            key.to_string()
        } else {
            // Meta+shift letter is conventionally <M-A>.
            key.to_ascii_uppercase()
        }
    } else {
        escape_char(key)
            .map(str::to_string)
            .unwrap_or_else(|| key.to_string())
    };
    Some(format!("<{prefix}{body}>"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Modifiers;

    fn ks(key: &str, key_char: Option<&str>, f: impl FnOnce(&mut Modifiers)) -> Keystroke {
        let mut modifiers = Modifiers::default();
        f(&mut modifiers);
        Keystroke {
            modifiers,
            key: key.into(),
            key_char: key_char.map(Into::into),
        }
    }

    const OFF: KeyOpts = KeyOpts {
        option_as_meta: false,
    };
    const ON: KeyOpts = KeyOpts {
        option_as_meta: true,
    };

    #[test]
    fn plain_and_shifted_text() {
        assert_eq!(to_nvim(&ks("a", Some("a"), |_| {}), &OFF).unwrap(), "a");
        assert_eq!(
            to_nvim(&ks("a", Some("A"), |m| m.shift = true), &OFF).unwrap(),
            "A"
        );
        assert_eq!(to_nvim(&ks(":", Some(":"), |_| {}), &OFF).unwrap(), ":");
        assert_eq!(to_nvim(&ks("<", Some("<"), |_| {}), &OFF).unwrap(), "<lt>");
        assert_eq!(to_nvim(&ks("space", Some(" "), |_| {}), &OFF).unwrap(), " ");
    }

    #[test]
    fn named_keys() {
        assert_eq!(to_nvim(&ks("escape", None, |_| {}), &OFF).unwrap(), "<Esc>");
        assert_eq!(
            to_nvim(&ks("enter", Some("\n"), |_| {}), &OFF).unwrap(),
            "<CR>"
        );
        assert_eq!(
            to_nvim(&ks("tab", Some("\t"), |m| m.shift = true), &OFF).unwrap(),
            "<S-Tab>"
        );
        assert_eq!(to_nvim(&ks("f12", None, |_| {}), &OFF).unwrap(), "<F12>");
        assert_eq!(
            to_nvim(&ks("space", None, |m| m.control = true), &OFF).unwrap(),
            "<C-Space>"
        );
    }

    #[test]
    fn control_chords() {
        assert_eq!(
            to_nvim(&ks("r", None, |m| m.control = true), &OFF).unwrap(),
            "<C-r>"
        );
        assert_eq!(
            to_nvim(
                &ks("a", None, |m| {
                    m.control = true;
                    m.shift = true
                }),
                &OFF
            )
            .unwrap(),
            "<C-S-a>"
        );
        assert_eq!(
            to_nvim(&ks("\\", None, |m| m.control = true), &OFF).unwrap(),
            "<C-Bslash>"
        );
        assert_eq!(
            to_nvim(&ks("[", None, |m| m.control = true), &OFF).unwrap(),
            "<C-[>"
        );
    }

    #[test]
    fn option_as_meta() {
        // Off: option types the macOS character.
        assert_eq!(
            to_nvim(&ks("j", Some("∆"), |m| m.alt = true), &OFF).unwrap(),
            "∆"
        );
        // On: option is Meta.
        assert_eq!(
            to_nvim(&ks("j", Some("∆"), |m| m.alt = true), &ON).unwrap(),
            "<M-j>"
        );
        assert_eq!(
            to_nvim(
                &ks("j", Some("Ô"), |m| {
                    m.alt = true;
                    m.shift = true
                }),
                &ON
            )
            .unwrap(),
            "<M-J>"
        );
    }

    #[test]
    fn cmd_chords() {
        assert_eq!(
            to_nvim(&ks("s", None, |m| m.platform = true), &OFF).unwrap(),
            "<D-s>"
        );
    }
}
