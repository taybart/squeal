//! Colors for the native panes, taken from the colorscheme's builtin UI
//! groups (reported by nvim via `hl_group_set`), so the explorer and results
//! grid look like nvim windows.

use crate::grid::{Frame, HlAttr};

pub fn group(frame: &Frame, name: &str) -> Option<HlAttr> {
    if let Some(a) = frame.ext.extra_hl.get(name) {
        return Some(*a);
    }
    let id = frame.ext.hl_groups.get(name)?;
    Some(frame.hl.get(id).copied().unwrap_or_default())
}

/// (fg, bg) of the first defined group in `names`, else Normal. Applies reverse.
pub fn colors(frame: &Frame, names: &[&str]) -> (u32, u32) {
    let (dfg, dbg) = (frame.default_fg, frame.default_bg);
    for n in names {
        if let Some(a) = group(frame, n) {
            let (mut fg, mut bg) = (a.fg.unwrap_or(dfg), a.bg.unwrap_or(dbg));
            if a.reverse {
                std::mem::swap(&mut fg, &mut bg);
            }
            return (fg, bg);
        }
    }
    (dfg, dbg)
}

/// Perceived lightness, 0..1.
fn luma(c: u32) -> f32 {
    let ch = |s: u32| ((c >> s) & 0xff) as f32 / 255.0;
    0.299 * ch(16) + 0.587 * ch(8) + 0.114 * ch(0)
}

/// Far enough from `bg` in lightness to read as text on it.
pub fn readable(c: u32, bg: u32) -> bool {
    (luma(c) - luma(bg)).abs() >= 0.2
}

/// A pane separator that shows on `bg`. Some schemes (tokyonight) draw
/// splits darker than the background, which nvim's padded windows get
/// away with but a 1px rule between panes doesn't: those get a faint fg.
fn visible_rule(c: u32, fg: u32, bg: u32) -> u32 {
    if (luma(c) - luma(bg)).abs() >= 0.06 {
        c
    } else {
        blend(fg, bg, 0.2)
    }
}

/// `fg` if it reads on `bg`, else `alt` (the editor's background, say, for
/// text on a bright fill).
pub fn text_on(fg: u32, alt: u32, bg: u32) -> u32 {
    if readable(fg, bg) || (luma(fg) - luma(bg)).abs() >= (luma(alt) - luma(bg)).abs() {
        fg
    } else {
        alt
    }
}

/// A color for text in the first of `names` that has one readable on the
/// background: its fg, or its bg when the group puts the color there
/// (gruvbox's ErrorMsg is dark text on red).
fn ink(frame: &Frame, names: &[&str]) -> Option<u32> {
    let bg = frame.default_bg;
    names.iter().find_map(|n| {
        let a = group(frame, n)?;
        let (fg, b) = if a.reverse {
            (a.bg, a.fg)
        } else {
            (a.fg, a.bg)
        };
        fg.filter(|c| readable(*c, bg))
            .or(b.filter(|c| readable(*c, bg)))
    })
}

/// First explicitly set fg among `names`.
pub fn fg(frame: &Frame, names: &[&str]) -> Option<u32> {
    names
        .iter()
        .find_map(|n| group(frame, n).and_then(|a| if a.reverse { a.bg } else { a.fg }))
}

/// First explicitly set bg among `names`.
pub fn bg(frame: &Frame, names: &[&str]) -> Option<u32> {
    names
        .iter()
        .find_map(|n| group(frame, n).and_then(|a| if a.reverse { a.fg } else { a.bg }))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub fg: u32,
    pub bg: u32,
    /// Column headers.
    pub title: u32,
    /// NULL, `<bytes>`, other placeholder values.
    pub dim: u32,
    /// Muted but readable text (Comment): labels and hints in the form.
    pub comment: u32,
    /// Floating windows (NormalFloat bg) and their border (FloatBorder).
    pub float_bg: u32,
    pub float_border: u32,
    pub line_nr: u32,
    pub cursor_line_nr: u32,
    /// Background of the cursor row.
    pub cursor_line: u32,
    /// The cursor cell in a focused pane.
    pub visual: (u32, u32),
    pub status: (u32, u32),
    pub status_nc: (u32, u32),
    pub separator: u32,
    /// Schema names in the explorer.
    pub directory: u32,
    pub error: u32,
    /// Pending edits, as in vimdiff.
    pub diff_add: u32,
    pub diff_change: u32,
    pub diff_text: u32,
    /// Text on `diff_text`: the group's own fg (gruvbox: dark on yellow).
    pub diff_text_fg: u32,
    pub diff_delete: u32,
    /// Diagnostic colors for connection badges: error, warn, ok, info, hint.
    pub diag: [u32; 5],
}

impl Theme {
    pub fn from_frame(f: &Frame) -> Self {
        let dim = fg(f, &["NonText", "LineNr"]).unwrap_or(blend(f.default_fg, f.default_bg, 0.5));
        let line_nr = fg(f, &["LineNr"]).unwrap_or(dim);
        let float_bg = bg(f, &["NormalFloat"]).unwrap_or(blend(f.default_fg, f.default_bg, 0.06));
        // Comment, unless it's too close to the float background to read.
        let comment = fg(f, &["Comment"])
            .filter(|c| readable(*c, float_bg))
            .unwrap_or(blend(f.default_fg, float_bg, 0.55));
        let diff_text = bg(f, &["DiffText"]).unwrap_or(blend(0xf1fa8c, f.default_bg, 0.25));
        Self {
            comment,
            float_bg,
            float_border: fg(f, &["FloatBorder"])
                .filter(|c| readable(*c, float_bg))
                .unwrap_or(comment),
            fg: f.default_fg,
            bg: f.default_bg,
            title: fg(f, &["Title", "Directory"]).unwrap_or(f.default_fg),
            dim,
            line_nr,
            cursor_line_nr: fg(f, &["CursorLineNr"]).unwrap_or(f.default_fg),
            cursor_line: bg(f, &["CursorLine", "ColorColumn"]).unwrap_or(blend(
                f.default_fg,
                f.default_bg,
                0.08,
            )),
            visual: {
                let v = group(f, "Visual");
                let bg = bg(f, &["Visual"]).unwrap_or(blend(f.default_fg, f.default_bg, 0.25));
                (v.and_then(|a| a.fg).unwrap_or(f.default_fg), bg)
            },
            status: colors(f, &["StatusLine"]),
            status_nc: colors(f, &["StatusLineNC", "StatusLine"]),
            separator: visible_rule(
                fg(f, &["WinSeparator", "VertSplit"]).unwrap_or(line_nr),
                f.default_fg,
                f.default_bg,
            ),
            directory: fg(f, &["Directory", "Title"]).unwrap_or(f.default_fg),
            error: ink(f, &["DiagnosticError", "ErrorMsg"]).unwrap_or(0xe06c75),
            diff_add: bg(f, &["DiffAdd"]).unwrap_or(blend(0x50fa7b, f.default_bg, 0.18)),
            diff_change: bg(f, &["DiffChange"]).unwrap_or(blend(0xf1fa8c, f.default_bg, 0.10)),
            diff_text,
            diff_text_fg: fg(f, &["DiffText"])
                .filter(|c| readable(*c, diff_text))
                .unwrap_or(text_on(f.default_fg, f.default_bg, diff_text)),
            diff_delete: bg(f, &["DiffDelete"]).unwrap_or(blend(0xff5555, f.default_bg, 0.18)),
            diag: [
                ink(f, &["DiagnosticError", "ErrorMsg"]).unwrap_or(0xe06c75),
                ink(f, &["DiagnosticWarn", "WarningMsg"]).unwrap_or(0xe5c07b),
                ink(f, &["DiagnosticOk"]).unwrap_or(0x98c379),
                ink(f, &["DiagnosticInfo"]).unwrap_or(0x61afef),
                ink(f, &["DiagnosticHint"]).unwrap_or(0x56b6c2),
            ],
        }
    }

    /// A connection badge color from settings: a Diagnostic name or `#rrggbb`.
    pub fn badge_color(&self, spec: Option<&str>) -> u32 {
        match spec.map(str::to_lowercase).as_deref() {
            Some("error" | "red" | "prod") => self.diag[0],
            Some("warn" | "warning" | "yellow") => self.diag[1],
            Some("ok" | "green") => self.diag[2],
            Some("info" | "blue") => self.diag[3],
            Some("hint") => self.diag[4],
            Some(s) if s.starts_with('#') && s.len() == 7 => {
                u32::from_str_radix(&s[1..], 16).unwrap_or(self.title)
            }
            _ => self.title,
        }
    }
}

/// Mix `a` into `b` by `t` (0 = b, 1 = a), per channel.
pub fn blend(a: u32, b: u32, t: f32) -> u32 {
    let ch = |c: u32, s: u32| ((c >> s) & 0xff) as f32;
    let mix = |s: u32| ((ch(a, s) * t + ch(b, s) * (1.0 - t)).round() as u32) << s;
    mix(16) | mix(8) | mix(0)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// All zeros but Title 7 and diag 1…5.
    pub(crate) fn sample() -> Theme {
        Theme {
            fg: 0,
            bg: 0,
            title: 7,
            dim: 0,
            line_nr: 0,
            cursor_line_nr: 0,
            cursor_line: 0,
            visual: (0, 0),
            status: (0, 0),
            status_nc: (0, 0),
            separator: 0,
            directory: 0,
            error: 0,
            diff_add: 0,
            diff_change: 0,
            diff_text: 0,
            diff_text_fg: 0,
            diff_delete: 0,
            diag: [1, 2, 3, 4, 5],
            comment: 0,
            float_bg: 0,
            float_border: 0,
        }
    }

    #[test]
    fn separators_show() {
        // tokyonight-night: WinSeparator darker than Normal's bg.
        let (fg, bg) = (0xc0caf5, 0x1a1b26);
        assert_eq!(visible_rule(0x15161e, fg, bg), blend(fg, bg, 0.2));
        // gruvbox: bg3 on bg0 already shows.
        assert_eq!(visible_rule(0x665c54, 0xebdbb2, 0x282828), 0x665c54);
    }

    #[test]
    fn blend_channels() {
        assert_eq!(blend(0xffffff, 0x000000, 0.5), 0x808080);
        assert_eq!(blend(0xff0000, 0x0000ff, 1.0), 0xff0000);
        assert_eq!(blend(0xff0000, 0x0000ff, 0.0), 0x0000ff);
    }

    #[test]
    fn badge_colors() {
        let t = sample();
        assert_eq!(t.badge_color(Some("error")), 1);
        assert_eq!(t.badge_color(Some("Warn")), 2);
        assert_eq!(t.badge_color(Some("#ff8000")), 0xff8000);
        assert_eq!(t.badge_color(Some("chartreuse")), 7);
        assert_eq!(t.badge_color(None), 7);
    }

    #[test]
    fn readable_colors_from_gruvbox_like_groups() {
        use crate::grid::UiState;
        use rmpv::Value;
        let m = |kv: Vec<(&str, Value)>| {
            Value::Map(kv.into_iter().map(|(k, v)| (k.into(), v)).collect())
        };
        let mut ui = UiState::default();
        let ev = |name: &str, args: Vec<Value>| Value::Array(vec![name.into(), Value::Array(args)]);
        // A frame with gruvbox's colors: ErrorMsg is dark text on red, and
        // NonText is nearly the float background.
        ui.apply_redraw(vec![
            ev("grid_resize", vec![1.into(), 2.into(), 1.into()]),
            ev(
                "default_colors_set",
                vec![0xebdbb2.into(), 0x282828.into(), 0xff0000.into()],
            ),
            ev(
                "hl_attr_define",
                vec![
                    5.into(),
                    m(vec![
                        ("foreground", 0x282828.into()),
                        ("background", 0xfb4934.into()),
                    ]),
                ],
            ),
            ev("hl_group_set", vec!["ErrorMsg".into(), 5.into()]),
            ev("flush", vec![]),
        ]);
        let f = ui
            .apply_extra_hl(&[m(vec![
                ("Comment", m(vec![("fg", 0x928374.into())])),
                ("NormalFloat", m(vec![("bg", 0x3c3836.into())])),
                ("DiagnosticWarn", m(vec![("fg", 0xfabd2f.into())])),
                (
                    "DiffText",
                    m(vec![("fg", 0x282828.into()), ("bg", 0xfabd2f.into())]),
                ),
            ])])
            .unwrap();
        let t = Theme::from_frame(&f);
        assert_eq!(t.error, 0xfb4934, "ErrorMsg's red is its bg");
        assert_eq!(t.diag[0], 0xfb4934);
        assert_eq!(t.diag[1], 0xfabd2f, "DiagnosticWarn from the plugin");
        assert_eq!((t.comment, t.float_bg), (0x928374, 0x3c3836));
        assert!(readable(t.comment, t.float_bg));
        // A changed cell: DiffText's own dark text on its yellow.
        assert_eq!((t.diff_text, t.diff_text_fg), (0xfabd2f, 0x282828));
        // A fill without an fg: light text on yellow switches to the dark bg.
        assert_eq!(text_on(0xebdbb2, 0x282828, 0xfabd2f), 0x282828);
        assert_eq!(text_on(0xebdbb2, 0x282828, 0x32361a), 0xebdbb2);
    }
}
