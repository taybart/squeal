//! Painting the grid.
//!
//! Each row is split into segments of single-width cells; a segment is shaped
//! as one line with a `TextRun` per highlight, and `force_width = cell_w` snaps
//! glyphs to the grid. Wide chars (CJK, some emoji) are shaped on their own.
//!
//! No custom shaping cache: GPUI's `LineLayoutCache` already reuses a layout
//! from the previous frame when (text, runs, size) match, so rows nvim didn't
//! touch cost a hash lookup, not a CoreText call.

use crate::grid::{CursorShape, Frame, HlAttr};
use gpui::{
    fill, point, px, rgb, size, App, Bounds, Font, FontFallbacks, FontFeatures, FontStyle,
    FontWeight, Hsla, Pixels, Point, StrikethroughStyle, TextRun, UnderlineStyle, Window,
};

/// Font request as written in 'guifont' / SQUEAL_FONT, before checking
/// what's installed.
#[derive(Clone, PartialEq, Debug)]
pub struct FontSpec {
    pub families: Vec<String>,
    pub size: f32,
}

impl FontSpec {
    /// Parse nvim 'guifont' syntax: `Family Name:h14:b,Fallback:h12`.
    /// `_` and `\ ` mean space. Size comes from the first entry that has one.
    pub fn parse(s: &str) -> Self {
        let mut families = Vec::new();
        let mut size = None;
        for entry in s.split(',') {
            let mut parts = entry.trim().split(':');
            let family = parts
                .next()
                .unwrap_or_default()
                .replace("\\ ", " ")
                .replace('_', " ")
                .trim()
                .to_string();
            if size.is_none() {
                size = parts.find_map(|p| p.strip_prefix('h').and_then(|n| n.parse::<f32>().ok()));
            }
            if !family.is_empty() {
                families.push(family);
            }
        }
        Self {
            families,
            size: size.unwrap_or(13.0),
        }
    }

    /// Pick the first installed family; the remaining installed ones plus a
    /// Nerd Font (if any is installed) become fallbacks for missing glyphs.
    pub fn resolve(&self, installed: &[String]) -> ResolvedFont {
        let find = |want: &str| find_family(want, installed);
        let mut found: Vec<String> = Vec::new();
        for f in self.families.iter().filter_map(|f| find(f)) {
            if !found.contains(&f) {
                found.push(f);
            }
        }
        let nerd = installed
            .iter()
            .find(|f| f.contains("Symbols Nerd Font Mono"))
            .or_else(|| {
                installed
                    .iter()
                    .find(|f| f.contains("Nerd Font Mono") || f.ends_with(" NFM"))
            })
            .cloned();
        if found.is_empty() {
            found.push("Menlo".into());
        }
        let family = found.remove(0);
        let mut fallbacks = found;
        if let Some(n) = nerd {
            if n != family && !fallbacks.contains(&n) {
                fallbacks.push(n);
            }
        }
        ResolvedFont {
            family,
            fallbacks: FontFallbacks::from_fonts(fallbacks),
            size: self.size,
            ligatures: false,
        }
    }
}

/// Ignore case, spaces, `-` and `_`: "jetbrains mono" == "JetBrainsMono".
fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_'))
        .flat_map(char::to_lowercase)
        .collect()
}

/// Match a requested family against installed ones: exact (normalized) first,
/// else a prefix, so `JetBrainsMono` finds `JetBrainsMono Nerd Font Mono`.
/// Among prefix matches prefer a `… Mono`/`NFM` variant (icons stay one cell),
/// else the shortest name; never a proportional `Propo` variant.
fn find_family(want: &str, installed: &[String]) -> Option<String> {
    let want = match norm(want).as_str() {
        "monospace" | "mono" => "menlo".to_string(),
        w => w.to_string(),
    };
    if want.is_empty() {
        return None;
    }
    if let Some(f) = installed.iter().find(|f| norm(f) == want) {
        return Some(f.clone());
    }
    let mut prefixed: Vec<&String> = installed
        .iter()
        .filter(|f| !f.starts_with('.') && !norm(f).contains("propo") && norm(f).starts_with(&want))
        .collect();
    prefixed.sort_by_key(|f| {
        (
            !(norm(f).ends_with("mono") || norm(f).ends_with("nfm")),
            f.len(),
        )
    });
    prefixed.first().map(|f| f.to_string())
}

#[derive(Clone, Debug)]
pub struct ResolvedFont {
    pub family: String,
    pub fallbacks: FontFallbacks,
    pub size: f32,
    /// `calt` on. Grid text is snapped to cells by glyph count (gpui's
    /// `force_width`), so this only lines up with fonts whose ligatures keep
    /// one glyph per char (Fira Code, JetBrains Mono, Cascadia, Iosevka).
    /// Fonts that merge `->` into a single glyph shift the rest of the run.
    pub ligatures: bool,
}

impl ResolvedFont {
    pub fn font(&self, bold: bool, italic: bool) -> Font {
        Font {
            family: self.family.clone().into(),
            features: if self.ligatures {
                FontFeatures::default()
            } else {
                FontFeatures::disable_ligatures()
            },
            fallbacks: Some(self.fallbacks.clone()),
            weight: if bold {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            },
            style: if italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CellMetrics {
    pub cell_w: Pixels,
    pub cell_h: Pixels,
    pub font_size: Pixels,
}

impl CellMetrics {
    pub fn measure(spec: &ResolvedFont, linespace: i64, window: &Window) -> Self {
        let ts = window.text_system();
        let font_size = px(spec.size);
        let id = ts.resolve_font(&spec.font(false, false));
        let cell_w = ts
            .advance(id, font_size, 'm')
            .map(|s| s.width)
            .unwrap_or(font_size * 0.6);
        let ascent = f32::from(ts.ascent(id, font_size));
        let descent = f32::from(ts.descent(id, font_size)).abs();
        let cell_h = px((ascent + descent).ceil() + linespace as f32);
        Self {
            cell_w,
            cell_h,
            font_size,
        }
    }
}

struct Style {
    fg: u32,
    bg: u32,
    sp: u32,
    attr: HlAttr,
}

fn style(frame: &Frame, hl: u32) -> Style {
    let attr = frame.hl.get(&hl).copied().unwrap_or_default();
    let mut fg = attr.fg.unwrap_or(frame.default_fg);
    let mut bg = attr.bg.unwrap_or(frame.default_bg);
    if attr.reverse {
        std::mem::swap(&mut fg, &mut bg);
    }
    Style {
        fg,
        bg,
        sp: attr.sp.unwrap_or(frame.default_sp),
        attr,
    }
}

/// `v` rounded to a whole device pixel. A 1px line on a fractional edge
/// (cell sizes rarely are whole) blurs across two pixels and looks faint
/// or broken.
pub fn snap(v: gpui::Pixels, window: &gpui::Window) -> gpui::Pixels {
    snap_at(v, window.scale_factor())
}

/// `snap` with the window's scale factor already in hand.
pub fn snap_at(v: gpui::Pixels, scale: f32) -> gpui::Pixels {
    gpui::px((f32::from(v) * scale).round() / scale)
}

pub fn hsla(c: u32) -> Hsla {
    rgb(c).into()
}

fn text_run(spec: &ResolvedFont, s: &Style, len: usize, color: u32) -> TextRun {
    TextRun {
        len,
        font: spec.font(s.attr.bold, s.attr.italic),
        color: hsla(color),
        background_color: None,
        underline: (s.attr.underline || s.attr.undercurl).then(|| UnderlineStyle {
            thickness: px(1.0),
            color: Some(hsla(if s.attr.sp.is_some() { s.sp } else { s.fg })),
            wavy: s.attr.undercurl,
        }),
        strikethrough: s.attr.strikethrough.then(|| StrikethroughStyle {
            thickness: px(1.0),
            color: Some(hsla(s.fg)),
        }),
    }
}

fn decorated(s: &Style) -> bool {
    s.attr.underline || s.attr.undercurl || s.attr.strikethrough
}

struct Segment {
    start_col: usize,
    text: String,
    runs: Vec<TextRun>,
    last_hl: Option<u32>,
    visible: bool,
}

impl Segment {
    fn new(start_col: usize) -> Self {
        Self {
            start_col,
            text: String::new(),
            runs: Vec::new(),
            last_hl: None,
            visible: false,
        }
    }
}

pub fn paint_grid(
    frame: &Frame,
    spec: &ResolvedFont,
    m: &CellMetrics,
    origin: Point<Pixels>,
    show_cursor: bool,
    window: &mut Window,
    cx: &mut App,
) {
    paint_rows(
        frame,
        &frame.rows,
        show_cursor.then_some(frame.cursor),
        spec,
        m,
        origin,
        window,
        cx,
    );
}

/// Paint `rows` (the screen, or a field's own grid) with the frame's
/// highlights and mode, and the cursor at `cursor` if given.
#[allow(clippy::too_many_arguments)]
pub fn paint_rows(
    frame: &Frame,
    rows: &[std::sync::Arc<crate::grid::Row>],
    cursor: Option<(usize, usize)>,
    spec: &ResolvedFont,
    m: &CellMetrics,
    origin: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let (cw, ch) = (m.cell_w, m.cell_h);
    let cell_origin =
        |row: usize, col: usize| point(origin.x + cw * col as f32, origin.y + ch * row as f32);

    let flush = |seg: &mut Segment, row: usize, window: &mut Window, cx: &mut App| {
        if seg.visible && !seg.text.is_empty() {
            let text = std::mem::take(&mut seg.text);
            let line =
                window
                    .text_system()
                    .shape_line(text.into(), m.font_size, &seg.runs, Some(cw));
            line.paint(cell_origin(row, seg.start_col), ch, window, cx)
                .ok();
        }
    };

    for (r, row) in rows.iter().enumerate() {
        let cells = &row.cells;

        // Backgrounds: merge adjacent cells with the same non-default bg.
        let mut c = 0;
        while c < cells.len() {
            let bg = style(frame, cells[c].hl).bg;
            let start = c;
            while c < cells.len() && style(frame, cells[c].hl).bg == bg {
                c += 1;
            }
            if bg != frame.default_bg {
                window.paint_quad(fill(
                    Bounds::new(cell_origin(r, start), size(cw * (c - start) as f32, ch)),
                    hsla(bg),
                ));
            }
        }

        // Text.
        let mut seg = Segment::new(0);
        for (c, cell) in cells.iter().enumerate() {
            if cell.text.is_empty() {
                continue; // right half of a wide char
            }
            let s = style(frame, cell.hl);
            let wide = cells.get(c + 1).is_some_and(|n| n.text.is_empty());
            if wide {
                flush(&mut seg, r, window, cx);
                let run = text_run(spec, &s, cell.text.len(), s.fg);
                let line = window.text_system().shape_line(
                    cell.text.clone().into(),
                    m.font_size,
                    &[run],
                    None,
                );
                line.paint(cell_origin(r, c), ch, window, cx).ok();
                seg = Segment::new(c + 2);
                continue;
            }
            seg.visible |= cell.text != " " || decorated(&s);
            seg.text.push_str(&cell.text);
            match (seg.last_hl, seg.runs.last_mut()) {
                (Some(h), Some(run)) if h == cell.hl => run.len += cell.text.len(),
                _ => {
                    seg.runs.push(text_run(spec, &s, cell.text.len(), s.fg));
                    seg.last_hl = Some(cell.hl);
                }
            }
        }
        flush(&mut seg, r, window, cx);
    }

    if let Some(at) = cursor {
        paint_cursor(frame, rows, at, spec, m, origin, window, cx);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_cursor(
    frame: &Frame,
    rows: &[std::sync::Arc<crate::grid::Row>],
    (row, col): (usize, usize),
    spec: &ResolvedFont,
    m: &CellMetrics,
    origin: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    if frame.busy {
        return;
    }
    let Some(cells) = rows.get(row).map(|r| &r.cells) else {
        return;
    };
    let Some(cell) = cells.get(col) else { return };
    let (cw, ch) = (m.cell_w, m.cell_h);
    let width_cells = if cells.get(col + 1).is_some_and(|n| n.text.is_empty()) {
        2.0
    } else {
        1.0
    };
    let at = point(origin.x + cw * col as f32, origin.y + ch * row as f32);

    let s = style(frame, cell.hl);
    let (mut cur_fg, mut cur_bg) = (s.bg, s.fg);
    if frame.mode.attr_id != 0 {
        if let Some(a) = frame.hl.get(&frame.mode.attr_id) {
            cur_fg = a.fg.unwrap_or(s.bg);
            cur_bg = a.bg.unwrap_or(s.fg);
            if a.reverse {
                std::mem::swap(&mut cur_fg, &mut cur_bg);
            }
        }
    }
    let pct = frame.mode.cell_percentage.clamp(1, 100) as f32 / 100.0;
    match frame.mode.shape {
        CursorShape::Block => {
            window.paint_quad(fill(
                Bounds::new(at, size(cw * width_cells, ch)),
                hsla(cur_bg),
            ));
            if !cell.text.trim().is_empty() {
                let run = text_run(spec, &s, cell.text.len(), cur_fg);
                let line = window.text_system().shape_line(
                    cell.text.clone().into(),
                    m.font_size,
                    &[run],
                    None,
                );
                line.paint(at, ch, window, cx).ok();
            }
        }
        CursorShape::Vertical => {
            let w = (cw * pct).max(px(1.0));
            window.paint_quad(fill(Bounds::new(at, size(w, ch)), hsla(cur_bg)));
        }
        CursorShape::Horizontal => {
            let h = (ch * pct).max(px(1.0));
            window.paint_quad(fill(
                Bounds::new(point(at.x, at.y + ch - h), size(cw * width_cells, h)),
                hsla(cur_bg),
            ));
        }
    }
}

pub fn paint_hud(
    text: &str,
    spec: &ResolvedFont,
    m: &CellMetrics,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let font_size = m.font_size * 0.85;
    let run = TextRun {
        len: text.len(),
        font: spec.font(false, false),
        color: hsla(0xffffff),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text.to_string().into(), font_size, &[run], None);
    let w = line.width + px(12.0);
    let h = m.cell_h + px(4.0);
    let at = point(
        bounds.origin.x + bounds.size.width - w - px(8.0),
        bounds.origin.y + px(8.0),
    );
    window.paint_quad(fill(Bounds::new(at, size(w, h)), gpui::rgba(0x000000c0)));
    line.paint(point(at.x + px(6.0), at.y + px(2.0)), m.cell_h, window, cx)
        .ok();
}

#[cfg(test)]
mod tests {
    use super::FontSpec;

    #[test]
    fn guifont_parsing() {
        let f = FontSpec::parse("JetBrainsMono_Nerd_Font:h14:b,Menlo:h12");
        assert_eq!(f.families, vec!["JetBrainsMono Nerd Font", "Menlo"]);
        assert_eq!(f.size, 14.0);
        let f = FontSpec::parse("SF\\ Mono:h12.5");
        assert_eq!(f.families, vec!["SF Mono"]);
        assert_eq!(f.size, 12.5);
        assert_eq!(FontSpec::parse("Menlo").size, 13.0);
    }

    #[test]
    fn resolve_skips_missing_and_adds_nerd_fallback() {
        let installed: Vec<String> = ["Menlo", "Monaco", "JetBrainsMono NFM", ".SystemUIFont"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        // nvim 0.12's default guifont: SF Mono isn't an installed family.
        let r = FontSpec::parse("SF Mono,Menlo,Monaco,Courier New,monospace").resolve(&installed);
        assert_eq!(r.family, "Menlo");
        assert_eq!(
            *r.fallbacks.0,
            vec!["Monaco".to_string(), "JetBrainsMono NFM".to_string()]
        );
        let r = FontSpec::parse("Nope").resolve(&installed);
        assert_eq!(r.family, "Menlo");
    }

    #[test]
    fn loose_family_names() {
        let installed: Vec<String> = [
            "JetBrainsMono Nerd Font",
            "JetBrainsMono Nerd Font Propo",
            "JetBrainsMono Nerd Font Mono",
            "JetBrains Mono",
            "Menlo",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let fam = |s: &str| FontSpec::parse(s).resolve(&installed).family;
        assert_eq!(fam("jetbrains mono"), "JetBrains Mono"); // exact beats prefix
        assert_eq!(fam("JetBrainsMono Nerd"), "JetBrainsMono Nerd Font Mono");
        assert_eq!(fam("monospace"), "Menlo");
        let only_nerd: Vec<String> = installed[..2].to_vec();
        assert_eq!(
            FontSpec::parse("JetBrainsMono").resolve(&only_nerd).family,
            "JetBrainsMono Nerd Font"
        );
    }
}
