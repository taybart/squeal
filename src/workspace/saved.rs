//! The saved queries pane in the workspace (`panes/saved.rs`): keeping its
//! list current, what its keys and clicks ask for, and painting it at the
//! top of the right column.

use super::{Action, Workspace};
use crate::app::App;
use crate::layout::Rect;
use crate::panes::{Focus, Outcome, Painter};
use crate::render::{hsla, CellMetrics, ResolvedFont};
use crate::theme::Theme;
use gpui::{canvas, fill, point, prelude::*, px, size, AnyElement, Bounds, Div};

impl Workspace {
    /// Follow the app: the list (saved queries changed, or the connection
    /// did), and requests to show or hide the pane or focus it.
    pub(super) fn sync_saved(&mut self, app: &mut App) {
        // Settings too: the folder comes from them, and they can load after
        // the session has named the active connection.
        let key = (app.saved_seq, app.settings_seq, app.active.clone());
        if key != self.saved_for {
            self.saved_for = key;
            let (conn, folder, list) = app.saved_list();
            self.saved.set(conn, folder, list);
        }
        match app.saved_show.take() {
            Some(true) => self.saved_open = true,
            Some(false) => {
                self.saved_open = false;
                if self.focus == Focus::Saved {
                    self.set_focus(Focus::Editor);
                }
            }
            None => {}
        }
        if std::mem::take(&mut app.focus_right) && self.saved_open {
            self.set_focus(Focus::Saved);
        }
    }

    /// What a key or click in the saved pane asked for.
    pub(super) fn apply_saved(&mut self, out: &Outcome, app: &mut App) -> Action {
        match out {
            Outcome::RunSaved(p) => app.run_saved(p),
            Outcome::OpenSaved(p) => {
                app.open_saved(p);
                self.set_focus(Focus::Editor);
            }
            Outcome::DeleteSaved(p) => app.delete_saved(p),
            Outcome::RenameSaved(p) => app.rename_saved(p),
            Outcome::SaveQuery => {
                // The statement under the editor's cursor; its name is asked for there.
                self.set_focus(Focus::Editor);
                return Action::Feed("<Cmd>Squeal savequery<CR>".into());
            }
            _ => {}
        }
        Action::None
    }

    /// The pane's canvas, with the separator down the gap column before it.
    pub(super) fn saved_element(
        &self,
        r: Rect,
        place: Div,
        font: &ResolvedFont,
        m: CellMetrics,
        pad: f32,
        t: Theme,
    ) -> AnyElement {
        let (view, font, focused) = (self.saved.clone(), font.clone(), self.focus == Focus::Saved);
        let badge = view.conn.as_deref().and_then(|c| self.badge(c, &t));
        // From the top edge; the inspector's separator carries on under it,
        // or without one, on to the bottom edge.
        let to_bottom = r.row + r.rows >= self.layout.rows;
        let rule_h = m.cell_h * r.rows as f32 + px(pad * if to_bottom { 2.0 } else { 1.0 });
        place
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, (), window, cx| {
                        let p = Painter {
                            font: &font,
                            m,
                            origin: b.origin,
                        };
                        view.paint(&p, window, cx, r.cols, r.rows, focused, &t, badge.as_ref());
                        let x = crate::render::snap(b.origin.x - m.cell_w * 0.5, window);
                        let rule = Bounds::new(point(x, b.origin.y - px(pad)), size(px(1.0), rule_h));
                        window.paint_quad(fill(rule, hsla(t.separator)));
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }
}
