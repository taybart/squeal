//! Things drawn over the panes: an MCP approval, the connection form or the launcher (with
//! the window dimmed behind it), the right-click menu, a pane's key help
//! (`?`), and an open nvim
//! field's window.

use super::{NvimView, PAD};
use crate::panes::{painter_canvas, Painter};
use crate::render::{self, CellMetrics, ResolvedFont};
use crate::theme::Theme;
use gpui::{canvas, div, point, prelude::*, px, AnyElement, App, Window};

/// Over the whole body, painted at cell `rect`'s corner (in the editor's
/// padding), with everything behind it dimmed if `dim`.
fn float(
    font: &ResolvedFont,
    m: CellMetrics,
    rect: (usize, usize, usize, usize),
    dim: bool,
    paint: impl FnOnce(&Painter, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (x, y, _, _) = rect;
    let offset = point(px(PAD) + m.cell_w * x as f32, px(PAD) + m.cell_h * y as f32);
    div()
        .absolute()
        .left(px(0.0))
        .top(px(0.0))
        .size_full()
        .child(painter_canvas(font, m, offset, move |p, b, window, cx| {
            if dim {
                window.paint_quad(gpui::fill(b, gpui::black().opacity(0.45)));
            }
            paint(p, window, cx);
        }))
        .into_any_element()
}

impl NvimView {
    /// (the form, the open field), each if there is one. The field goes on top.
    pub(super) fn floats(
        &self,
        font: &ResolvedFont,
        m: CellMetrics,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        let Some(frame) = self.frame.clone() else {
            return (None, None);
        };
        let t = Theme::from_frame(&frame);
        let ws = &self.ws;
        // One at a time: the connection form, the variables form, saving a
        // query or the launcher (the window dimmed, it over the editor), else
        // the right-click menu or a pane's key help.
        let form = if let Some(a) = &ws.approval {
            // An MCP request waiting on you goes over everything.
            let a = a.clone();
            Some(float(font, m, a.rect, true, move |p, w, cx| {
                a.paint(p, w, cx, &t)
            }))
        } else if let Some(f) = ws.form.as_ref().filter(|f| !f.picking) {
            // Out of the way of the 1Password picker in nvim.
            let f = f.clone();
            Some(float(font, m, f.rect, true, move |p, w, cx| {
                f.paint(p, w, cx, &t)
            }))
        } else if let Some(f) = ws.vars_form.as_ref().filter(|f| !f.picking) {
            // Out of the way of nvim's picker on a choice.
            let f = f.clone();
            Some(float(font, m, f.rect, true, move |p, w, cx| {
                f.paint(p, w, cx, &t)
            }))
        } else if let Some(f) = &ws.save_form {
            let f = f.clone();
            Some(float(font, m, f.rect, true, move |p, w, cx| {
                f.paint(p, w, cx, &t)
            }))
        } else if let Some(l) = &ws.launcher {
            let l = l.clone();
            Some(float(font, m, l.rect, true, move |p, w, cx| {
                l.paint(p, w, cx, &t)
            }))
        } else if let Some(menu) = ws.menu.as_ref().filter(|mn| mn.window.is_none()) {
            // One in the inspector's window paints there.
            let menu = menu.clone();
            Some(float(font, m, menu.rect, false, move |p, w, cx| {
                menu.paint(p, w, cx, &t)
            }))
        } else if let Some(h) = &ws.help {
            let h = h.clone();
            Some(float(font, m, h.rect, false, move |p, w, cx| {
                h.paint(p, w, cx, &t)
            }))
        } else {
            None
        };

        // A grid cell open in an nvim field: nvim's window, drawn over the cell.
        let field = match ws.field_rect() {
            Some((col, row, w, h)) if self.field_grid().is_some() => {
                let font = font.clone();
                let lines = h.min(self.field_lines());
                Some(
                    div()
                        .absolute()
                        .left(px(PAD) + m.cell_w * col as f32)
                        .top(px(PAD) + m.cell_h * row as f32)
                        .w(m.cell_w * w as f32)
                        .h(m.cell_h * lines as f32)
                        .overflow_hidden()
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, (), window, cx| {
                                    let Some(g) = &frame.field else { return };
                                    render::paint_rows(
                                        &frame,
                                        &g.rows,
                                        g.cursor,
                                        &font,
                                        &m,
                                        bounds.origin,
                                        window,
                                        cx,
                                    );
                                },
                            )
                            .size_full(),
                        )
                        .into_any_element(),
                )
            }
            _ => None,
        };
        (form, field)
    }
}
