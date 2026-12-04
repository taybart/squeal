//! The docked panes as canvas elements over the window's cell grid: the tab
//! bar, explorer, inspector, saved queries and results, with the separators
//! and invisible resize handles between them.

use super::Workspace;
use crate::layout::Rect;
use crate::panes::{Focus, Painter};
use crate::render::{hsla, CellMetrics, ResolvedFont};
use crate::theme::Theme;
use gpui::{
    canvas, div, fill, point, prelude::*, px, size, AnyElement, App, Bounds, CursorStyle, Div,
    Pixels, Window,
};

/// `place` filled with a canvas whose `paint` gets a `Painter` at its origin
/// (and its bounds).
pub(super) fn painted(
    place: Div,
    font: &ResolvedFont,
    m: CellMetrics,
    paint: impl FnOnce(&Painter, Bounds<Pixels>, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let font = font.clone();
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
                    paint(&p, b, window, cx);
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// A 1px separator `h` tall from `top`, at `x` snapped to a device pixel.
pub(super) fn rule(window: &mut Window, x: Pixels, top: Pixels, h: Pixels, t: &Theme) {
    let x = crate::render::snap(x, window);
    window.paint_quad(fill(
        Bounds::new(point(x, top), size(px(1.0), h)),
        hsla(t.separator),
    ));
}

impl Workspace {
    /// Canvas elements for the explorer and results panes.
    pub fn elements(
        &self,
        font: &ResolvedFont,
        m: CellMetrics,
        pad: f32,
        t: Theme,
    ) -> Vec<AnyElement> {
        let place = |r: Rect| {
            div()
                .absolute()
                .left(px(pad) + m.cell_w * r.col as f32)
                .top(px(pad) + m.cell_h * r.row as f32)
                .w(m.cell_w * r.cols as f32)
                .h(m.cell_h * r.rows as f32)
        };
        // A pane's full height plus the padding above and below: its
        // separator runs edge to edge.
        let total_h = |r: Rect| m.cell_h * r.rows as f32 + px(2.0 * pad);
        let badge = |conn: Option<&str>| self.badge(conn?, &t);
        let mut out = Vec::new();
        if let Some(r) = self.layout.tabs {
            let bar = self.tabbar.clone();
            out.push(painted(place(r), font, m, move |p, _, window, cx| {
                bar.paint(p, window, cx, r.cols, &t);
            }));
        }
        if let Some(r) = self.layout.explorer {
            let (view, focused) = (self.explorer.clone(), self.focus == Focus::Explorer);
            let badge = badge(view.conn.as_deref());
            let h = total_h(r);
            out.push(painted(place(r), font, m, move |p, b, window, cx| {
                view.paint(p, window, cx, r.cols, r.rows, focused, &t, badge.as_ref());
                // Down the middle of the gap column after it.
                let x = b.origin.x + m.cell_w * (r.cols as f32 + 0.5);
                rule(window, x, b.origin.y - px(pad), h, &t);
            }));
        }
        // Invisible handles over the borders, just for the resize cursor; the
        // view does the dragging (`border_at`).
        if let Some(r) = self.layout.explorer {
            let gap = Rect {
                col: r.cols,
                row: 0,
                cols: 1,
                rows: r.rows,
            };
            out.push(
                place(gap)
                    .cursor(CursorStyle::ResizeLeftRight)
                    .into_any_element(),
            );
        }
        if let Some(r) = self.layout.results {
            let line = place(r)
                .top(px(pad) + m.cell_h * (r.row as f32 - 0.35))
                .h(m.cell_h * 0.7);
            out.push(line.cursor(CursorStyle::ResizeUpDown).into_any_element());
        }
        if let Some(c) = self.layout.inspector.or(self.layout.saved) {
            let gap = Rect {
                col: c.col - 1,
                row: 0,
                cols: 1,
                rows: self.layout.rows,
            };
            out.push(
                place(gap)
                    .cursor(CursorStyle::ResizeLeftRight)
                    .into_any_element(),
            );
        }
        if let (Some(s), Some(i)) = (self.layout.saved, self.layout.inspector) {
            let line = place(s)
                .top(px(pad) + m.cell_h * (i.row as f32 - 0.35))
                .h(m.cell_h * 0.7);
            out.push(line.cursor(CursorStyle::ResizeUpDown).into_any_element());
        }
        if let (Some(r), Some(v)) = (self.layout.inspector, self.results.as_ref()) {
            let (view, focused) = (v.clone(), self.focus == Focus::Results);
            let badge = badge(Some(&view.set.conn));
            let h = total_h(r);
            out.push(painted(place(r), font, m, move |p, b, window, cx| {
                view.paint_inspector(p, window, cx, r.cols, r.rows, focused, &t, badge.as_ref());
                // Down the middle of the gap column before it.
                let x = b.origin.x - m.cell_w * 0.5;
                rule(window, x, b.origin.y - px(pad), h, &t);
            }));
        }
        if let Some(r) = self.layout.saved {
            out.push(self.saved_element(r, place(r), font, m, pad, t));
        }
        if let (Some(r), Some(v)) = (self.layout.results, self.results.as_ref()) {
            let (view, focused) = (v.clone(), self.focus == Focus::Results);
            let badge = badge(Some(&view.set.conn));
            out.push(painted(place(r), font, m, move |p, _, window, cx| {
                view.paint(p, window, cx, r.cols, r.rows, focused, &t, badge.as_ref());
            }));
        }
        out
    }
}
