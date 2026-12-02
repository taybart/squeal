//! Messages: toasts, confirm prompts, :messages history, showmode/showcmd/ruler.

use super::*;

impl Overlay<'_> {
    fn message_panel(&self, msg: &Message) -> Div {
        let (fg, bg) = self.colors(&["NormalFloat", "Pmenu"]);
        let border = if is_error(&msg.kind) {
            self.fg(&["ErrorMsg", "DiagnosticError"])
                .unwrap_or(self.border())
        } else if msg.kind == "wmsg" {
            self.fg(&["WarningMsg", "DiagnosticWarn"])
                .unwrap_or(self.border())
        } else {
            self.border()
        };
        let mut content = msg.content.clone();
        if let Some(last) = content.last_mut() {
            let trimmed = last.text.trim_end_matches('\n').len();
            last.text.truncate(trimmed);
        }
        self.panel(bg, border)
            .px(px(PANEL_PAD_X))
            .py(px(PANEL_PAD_Y / 1.5))
            .child(self.styled(&content, fg))
    }

    /// Stack of transient messages, bottom-right above the statusline.
    pub fn messages(&self, msgs: &[&Message]) -> Option<AnyElement> {
        let (confirm, rest): (Vec<&Message>, Vec<&Message>) = msgs
            .iter()
            .copied()
            .partition(|m| m.kind.starts_with("confirm"));
        if rest.is_empty() && confirm.is_empty() {
            return None;
        }
        // Above the statusline (last grid row).
        let bottom = self.grid_inset() + self.ch() + 8.0;
        let mut root = div().absolute().size_full();
        if !rest.is_empty() {
            root = root.child(
                div()
                    .absolute()
                    .right(px(12.0))
                    .bottom(px(bottom))
                    .max_w(self.vp.width * 0.6)
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(6.0))
                    .children(rest.into_iter().map(|m| self.message_panel(m))),
            );
        }
        // confirm(), :confirm, z=, inputlist(): nvim is waiting for a key, show it centered.
        if !confirm.is_empty() {
            root = root.child(
                div()
                    .absolute()
                    .top(self.vp.height * 0.3)
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.0))
                    .children(
                        confirm
                            .into_iter()
                            .map(|m| self.message_panel(m).max_w(self.vp.width * 0.7)),
                    ),
            );
        }
        Some(root.into_any_element())
    }

    /// `:messages` / `g<` output, shown until the next key.
    pub fn history(&self) -> AnyElement {
        let (fg, bg) = self.colors(&["NormalFloat", "Pmenu"]);
        let muted = self.fg(&["Comment"]).unwrap_or(fg);
        let max_lines = ((f32::from(self.vp.height) * 0.5) / self.ch()).max(3.0) as usize;
        let mut used = 0;
        let mut shown: Vec<&Message> = Vec::new();
        for m in self.frame.ext.history.iter().rev() {
            let lines = line_text(&m.content)
                .trim_end_matches('\n')
                .lines()
                .count()
                .max(1);
            if used + lines > max_lines {
                break;
            }
            used += lines;
            shown.push(m);
        }
        shown.reverse();
        let body = shown.into_iter().map(|m| {
            let base = if is_error(&m.kind) {
                self.fg(&["ErrorMsg"]).unwrap_or(fg)
            } else {
                fg
            };
            div().child(self.styled(&m.content, base))
        });
        let empty = self.frame.ext.history.is_empty();
        self.panel(bg, self.border())
            .absolute()
            .left(px(12.0))
            .right(px(12.0))
            .bottom(px(self.grid_inset() + self.ch() + 8.0))
            .px(px(PANEL_PAD_X))
            .py(px(PANEL_PAD_Y))
            .flex()
            .flex_col()
            .children(body)
            .when(empty, |d| {
                d.child(div().text_color(hsla(muted)).child("no messages"))
            })
            .child(
                div()
                    .pt(px(4.0))
                    .text_color(hsla(muted))
                    .child("press any key"),
            )
            .into_any_element()
    }

    /// showcmd / showmode / ruler, faint text right-aligned above the statusline.
    pub fn status(&self) -> Option<AnyElement> {
        let e = &self.frame.ext;
        let parts: Vec<&Line> = [&e.showcmd, &e.showmode, &e.ruler]
            .into_iter()
            .filter(|l| !line_text(l).trim().is_empty())
            .collect();
        if parts.is_empty() {
            return None;
        }
        let fg = self
            .fg(&["ModeMsg", "MsgArea"])
            .unwrap_or(self.frame.default_fg);
        Some(
            div()
                .absolute()
                // Exactly the row above the statusline, right-aligned to the grid,
                // over Normal bg so it doesn't mix with buffer text underneath.
                .right(px(self.grid_inset_right()))
                .bottom(px(self.grid_inset() + self.ch()))
                .h(self.m.cell_h)
                .px(self.m.cell_w)
                .bg(hsla(self.frame.default_bg))
                .flex()
                .flex_row()
                .gap(px(16.0))
                .font(self.font.font(false, false))
                .text_size(px(self.font.size))
                .line_height(self.m.cell_h)
                .whitespace_nowrap()
                .children(parts.into_iter().map(|l| self.styled(l, fg)))
                .into_any_element(),
        )
    }
}
