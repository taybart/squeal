//! Things drawn over the panes: the connection form or the launcher (with
//! the window dimmed behind it), the right-click menu, a pane's key help
//! (`?`), and an open nvim
//! field's window.

use super::{NvimView, PAD};
use crate::render::{CellMetrics, ResolvedFont};
use crate::{panes, render, theme};
use gpui::{canvas, div, prelude::*, px, AnyElement};

impl NvimView {
    /// (the form, the open field), each if there is one. The field goes on top.
    pub(super) fn floats(
        &self,
        font: &ResolvedFont,
        metrics: CellMetrics,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        // The connection form: the window dimmed, the form over the editor.
        // Or the launcher, the same way.
        let launcher = match (&self.ws.launcher, &self.frame) {
            (Some(l), Some(fr)) => {
                let (l, font, t) = (l.clone(), font.clone(), theme::Theme::from_frame(fr));
                Some(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(0.0))
                        .size_full()
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, (), window, cx| {
                                    window.paint_quad(gpui::fill(
                                        bounds,
                                        gpui::black().opacity(0.45),
                                    ));
                                    let (x, y, _, _) = l.rect;
                                    let origin = bounds.origin
                                        + gpui::point(
                                            px(PAD) + metrics.cell_w * x as f32,
                                            px(PAD) + metrics.cell_h * y as f32,
                                        );
                                    l.paint(
                                        &panes::Painter {
                                            font: &font,
                                            m: metrics,
                                            origin,
                                        },
                                        window,
                                        cx,
                                        &t,
                                    );
                                },
                            )
                            .size_full(),
                        ),
                )
            }
            _ => None,
        };
        let save = match (&self.ws.save_form, &self.frame) {
            (Some(f), Some(fr)) => {
                let (f, font, t) = (f.clone(), font.clone(), theme::Theme::from_frame(fr));
                Some(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(0.0))
                        .size_full()
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, (), window, cx| {
                                    window.paint_quad(gpui::fill(
                                        bounds,
                                        gpui::black().opacity(0.45),
                                    ));
                                    let (x, y, _, _) = f.rect;
                                    let origin = bounds.origin
                                        + gpui::point(
                                            px(PAD) + metrics.cell_w * x as f32,
                                            px(PAD) + metrics.cell_h * y as f32,
                                        );
                                    let p = panes::Painter {
                                        font: &font,
                                        m: metrics,
                                        origin,
                                    };
                                    f.paint(&p, window, cx, &t);
                                },
                            )
                            .size_full(),
                        ),
                )
            }
            _ => None,
        };
        let vars = match (&self.ws.vars_form, &self.frame) {
            // Out of the way of nvim's picker on a choice.
            (Some(f), Some(fr)) if !f.picking => {
                let (f, font, t) = (f.clone(), font.clone(), theme::Theme::from_frame(fr));
                Some(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(0.0))
                        .size_full()
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, (), window, cx| {
                                    window.paint_quad(gpui::fill(
                                        bounds,
                                        gpui::black().opacity(0.45),
                                    ));
                                    let (x, y, _, _) = f.rect;
                                    let origin = bounds.origin
                                        + gpui::point(
                                            px(PAD) + metrics.cell_w * x as f32,
                                            px(PAD) + metrics.cell_h * y as f32,
                                        );
                                    let p = panes::Painter {
                                        font: &font,
                                        m: metrics,
                                        origin,
                                    };
                                    f.paint(&p, window, cx, &t);
                                },
                            )
                            .size_full(),
                        ),
                )
            }
            _ => None,
        };
        let form = match (&self.ws.form, &self.frame) {
            // Out of the way of the 1Password picker in nvim.
            (Some(f), Some(fr)) if !f.picking => {
                let (f, font, t) = (f.clone(), font.clone(), theme::Theme::from_frame(fr));
                Some(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(0.0))
                        .size_full()
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, (), window, cx| {
                                    window.paint_quad(gpui::fill(
                                        bounds,
                                        gpui::black().opacity(0.45),
                                    ));
                                    let (x, y, _, _) = f.rect;
                                    let origin = bounds.origin
                                        + gpui::point(
                                            px(PAD) + metrics.cell_w * x as f32,
                                            px(PAD) + metrics.cell_h * y as f32,
                                        );
                                    f.paint(
                                        &panes::Painter {
                                            font: &font,
                                            m: metrics,
                                            origin,
                                        },
                                        window,
                                        cx,
                                        &t,
                                    );
                                },
                            )
                            .size_full(),
                        ),
                )
            }
            _ => None,
        }
        .or(vars)
        .or(save)
        .or(launcher);
        let menu = match (&self.ws.menu, &self.frame) {
            // One in the inspector's window paints there.
            (Some(m), Some(fr)) if m.window.is_none() => {
                let (m, font, t) = (m.clone(), font.clone(), theme::Theme::from_frame(fr));
                Some(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(0.0))
                        .size_full()
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, (), window, cx| {
                                    let (x, y, _, _) = m.rect;
                                    let origin = bounds.origin
                                        + gpui::point(
                                            px(PAD) + metrics.cell_w * x as f32,
                                            px(PAD) + metrics.cell_h * y as f32,
                                        );
                                    m.paint(
                                        &panes::Painter {
                                            font: &font,
                                            m: metrics,
                                            origin,
                                        },
                                        window,
                                        cx,
                                        &t,
                                    );
                                },
                            )
                            .size_full(),
                        ),
                )
            }
            _ => None,
        };
        let help = match (&self.ws.help, &self.frame) {
            (Some(h), Some(fr)) => {
                let (h, font, t) = (h.clone(), font.clone(), theme::Theme::from_frame(fr));
                Some(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(0.0))
                        .size_full()
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, (), window, cx| {
                                    let (x, y, _, _) = h.rect;
                                    let origin = bounds.origin
                                        + gpui::point(
                                            px(PAD) + metrics.cell_w * x as f32,
                                            px(PAD) + metrics.cell_h * y as f32,
                                        );
                                    let p = panes::Painter {
                                        font: &font,
                                        m: metrics,
                                        origin,
                                    };
                                    h.paint(&p, window, cx, &t);
                                },
                            )
                            .size_full(),
                        ),
                )
            }
            _ => None,
        };
        let form = form.or(menu).or(help);

        // A grid cell open in an nvim field: nvim's window, drawn over the cell.
        let field = match (self.frame.clone(), self.ws.field_rect()) {
            (Some(f), Some((col, row, w, h))) if self.field_grid().is_some() => {
                let font = font.clone();
                let lines = h.min(self.field_lines());
                Some(
                    div()
                        .absolute()
                        .left(px(PAD) + metrics.cell_w * col as f32)
                        .top(px(PAD) + metrics.cell_h * row as f32)
                        .w(metrics.cell_w * w as f32)
                        .h(metrics.cell_h * lines as f32)
                        .overflow_hidden()
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, (), window, cx| {
                                    let Some(g) = &f.field else { return };
                                    render::paint_rows(
                                        &f,
                                        &g.rows,
                                        g.cursor,
                                        &font,
                                        &metrics,
                                        bounds.origin,
                                        window,
                                        cx,
                                    );
                                },
                            )
                            .size_full(),
                        ),
                )
            }
            _ => None,
        };
        (
            form.map(|e| e.into_any_element()),
            field.map(|e| e.into_any_element()),
        )
    }
}
