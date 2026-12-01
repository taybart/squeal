//! The cmdline: centered palette or docked on the last row.

use super::*;

impl Overlay<'_> {
    pub fn cmdline(&self) -> Option<(AnyElement, CmdGeom)> {
        let cl = self.frame.ext.cmdlines.last()?;
        let (fg, bg) = self.colors(&["NormalFloat", "Pmenu"]);
        let accent = self.fg(&["FloatTitle", "Title", "Special"]).unwrap_or(fg);
        let cursor = self.colors(&["Cursor"]);
        let cursor_color = if self.group("Cursor").is_some() { cursor.1 } else { fg };

        let rows = self.frame.ext.block.len() + 1;
        let prefix = format!("{}{}{}", cl.firstc, cl.prompt, " ".repeat(cl.indent));
        let prefix_w = prefix.chars().count() as f32 * self.cw();

        let (before, after) = split_at(&cl.content, cl.pos);
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .whitespace_nowrap()
            .overflow_hidden()
            .h(self.m.cell_h)
            .child(div().text_color(hsla(accent)).child(prefix))
            .child(self.styled(&before, fg))
            .child(div().w(px(2.0)).h(self.m.cell_h * 0.85).bg(hsla(cursor_color)));
        if let Some((c, _shift)) = &cl.special {
            row = row.child(div().text_color(hsla(accent)).child(c.clone()));
        }
        row = row.child(self.styled(&after, fg));

        let (mut panel, top, height, text_x) = match self.cmdline_pos {
            CmdlinePos::Center => {
                let vw = f32::from(self.vp.width);
                let w = (vw * 0.6).max(self.cw() * 50.0).min(vw - 32.0);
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
            panel = panel.child(div().h(self.m.cell_h).whitespace_nowrap().child(self.styled(line, fg)));
        }
        panel = panel.child(row);
        Some((panel.into_any_element(), CmdGeom { top, height, text_x }))
    }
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
            before.push(Chunk { text: c.text[..cut].to_string(), style: c.style.clone() });
            after.push(Chunk { text: c.text[cut..].to_string(), style: c.style.clone() });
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
        parts.iter().map(|(t, a)| Chunk { text: t.to_string(), style: ChunkStyle::Attr(*a) }).collect()
    }

    #[test]
    fn split_inside_and_between_chunks() {
        let l = line(&[("echo ", 1), ("'hé'", 2)]);
        let (b, a) = split_at(&l, 5);
        assert_eq!((line_text(&b), line_text(&a)), ("echo ".into(), "'hé'".into()));
        let (b, a) = split_at(&l, 7);
        assert_eq!((line_text(&b), line_text(&a)), ("echo 'h".into(), "é'".into()));
        assert_eq!(b.len(), 2);
        let (b, a) = split_at(&l, 100);
        assert_eq!((line_text(&b), line_text(&a)), ("echo 'hé'".into(), "".into()));
    }

    #[test]
    fn char_count_handles_multibyte() {
        let l = line(&[("hé!", 0)]);
        assert_eq!(char_count_upto(&l, 3), 2);
        assert_eq!(char_count_upto(&l, 2), 1); // mid-codepoint rounds down
    }
}
