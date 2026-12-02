//! Native GPUI elements for nvim's externalized UI: cmdline, popupmenu,
//! messages, :messages history, showmode/showcmd/ruler.
//!
//! Everything is styled from the colorscheme via `hl_group_set` (Pmenu,
//! NormalFloat, FloatBorder, ErrorMsg, ...), so it follows the user's theme.
//!
//! Split by piece: `cmdline.rs`, `popupmenu.rs`, `messages.rs` (toasts,
//! confirm, :messages, showmode/showcmd/ruler). This file holds the shared
//! styling helpers.

mod cmdline;
mod messages;
mod popupmenu;

use crate::ext::{line_text, Chunk, ChunkStyle, Line, Message};
use crate::grid::{Frame, HlAttr};
use crate::render::{hsla, CellMetrics, ResolvedFont};
use gpui::{
    div, prelude::*, px, AnyElement, Div, FontStyle, FontWeight, HighlightStyle, Pixels, Size,
    StrikethroughStyle, StyledText, UnderlineStyle,
};

const MAX_PUM_ROWS: usize = 12;
const PANEL_PAD_X: f32 = 10.0;
const PANEL_PAD_Y: f32 = 6.0;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum CmdlinePos {
    /// On the last grid row, like nvim with cmdheight=0. Completion plugins
    /// that anchor to the cmdline row (blink.cmp, nvim-cmp) line up with it.
    #[default]
    Bottom,
    /// Floating panel near the top-center.
    Center,
}

impl CmdlinePos {
    /// `SQUEAL_CMDLINE` override, if set (wins over config.lua).
    pub fn from_env() -> Option<Self> {
        match std::env::var("SQUEAL_CMDLINE").as_deref() {
            Ok("bottom") => Some(Self::Bottom),
            Ok("center") => Some(Self::Center),
            _ => None,
        }
    }
}

pub struct Overlay<'a> {
    pub cmdline_pos: CmdlinePos,
    pub descriptions: &'a std::collections::HashMap<String, String>,
    pub frame: &'a Frame,
    pub font: &'a ResolvedFont,
    pub m: CellMetrics,
    pub vp: Size<Pixels>,
    /// Grid origin offset inside the window.
    pub pad: f32,
    /// (cols, rows) of the grid the overlays anchor to: nvim's in the main
    /// window, the pane window's own when you type there (`prompt_overlays`).
    pub grid: (usize, usize),
}

/// Where the cmdline panel ended up, so a cmdline popupmenu can anchor to it.
#[derive(Clone, Copy)]
pub struct CmdGeom {
    pub top: f32,
    pub height: f32,
    /// x of the first content character.
    pub text_x: f32,
}

pub fn is_error(kind: &str) -> bool {
    matches!(
        kind,
        "emsg" | "echoerr" | "lua_error" | "rpc_error" | "shell_err"
    )
}

impl Overlay<'_> {
    fn cw(&self) -> f32 {
        f32::from(self.m.cell_w)
    }
    fn ch(&self) -> f32 {
        f32::from(self.m.cell_h)
    }

    /// Distance from the window bottom to the grid bottom. The grid rarely
    /// fills the window exactly, so anchor to the grid, not the window.
    fn grid_inset(&self) -> f32 {
        let grid_bottom = self.pad + self.grid.1 as f32 * self.ch();
        (f32::from(self.vp.height) - grid_bottom).max(0.0)
    }

    /// Distance from the window right edge to the grid's right edge.
    fn grid_inset_right(&self) -> f32 {
        (f32::from(self.vp.width) - (self.pad + self.grid.0 as f32 * self.cw())).max(0.0)
    }

    fn attr(&self, id: u32) -> HlAttr {
        self.frame.hl.get(&id).copied().unwrap_or_default()
    }

    fn group(&self, name: &str) -> Option<HlAttr> {
        self.frame.ext.hl_groups.get(name).map(|id| self.attr(*id))
    }

    /// (fg, bg) of the first group in `names` that's defined, else Normal.
    fn colors(&self, names: &[&str]) -> (u32, u32) {
        let (dfg, dbg) = (self.frame.default_fg, self.frame.default_bg);
        for n in names {
            if let Some(a) = self.group(n) {
                let (mut fg, mut bg) = (a.fg.unwrap_or(dfg), a.bg.unwrap_or(dbg));
                if a.reverse {
                    std::mem::swap(&mut fg, &mut bg);
                }
                return (fg, bg);
            }
        }
        (dfg, dbg)
    }

    fn fg(&self, names: &[&str]) -> Option<u32> {
        names.iter().find_map(|n| self.group(n).and_then(|a| a.fg))
    }

    fn chunk_attr(&self, c: &Chunk) -> HlAttr {
        match c.style {
            ChunkStyle::Attr(id) => self.attr(id),
            ChunkStyle::Inline(a) => a,
        }
    }

    fn styled(&self, line: &Line, base_fg: u32) -> StyledText {
        let mut text = String::new();
        let mut hl = Vec::with_capacity(line.len());
        for c in line {
            let a = self.chunk_attr(c);
            let start = text.len();
            text.push_str(&c.text);
            let (mut fg, mut bg) = (a.fg.unwrap_or(base_fg), a.bg);
            if a.reverse {
                let b = bg.unwrap_or(self.frame.default_bg);
                bg = Some(fg);
                fg = b;
            }
            hl.push((
                start..text.len(),
                HighlightStyle {
                    color: Some(hsla(fg)),
                    background_color: bg.map(hsla),
                    font_weight: a.bold.then_some(FontWeight::BOLD),
                    font_style: a.italic.then_some(FontStyle::Italic),
                    underline: (a.underline || a.undercurl).then(|| UnderlineStyle {
                        thickness: px(1.0),
                        color: a.sp.map(hsla),
                        wavy: a.undercurl,
                    }),
                    strikethrough: a.strikethrough.then(|| StrikethroughStyle {
                        thickness: px(1.0),
                        color: None,
                    }),
                    fade_out: None,
                },
            ));
        }
        StyledText::new(text).with_highlights(hl)
    }

    fn panel(&self, bg: u32, border: u32) -> Div {
        div()
            .bg(hsla(bg))
            .border_1()
            .border_color(hsla(border))
            .rounded(px(6.0))
            .shadow_lg()
            .font(self.font.font(false, false))
            .text_size(px(self.font.size))
            .line_height(self.m.cell_h)
            .text_color(hsla(self.frame.default_fg))
    }

    fn border(&self) -> u32 {
        self.fg(&["FloatBorder", "WinSeparator"])
            .unwrap_or(self.colors(&["Comment"]).0)
    }
}

/// For the UI: does this cmdline count as active (hides the grid cursor)?
pub fn cmdline_active(frame: &Frame) -> bool {
    !frame.ext.cmdlines.is_empty()
}
