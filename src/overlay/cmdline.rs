//! The cmdline: centered palette or docked on the last row.

use super::*;

impl Overlay<'_> {
    pub fn cmdline(&self) -> Option<(AnyElement, CmdGeom)> {
        let cl = self.frame.ext.cmdlines.last()?;
        let (fg, bg) = self.colors(&["NormalFloat", "Pmenu"]);
        let accent = self.fg(&["FloatTitle", "Title", "Special"]).unwrap_or(fg);
        let cursor = self.colors(&["Cursor"]);
        let cursor_color = if self.group("Cursor").is_some() {
            cursor.1
        } else {
            fg
        };

        let rows = self.frame.ext.block.len() + 1;
        let prefix = format!("{}{}{}", cl.firstc, cl.prompt, " ".repeat(cl.indent));
        let prefix_w = prefix.chars().count() as f32 * self.cw();

        // Columns the text gets: the panel's inner width, less the prefix.
        let vw = f32::from(self.vp.width);
        let center_w = (vw * 0.6).max(self.cw() * 50.0).min(vw - 32.0);
        let inner = match self.cmdline_pos {
            CmdlinePos::Center => center_w - 2.0 - 2.0 * PANEL_PAD_X,
            CmdlinePos::Bottom => vw - 2.0 * self.pad,
        };
        let avail = ((inner - prefix_w) / self.cw()).floor().max(1.0) as usize;
        // Too long to fit: scroll so the cursor stays in view, with `…`
        // marking text cut off on either side.
        let total = line_text(&cl.content).chars().count();
        let cursor = char_count_upto(&cl.content, cl.pos);
        let special = usize::from(cl.special.is_some());
        let view = scroll(total + special, cursor, avail);

        let content = slice_chars(&cl.content, view.start, view.end.min(total));
        let (before, after) = split_at(
            &content,
            byte_of(&content, cursor.saturating_sub(view.start)),
        );
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .whitespace_nowrap()
            .overflow_hidden()
            .h(self.m.cell_h)
            .child(div().text_color(hsla(accent)).child(prefix));
        if view.left {
            row = row.child(div().text_color(hsla(accent)).child("…"));
        }
        row = row.child(self.styled(&before, fg)).child(
            div()
                .w(px(2.0))
                .h(self.m.cell_h * 0.85)
                .bg(hsla(cursor_color)),
        );
        if let Some((c, _shift)) = &cl.special {
            row = row.child(div().text_color(hsla(accent)).child(c.clone()));
        }
        row = row.child(self.styled(&after, fg));
        if view.right {
            row = row.child(div().text_color(hsla(accent)).child("…"));
        }
        // Where char 0 would be, so the popupmenu lines up with scrolled text.
        let shift = (usize::from(view.left) as f32 - view.start as f32) * self.cw();

        let (mut panel, top, height, text_x) = match self.cmdline_pos {
            CmdlinePos::Center => {
                let w = center_w;
                let left = (vw - w) / 2.0;
                let top = (f32::from(self.vp.height) * 0.2).round();
                let height = rows as f32 * self.ch() + 2.0 * PANEL_PAD_Y + 2.0;
                let panel = self
                    .panel(bg, self.border())
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(w))
                    .px(px(PANEL_PAD_X))
                    .py(px(PANEL_PAD_Y));
                (panel, top, height, left + 1.0 + PANEL_PAD_X + prefix_w)
            }
            CmdlinePos::Bottom => {
                // Cover the last grid row (and grow upward for blocks), cell-aligned
                // so text sits exactly where nvim's own cmdline would.
                let grid_rows = self.frame.rows.len().max(1);
                let height = rows as f32 * self.ch();
                let top = self.pad + grid_rows as f32 * self.ch() - height;
                let (_, mbg) = self.colors(&["MsgArea", "Normal"]);
                let panel = div()
                    .absolute()
                    .left(px(0.0))
                    .right(px(0.0))
                    .top(px(top))
                    .pl(px(self.pad))
                    .bg(hsla(mbg))
                    .font(self.font.font(false, false))
                    .text_size(px(self.font.size))
                    .line_height(self.m.cell_h)
                    .text_color(hsla(self.frame.default_fg));
                (panel, top, height, self.pad + prefix_w)
            }
        };
        panel = panel.flex().flex_col();
        for line in &self.frame.ext.block {
            panel = panel.child(
                div()
                    .h(self.m.cell_h)
                    .whitespace_nowrap()
                    .child(self.styled(line, fg)),
            );
        }
        panel = panel.child(row);
        Some((
            panel.into_any_element(),
            CmdGeom {
                top,
                height,
                text_x: text_x + shift,
            },
        ))
    }
}

/// The part of a cmdline that's shown: chars `start..end`, and whether
/// there's more to the left / right (each marked with a 1-column `…`).
#[derive(Debug, PartialEq)]
pub struct View {
    pub start: usize,
    pub end: usize,
    pub left: bool,
    pub right: bool,
}

/// What `total` chars with the cursor at `cursor` show in `avail` columns.
/// The cursor keeps a few chars of context ahead of it, like 'sidescrolloff'.
pub fn scroll(total: usize, cursor: usize, avail: usize) -> View {
    // Room for the cursor bar past the last char.
    if total < avail {
        return View {
            start: 0,
            end: total,
            left: false,
            right: false,
        };
    }
    const AHEAD: usize = 8;
    // Columns for text when both markers show.
    let inner = avail.saturating_sub(2).max(1);
    let ahead = AHEAD.min(inner / 3);
    // Leftmost start that still shows the cursor plus `ahead` chars.
    let mut start = (cursor + ahead + 1).saturating_sub(inner);
    // At the far end, fill the line instead of leaving space.
    start = start.min((total + 1).saturating_sub(avail - 1));
    if start == 0 {
        // No left marker: one more column for text.
        let end = (avail - 1).min(total);
        return View {
            start: 0,
            end,
            left: false,
            right: end < total,
        };
    }
    let room = if start + (avail - 1) > total {
        avail - 1
    } else {
        inner
    };
    let end = (start + room).min(total);
    View {
        start,
        end,
        left: true,
        right: end < total,
    }
}

/// Chars `from..to` of a line, keeping each chunk's style.
fn slice_chars(line: &Line, from: usize, to: usize) -> Line {
    let (_, rest) = split_at(line, byte_of(line, from));
    split_at(&rest, byte_of(&rest, to - from)).0
}

/// The byte offset of char `n` in a line's text.
fn byte_of(line: &Line, n: usize) -> usize {
    let t = line_text(line);
    t.char_indices().nth(n).map_or(t.len(), |(b, _)| b)
}

/// Split chunks at a byte offset into the concatenated text.
pub fn split_at(line: &Line, pos: usize) -> (Line, Line) {
    let (mut before, mut after) = (Vec::new(), Vec::new());
    let mut off = 0;
    for c in line {
        let end = off + c.text.len();
        if end <= pos {
            before.push(c.clone());
        } else if off >= pos {
            after.push(c.clone());
        } else {
            let mut cut = pos - off;
            while !c.text.is_char_boundary(cut) {
                cut -= 1;
            }
            before.push(Chunk {
                text: c.text[..cut].to_string(),
                style: c.style.clone(),
            });
            after.push(Chunk {
                text: c.text[cut..].to_string(),
                style: c.style.clone(),
            });
        }
        off = end;
    }
    (before, after)
}

pub(super) fn char_count_upto(line: &Line, byte: usize) -> usize {
    let t = line_text(line);
    let mut b = byte.min(t.len());
    while !t.is_char_boundary(b) {
        b -= 1;
    }
    t[..b].chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(parts: &[(&str, u32)]) -> Line {
        parts
            .iter()
            .map(|(t, a)| Chunk {
                text: t.to_string(),
                style: ChunkStyle::Attr(*a),
            })
            .collect()
    }

    #[test]
    fn split_inside_and_between_chunks() {
        let l = line(&[("echo ", 1), ("'hé'", 2)]);
        let (b, a) = split_at(&l, 5);
        assert_eq!(
            (line_text(&b), line_text(&a)),
            ("echo ".into(), "'hé'".into())
        );
        let (b, a) = split_at(&l, 7);
        assert_eq!(
            (line_text(&b), line_text(&a)),
            ("echo 'h".into(), "é'".into())
        );
        assert_eq!(b.len(), 2);
        let (b, a) = split_at(&l, 100);
        assert_eq!(
            (line_text(&b), line_text(&a)),
            ("echo 'hé'".into(), "".into())
        );
    }

    #[test]
    fn long_cmdlines_scroll_to_the_cursor() {
        let shown = |v: &View| (v.start, v.end, v.left, v.right);
        // Fits (with room for the cursor at the end).
        assert_eq!(shown(&scroll(10, 10, 20)), (0, 10, false, false));
        // Cursor at the end of a long line: the tail, marked on the left.
        let v = scroll(100, 100, 20);
        assert_eq!(shown(&v), (82, 100, true, false));
        assert!(v.end - v.start + 1 + 1 <= 20, "text, marker and cursor fit");
        // Cursor at the start: the head, marked on the right.
        assert_eq!(shown(&scroll(100, 0, 20)), (0, 19, false, true));
        // In the middle: context ahead of the cursor, both markers.
        let v = scroll(100, 50, 20);
        assert!(
            v.left && v.right && v.start < 50 && 50 + 6 <= v.end,
            "{v:?}"
        );
        assert!(v.end - v.start + 2 <= 20);
        // Cursor always inside the view.
        for avail in [3, 5, 20, 80] {
            for cursor in 0..=120 {
                let v = scroll(120, cursor, avail);
                assert!(
                    v.start <= cursor && cursor <= v.end,
                    "{avail} {cursor} {v:?}"
                );
                let cols = v.end - v.start + usize::from(v.left) + usize::from(v.right);
                assert!(cols <= avail, "{avail} {cursor} {v:?}");
            }
        }
    }

    #[test]
    fn slices_keep_styles() {
        let l = line(&[("abc", 1), ("déf", 2)]);
        let s = slice_chars(&l, 2, 5);
        assert_eq!(line_text(&s), "cdé");
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn char_count_handles_multibyte() {
        let l = line(&[("hé!", 0)]);
        assert_eq!(char_count_upto(&l, 3), 2);
        assert_eq!(char_count_upto(&l, 2), 1); // mid-codepoint rounds down
    }
}
