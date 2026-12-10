//! Native panes next to the nvim grid: the table explorer and the results
//! grid. They paint on the same cell grid as nvim (same font and metrics)
//! with colors from the colorscheme, so they read as nvim windows. Keys
//! arrive in nvim notation (`j`, `<C-d>`, `<C-w>`) from `keys::to_nvim`.

pub mod explorer;
pub mod help;
pub mod results;
pub mod saved;

use crate::db::{Edit, TableRef};
use crate::render::{hsla, CellMetrics, ResolvedFont};
use crate::theme::Theme;
use gpui::{fill, point, px, size, App, Bounds, Pixels, Point, TextRun, Window};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Editor,
    Results,
    Explorer,
    /// Saved queries, on the right.
    Saved,
}

/// A pane that can be hidden, or live in its own window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pane {
    Explorer,
    Results,
    Inspector,
}

impl Pane {
    pub const ALL: [Pane; 3] = [Pane::Explorer, Pane::Results, Pane::Inspector];

    /// Where keys go while it's in front (the inspector follows the grid).
    pub fn focus(self) -> Focus {
        match self {
            Pane::Explorer => Focus::Explorer,
            Pane::Results | Pane::Inspector => Focus::Results,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Pane::Explorer => "explorer",
            Pane::Results => "results",
            Pane::Inspector => "inspector",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Pane::Explorer => "Explorer",
            Pane::Results => "Results",
            Pane::Inspector => "Inspector",
        }
    }
}

/// What a key in a pane asks the app to do.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Handled,
    /// Not a pane key; ignore it.
    Ignored,
    Focus(Focus),
    /// Copy to the clipboard and nvim's unnamed register.
    Yank(String),
    Select(TableRef),
    Describe(TableRef),
    /// Load a table's columns and indexes for the explorer tree.
    Expand(TableRef),
    /// Hide the pane.
    Close,
    /// `<C-w>T`: pop the pane out into its own window, or dock it back.
    ToggleWindow,
    /// `<C-w>z`: fill the main window with the pane, or put it back.
    Zoom,
    /// `<C-w><Space>`: label the windows and panes to jump to one.
    PickWindow,
    /// Wants the clipboard's text (`p`).
    Paste,
    /// Show a message in nvim's message area.
    Notify(String),
    /// Open a cell's value in an nvim buffer; `:w` sends it back by `id`
    /// (empty id: read-only view).
    EditInNvim {
        id: String,
        text: String,
        filetype: String,
    },
    Save {
        table: TableRef,
        edits: Vec<Edit>,
    },
    /// Open the connection launcher.
    ShowConnections,
    /// Saved queries: run one, open it to edit, delete it (asks first), or
    /// save the editor's statement under a name.
    RunSaved(std::path::PathBuf),
    OpenSaved(std::path::PathBuf),
    DeleteSaved(std::path::PathBuf),
    RenameSaved(std::path::PathBuf),
    SaveQuery,
    /// Edit in an nvim field drawn over the cell (or its value in the
    /// inspector); it comes back through `ResultsView::field_done` with the
    /// same `id`. `max_height` > 1: the value wraps, and the field grows
    /// to that many lines as it gets longer.
    OpenField {
        id: String,
        text: String,
        width: usize,
        start: &'static str,
        max_height: usize,
    },
}

/// The key after `<C-w>` in a pane: `T` pops it out (or docks it, like
/// vim's "break out into a tab"), `z` zooms it (like tmux), `<Space>`
/// picks a window, the rest are window motions.
pub fn window_key(key: &str, from: Focus) -> Outcome {
    match key {
        "T" => return Outcome::ToggleWindow,
        "z" => return Outcome::Zoom,
        " " | "<C-Space>" => return Outcome::PickWindow,
        _ => {}
    }
    window_motion(key, from).map_or(Outcome::Handled, Outcome::Focus)
}

/// `<C-w>` window motions shared by every pane: where they go from `from`.
pub fn window_motion(key: &str, from: Focus) -> Option<Focus> {
    use Focus::*;
    Some(match (key, from) {
        ("h" | "<C-h>" | "<Left>", Results) => Explorer,
        ("l" | "<C-l>" | "<Right>", Explorer) => Editor,
        ("k" | "<C-k>" | "<Up>", Results) => Editor,
        ("j" | "<C-j>" | "<Down>", Explorer) => Results,
        ("w" | "<C-w>" | "p", Results) => Editor,
        ("w" | "<C-w>" | "p", Explorer) => Editor,
        ("h" | "<C-h>" | "<Left>" | "w" | "<C-w>" | "p", Saved) => Editor,
        ("j" | "<C-j>" | "<Down>", Saved) => Results,
        _ => return None,
    })
}

/// Paints text and fills on a cell grid starting at `origin`.
pub struct Painter<'a> {
    pub font: &'a ResolvedFont,
    pub m: CellMetrics,
    pub origin: Point<Pixels>,
}

/// A full-size canvas whose `paint` gets a `Painter` at the canvas origin
/// plus `offset`, and the canvas bounds.
pub fn painter_canvas(
    font: &ResolvedFont,
    m: CellMetrics,
    offset: Point<Pixels>,
    paint: impl FnOnce(&Painter, Bounds<Pixels>, &mut Window, &mut App) + 'static,
) -> gpui::Canvas<()> {
    use gpui::Styled;
    let font = font.clone();
    gpui::canvas(
        |_, _, _| (),
        move |b, (), window, cx| {
            let p = Painter {
                font: &font,
                m,
                origin: b.origin + offset,
            };
            paint(&p, b, window, cx);
        },
    )
    .size_full()
}

/// `place` filled with a `painter_canvas` at its origin.
pub fn painted(
    place: gpui::Div,
    font: &ResolvedFont,
    m: CellMetrics,
    paint: impl FnOnce(&Painter, Bounds<Pixels>, &mut Window, &mut App) + 'static,
) -> gpui::AnyElement {
    use gpui::{IntoElement, ParentElement};
    place
        .child(painter_canvas(font, m, Point::default(), paint))
        .into_any_element()
}

#[derive(Clone, Copy, Default)]
pub struct TextStyle {
    pub fg: u32,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub underline: bool,
}

impl TextStyle {
    pub fn fg(fg: u32) -> Self {
        Self {
            fg,
            ..Default::default()
        }
    }

    pub fn bold(fg: u32) -> Self {
        Self {
            fg,
            bold: true,
            ..Default::default()
        }
    }
}

impl Painter<'_> {
    pub fn at(&self, row: usize, col: usize) -> Point<Pixels> {
        point(
            self.origin.x + self.m.cell_w * col as f32,
            self.origin.y + self.m.cell_h * row as f32,
        )
    }

    pub fn fill(&self, window: &mut Window, row: usize, col: usize, cols: usize, color: u32) {
        if cols == 0 {
            return;
        }
        let b = Bounds::new(
            self.at(row, col),
            size(self.m.cell_w * cols as f32, self.m.cell_h),
        );
        window.paint_quad(fill(b, hsla(color)));
    }

    /// A small rounded box behind the glyph in cell `col`, half a cell
    /// wider on each side, so the glyph sits in its middle.
    pub fn glyph_box(&self, window: &mut Window, row: usize, col: usize, color: u32) {
        let p = self.at(row, col);
        let b = Bounds::new(
            point(p.x - self.m.cell_w * 0.5, p.y),
            size(self.m.cell_w * 2.0, self.m.cell_h),
        );
        window.paint_quad(fill(b, hsla(color)).corner_radii(px(3.0)));
    }

    /// One line of text, snapped to cells.
    pub fn text(
        &self,
        window: &mut Window,
        cx: &mut App,
        row: usize,
        col: usize,
        s: &str,
        st: TextStyle,
    ) {
        if s.trim().is_empty() {
            return;
        }
        let run = TextRun {
            len: s.len(),
            font: self.font.font(st.bold, st.italic),
            color: hsla(st.fg),
            background_color: None,
            underline: st.underline.then(|| gpui::UnderlineStyle {
                thickness: px(1.0),
                color: Some(hsla(st.fg)),
                wavy: false,
            }),
            strikethrough: st.strike.then(|| gpui::StrikethroughStyle {
                thickness: px(1.0),
                color: Some(hsla(st.fg)),
            }),
        };
        let line = window.text_system().shape_line(
            s.to_string().into(),
            self.m.font_size,
            &[run],
            Some(self.m.cell_w),
        );
        line.paint(self.at(row, col), self.m.cell_h, window, cx)
            .ok();
    }

    /// A 1px vertical rule through the middle of cell `col`'s left edge.
    pub fn vrule(&self, window: &mut Window, col: usize, row: usize, rows: usize, color: u32) {
        let p = self.at(row, col);
        let b = Bounds::new(
            point(p.x - px(0.5), p.y),
            size(px(1.0), self.m.cell_h * rows as f32),
        );
        window.paint_quad(fill(b, hsla(color)));
    }

    /// An nvim-style statusline across `cols` cells: `prefix` (a mode), then the connection `badge` (label,
    /// color) drawn as a colored block, then `left`; `right` on the right.
    #[allow(clippy::too_many_arguments)]
    pub fn status(
        &self,
        window: &mut Window,
        cx: &mut App,
        row: usize,
        cols: usize,
        prefix: &str,
        badge: Option<&Badge>,
        left: &str,
        right: &str,
        focused: bool,
        t: &Theme,
    ) {
        let (fg, bg) = if focused { t.status } else { t.status_nc };
        self.fill(window, row, 0, cols, bg);
        let style = TextStyle {
            fg,
            bold: focused,
            ..Default::default()
        };
        let mut x = 1;
        let prefix = clip(prefix, cols.saturating_sub(x + 1));
        self.text(window, cx, row, x, &prefix, style);
        x += prefix.chars().count();
        if let Some(b) = badge {
            let label = format!(" {} ", clip(&b.label, 12));
            let w = label.chars().count();
            if x + w + 1 < cols {
                self.fill(window, row, x, w, b.color);
                self.text(
                    window,
                    cx,
                    row,
                    x,
                    &label,
                    TextStyle {
                        fg: t.bg,
                        bold: true,
                        ..Default::default()
                    },
                );
                x += w + 1;
            }
        }
        let left = clip(left, cols.saturating_sub(x + 1));
        self.text(window, cx, row, x, &left, style);
        x += left.chars().count();
        let rw = right.chars().count();
        if rw + x + 2 < cols {
            self.text(window, cx, row, cols - rw - 1, right, TextStyle::fg(fg));
        }
    }
}

/// A connection's badge (`label = 'PROD'` in config.lua), color resolved.
#[derive(Clone, Debug, PartialEq)]
pub struct Badge {
    pub label: String,
    pub color: u32,
}

/// Fit to `w` cells, ending in `…` when cut. Newlines and tabs become one cell.
pub fn clip(s: &str, w: usize) -> String {
    // Only the first `w + 1` chars matter: a cell may hold megabytes.
    let mut chars = s.chars().map(|c| match c {
        '\n' => '↵',
        '\t' | '\r' => ' ',
        c => c,
    });
    let mut out: String = chars.by_ref().take(w).collect();
    if chars.next().is_some() {
        if w == 0 {
            return String::new();
        }
        out.pop();
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipping() {
        assert_eq!(clip("hello", 10), "hello");
        assert_eq!(clip("hello", 4), "hel…");
        assert_eq!(clip("a\nb\tc", 10), "a↵b c");
        assert_eq!(clip("x", 0), "");
    }

    #[test]
    fn window_motions() {
        assert_eq!(window_motion("k", Focus::Results), Some(Focus::Editor));
        assert_eq!(window_motion("h", Focus::Results), Some(Focus::Explorer));
        assert_eq!(window_motion("l", Focus::Explorer), Some(Focus::Editor));
        assert_eq!(window_motion("k", Focus::Explorer), None);
    }
}
