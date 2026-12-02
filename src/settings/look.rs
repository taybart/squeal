//! `colorscheme` and `background` from config.lua. A GUI knows the
//! system's light/dark appearance (a terminal nvim would ask with OSC 11),
//! so squeal can set `background` from it and pick a scheme per mode:
//!
//! ```lua
//! colorscheme = 'gruvbox',                                  -- one scheme
//! colorscheme = { dark = 'gruvbox', light = 'catppuccin-latte' }, -- per mode
//! background = 'system',                                    -- or 'dark' / 'light'
//! ```
//!
//! `background` defaults to `'system'` when `colorscheme` is a table, and is
//! otherwise left to your nvim config.

use super::{as_map, get, get_str};
use rmpv::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Background {
    System,
    Dark,
    Light,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    /// Scheme for each mode; a plain string sets both.
    pub dark: Option<String>,
    pub light: Option<String>,
    pub background: Option<Background>,
}

/// What to apply for the current system appearance.
#[derive(Debug, PartialEq)]
pub struct Apply<'a> {
    /// `'dark'`/`'light'` for `vim.o.background`, or None to leave it.
    pub background: Option<&'static str>,
    pub colorscheme: Option<&'a str>,
}

impl Look {
    pub fn is_empty(&self) -> bool {
        self.dark.is_none() && self.light.is_none() && self.background.is_none()
    }

    pub fn resolve(&self, system_dark: bool) -> Apply<'_> {
        let dark = match self.background {
            Some(Background::System) => Some(system_dark),
            Some(Background::Dark) => Some(true),
            Some(Background::Light) => Some(false),
            None => None,
        };
        let colorscheme = match dark {
            Some(true) => self.dark.as_deref(),
            Some(false) => self.light.as_deref(),
            // No background setting: a plain string (both the same).
            None => self.dark.as_deref().or(self.light.as_deref()),
        };
        Apply {
            background: dark.map(|d| if d { "dark" } else { "light" }),
            colorscheme,
        }
    }
}

/// Read `colorscheme` and `background` from config.lua's root table.
pub fn parse(root: &[(Value, Value)], warnings: &mut Vec<String>) -> Look {
    let mut look = Look::default();
    let mut per_mode = false;
    match get(root, "colorscheme") {
        None => {}
        Some(Value::String(s)) => {
            let s = s.as_str().unwrap_or_default();
            if !s.is_empty() {
                look.dark = Some(s.to_string());
                look.light = Some(s.to_string());
            }
        }
        Some(v @ (Value::Map(_) | Value::Array(_))) => {
            let m = as_map(v);
            look.dark = get_str(m, "dark").filter(|s| !s.is_empty());
            look.light = get_str(m, "light").filter(|s| !s.is_empty());
            per_mode = true;
            if look.dark.is_none() && look.light.is_none() {
                warnings.push("colorscheme: expected a name or { dark = '…', light = '…' }".into());
            }
        }
        Some(_) => {
            warnings.push("colorscheme: expected a name or { dark = '…', light = '…' }".into())
        }
    }
    look.background = match get_str(root, "background").as_deref() {
        Some("system") => Some(Background::System),
        Some("dark") => Some(Background::Dark),
        Some("light") => Some(Background::Light),
        Some(other) => {
            warnings.push(format!(
                "background: expected 'system', 'dark' or 'light', got '{other}'"
            ));
            None
        }
        None if get(root, "background").is_some() => {
            warnings.push("background: expected 'system', 'dark' or 'light'".into());
            None
        }
        None => None,
    };
    if per_mode && look.background.is_none() {
        look.background = Some(Background::System);
    }
    // Only one mode given: the other mode keeps it too rather than changing nothing.
    if per_mode {
        if look.dark.is_none() {
            look.dark = look.light.clone();
        } else if look.light.is_none() {
            look.light = look.dark.clone();
        }
    }
    look
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(pairs: Vec<(&str, Value)>) -> Vec<(Value, Value)> {
        pairs
            .into_iter()
            .map(|(k, v)| (Value::from(k), v))
            .collect()
    }

    fn table(pairs: Vec<(&str, &str)>) -> Value {
        Value::Map(
            pairs
                .into_iter()
                .map(|(k, v)| (Value::from(k), Value::from(v)))
                .collect(),
        )
    }

    fn look(pairs: Vec<(&str, Value)>) -> (Look, Vec<String>) {
        let mut w = Vec::new();
        (parse(&root(pairs), &mut w), w)
    }

    #[test]
    fn one_scheme_leaves_background_alone() {
        let (l, w) = look(vec![("colorscheme", "gruvbox".into())]);
        assert!(w.is_empty());
        assert_eq!(
            l.resolve(false),
            Apply {
                background: None,
                colorscheme: Some("gruvbox")
            }
        );
        assert!(look(vec![("colorscheme", "".into())]).0.is_empty());
        assert!(look(vec![]).0.is_empty());
    }

    #[test]
    fn per_mode_follows_the_system() {
        let (l, w) = look(vec![(
            "colorscheme",
            table(vec![("dark", "gruvbox"), ("light", "catppuccin-latte")]),
        )]);
        assert!(w.is_empty());
        assert_eq!(l.background, Some(Background::System));
        assert_eq!(
            l.resolve(true),
            Apply {
                background: Some("dark"),
                colorscheme: Some("gruvbox")
            }
        );
        assert_eq!(
            l.resolve(false),
            Apply {
                background: Some("light"),
                colorscheme: Some("catppuccin-latte")
            }
        );
        // A fixed background wins over the system.
        let (l, _) = look(vec![
            (
                "colorscheme",
                table(vec![("dark", "gruvbox"), ("light", "catppuccin-latte")]),
            ),
            ("background", "light".into()),
        ]);
        assert_eq!(l.resolve(true).colorscheme, Some("catppuccin-latte"));
        // Only one mode: used for both, background still follows.
        let (l, _) = look(vec![("colorscheme", table(vec![("light", "dawnfox")]))]);
        assert_eq!(
            l.resolve(true),
            Apply {
                background: Some("dark"),
                colorscheme: Some("dawnfox")
            }
        );
    }

    #[test]
    fn background_alone_and_with_one_scheme() {
        let (l, _) = look(vec![("background", "system".into())]);
        assert_eq!(
            l.resolve(false),
            Apply {
                background: Some("light"),
                colorscheme: None
            }
        );
        let (l, _) = look(vec![
            ("colorscheme", "gruvbox".into()),
            ("background", "system".into()),
        ]);
        assert_eq!(
            l.resolve(false),
            Apply {
                background: Some("light"),
                colorscheme: Some("gruvbox")
            }
        );
    }

    #[test]
    fn bad_values_warn() {
        let (l, w) = look(vec![
            ("background", "dim".into()),
            ("colorscheme", Value::from(3)),
        ]);
        assert!(l.is_empty());
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w.iter().any(|w| w.contains("got 'dim'")));
        let (_, w) = look(vec![("colorscheme", table(vec![("dusk", "x")]))]);
        assert_eq!(w.len(), 1);
    }
}
