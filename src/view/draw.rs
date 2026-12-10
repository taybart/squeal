//! Drawing the main window: the font and cell metrics, laying the panes out
//! on the cell grid (nvim gets the editor's), attaching to nvim or resizing
//! its grid, and the element tree (titlebar, panes, nvim's grid, status
//! bar, floats and overlays) with its input handlers.

use super::menu_bar::on_menu_actions;
use super::{NvimView, PAD};
use crate::layout::Layout;
use crate::panes::{painter_canvas, Focus};
use crate::render::{self, CellMetrics, FontSpec, ResolvedFont};
use crate::theme::Theme;
use crate::{menu, overlay};
use gpui::{
    canvas, div, point, prelude::*, px, rgb, size, AnyElement, Context, MouseButton, Pixels, Window,
};
use std::time::{Duration, Instant};

impl NvimView {
    /// The font, re-resolved when what's asked for changed: SQUEAL_FONT >
    /// config.lua `font` > 'guifont' > Menlo. nvim 0.12 ships a default
    /// guifont, so ours has to win over it. And its cell metrics.
    fn resolve_font(&mut self, window: &mut Window) -> (ResolvedFont, CellMetrics) {
        let req = match &self.font_env {
            Some(env) => FontSpec::parse(env),
            None => {
                let guifont = self.frame.as_ref().and_then(|f| f.guifont.clone());
                let base = FontSpec::parse(guifont.as_deref().unwrap_or("Menlo:h13"));
                match &self.app.settings.font {
                    Some(f) => f.over(base),
                    None => base,
                }
            }
        };
        // Applies with SQUEAL_FONT too: it only names the face.
        let ligatures = self
            .app
            .settings
            .font
            .as_ref()
            .and_then(|f| f.ligatures)
            .unwrap_or(false);
        if self.font_req.as_ref() != Some(&req)
            || self.font.as_ref().map(|f| f.ligatures) != Some(ligatures)
        {
            let mut resolved = req.resolve(&window.text_system().all_font_names());
            resolved.ligatures = ligatures;
            eprintln!(
                "font: {} {}pt (fallbacks: {:?}, ligatures: {}) from {:?}",
                resolved.family, resolved.size, resolved.fallbacks.0, ligatures, req.families
            );
            self.font = Some(resolved);
            self.font_req = Some(req);
            self.metrics = None;
        }
        let font = self.font.clone().expect("resolved above");
        let linespace = self.frame.as_ref().map_or(0, |f| f.linespace);
        let metrics = *self
            .metrics
            .get_or_insert_with(|| CellMetrics::measure(&font, linespace, window));
        (font, metrics)
    }

    /// First render: attach to nvim with a `cols × rows` grid and start
    /// following the window. After that, tell nvim when the grid's size changes.
    fn attach_or_resize(
        &mut self,
        cols: u64,
        rows: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.attached {
            if self.grid_size != (cols, rows) {
                self.nvim.ui_try_resize(cols, rows);
                self.grid_size = (cols, rows);
            }
            return;
        }
        self.nvim.ui_attach(
            cols,
            rows,
            self.ext,
            std::env::var("SQUEAL_MULTIGRID").as_deref() != Ok("0"),
        );
        self.app.system_dark = is_dark(window.appearance());
        self._appearance = Some(cx.observe_window_appearance(window, |view, window, cx| {
            view.app.set_system_dark(is_dark(window.appearance()));
            cx.notify();
        }));
        self._activation = Some(cx.observe_window_activation(window, |view, window, cx| {
            if window.is_window_active() {
                view.main_activated(cx);
            }
        }));
        self.main_win = Some(window.window_handle());
        self.app.start();
        self.ws.remember_splits(crate::layout::state_path());
        self.begin_session(window, cx);
        self.attached = true;
        self.grid_size = (cols, rows);
    }

    /// The window title, from the scope, the connection and nvim's 'titlestring'.
    fn update_title(&mut self, window: &mut Window) {
        let nvim_title = self.frame.as_ref().and_then(|f| f.title.as_deref());
        if let Some(t) = crate::statusbar::title(
            &self.app.scope.join(":"),
            self.app.active.as_deref(),
            nvim_title,
        ) {
            if self.title.as_ref() != Some(&t) {
                window.set_window_title(&t);
                self.title = Some(t);
            }
        }
    }

    /// The status bar along the bottom, from row `top_row` of the cell grid
    /// to the bottom of a body `body_h` tall and `width` wide.
    fn status_bar(
        &self,
        font: &ResolvedFont,
        m: CellMetrics,
        top_row: usize,
        cols: usize,
        width: Pixels,
        body_h: Pixels,
    ) -> AnyElement {
        let sb = crate::statusbar::StatusBar::new(&self.app, &self.ws);
        let t = self.frame.as_ref().map(|f| Theme::from_frame(f));
        let top = px(PAD) + m.cell_h * top_row as f32;
        div()
            .absolute()
            .left(px(0.0))
            .top(top)
            .w(width)
            .h(body_h - top)
            .child(painter_canvas(
                font,
                m,
                point(px(PAD), px(0.0)),
                move |p, b, window, cx| {
                    let Some(t) = t else { return };
                    sb.paint(p, b, window, cx, cols, &t);
                },
            ))
            .into_any_element()
    }

    /// squeal's titlebar, tinted for the connection.
    fn titlebar(&self, font: &ResolvedFont, width: Pixels, window: &Window) -> Option<AnyElement> {
        let f = self.frame.as_ref()?;
        let t = Theme::from_frame(f);
        let conn = self
            .app
            .active
            .as_deref()
            .and_then(|a| self.app.settings.connection(a));
        Some(
            crate::titlebar::Bar {
                title: self.title.clone().unwrap_or_else(|| "squeal".into()),
                color: crate::titlebar::color(
                    &t,
                    conn.is_some_and(|c| c.production),
                    conn.and_then(|c| c.color.as_deref()),
                    self.app.settings.accent.as_deref(),
                ),
                fullscreen: window.is_fullscreen(),
                solid: self.app.settings.titlebar_solid,
            }
            .element(&t, font.family.clone().into(), width)
            .into_any_element(),
        )
    }

    /// nvim's grid (inset by PAD in its box), and the latency HUD.
    fn editor_canvas(&self, font: &ResolvedFont, m: CellMetrics) -> gpui::Canvas<()> {
        let frame = self.frame.clone();
        let font = font.clone();
        let lat = self.lat.clone();
        let hud = self.hud;
        let show_cursor = self.ws.focus == Focus::Editor
            && !self.ws.modal()
            && self.ws.launcher.is_none()
            && self.ws.splash.is_none()
            && self.ws.menu.is_none()
            && !frame.as_ref().is_some_and(|f| overlay::cmdline_active(f));
        canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                let Some(frame) = frame else { return };
                let start = Instant::now();
                let origin = bounds.origin + point(px(PAD), px(PAD));
                // Only in the editor's box: mid-resize nvim's grid is
                // still the old size, and would paint over the panes.
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    render::paint_grid(&frame, &font, &m, origin, show_cursor, window, cx)
                });
                let mut l = lat.borrow_mut();
                l.on_paint(start, Instant::now());
                if hud {
                    render::paint_hud(&l.hud_line(), &font, &m, bounds, window, cx);
                }
            },
        )
        .size_full()
    }

    /// Everything that follows a layout before drawing it: pages to read,
    /// edits to report, the inspector's field, windows, the menu bar and
    /// the session.
    fn after_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Scrolled or moved near the end of the rows loaded: read more.
        self.ws.page_in(&self.app);
        self.ws.send_edits(&self.app);
        self.report_focus();
        // The inspector makes room for its open field as it grows.
        if let (Some(n), Some(r)) = (
            self.field_grid().map(|g| g.rows.len()),
            self.ws.results.as_mut(),
        ) {
            r.set_field_lines(n);
        }
        // A pick from <C-w><Space>'s list brings its window forward.
        if let Some(p) = self.ws.raise.take() {
            self.raise(p, cx);
        }
        self.sync_windows(window, cx);
        self.sync_menu_bar(cx);
        self.save_session_soon(cx);
    }
}

/// Lay the panes out on the cell grid of a body `body_h` tall and `width`
/// wide: (the layout, the grid's columns, whether the bottom row is the
/// status bar).
fn grid_layout(
    ws: &mut crate::workspace::Workspace,
    m: CellMetrics,
    width: Pixels,
    body_h: Pixels,
) -> (Layout, usize, bool) {
    let cols = ((f32::from(width) - 2.0 * PAD) / f32::from(m.cell_w))
        .floor()
        .max(1.0) as usize;
    let rows = ((f32::from(body_h) - 2.0 * PAD) / f32::from(m.cell_h))
        .floor()
        .max(1.0) as usize;
    // The bottom row is the status bar (`statusbar.rs`).
    let bar = rows > 4;
    (ws.compute(cols, rows - usize::from(bar)), cols, bar)
}

impl Render for NvimView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let launcher = self.ws.launcher.is_some();
        if launcher && !self.launcher_open {
            let text = cx.read_from_clipboard().and_then(|c| c.text());
            self.ws.offer_clipboard_to_launcher(text, &self.app);
        }
        self.launcher_open = launcher;
        let (font, metrics) = self.resolve_font(window);

        // Everything sits below squeal's titlebar (`titlebar.rs`).
        let win = window.viewport_size();
        let body_h = win.height - px(crate::titlebar::HEIGHT);
        self.ws.nvim_bottom = self.frame.as_ref().and_then(|f| f.windows_bottom);
        let (layout, total_cols, bar) = grid_layout(&mut self.ws, metrics, win.width, body_h);
        self.after_layout(window, cx);
        let (cols, rows) = (
            layout.editor.cols.max(1) as u64,
            layout.editor.rows.max(1) as u64,
        );
        // The editor box: nvim's grid plus PAD on each side, below the tab
        // bar when there is one.
        let ed_left = metrics.cell_w * layout.editor.col as f32;
        let ed_top = metrics.cell_h * layout.editor.row as f32;
        let vp = size(
            metrics.cell_w * cols as f32 + px(2.0 * PAD),
            metrics.cell_h * rows as f32 + px(2.0 * PAD),
        );
        self.attach_or_resize(cols, rows, window, cx);
        self.update_title(window);
        // Tick the running query's time (and a saved query's spinner, faster).
        let spinning = self.app.saved_running().is_some();
        let tick = match spinning {
            true => crate::panes::saved::SPIN_EVERY,
            false => Duration::from_millis(200),
        };
        let ticking = spinning || self.app.running_since().is_some();
        self._run_timer = ticking.then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(tick).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });

        let status_bar = bar
            .then(|| self.status_bar(&font, metrics, layout.rows, total_cols, win.width, body_h));
        let overlays = self.overlays(&font, metrics, vp, cx);
        let theme = self.frame.as_ref().map(|f| Theme::from_frame(f));
        let (panes, labels) = match theme {
            Some(t) => (
                self.ws.elements(&font, metrics, PAD, t),
                self.ws.picker_elements(&font, metrics, PAD, t),
            ),
            None => (Vec::new(), Vec::new()),
        };
        let (form, field) = self.floats(&font, metrics);
        let editor = self.editor_canvas(&font, metrics);
        let splash = theme.and_then(|t| self.ws.splash_element(&font, metrics, PAD, t));
        let editor_hidden = layout.editor_hidden();
        let titlebar = self.titlebar(&font, win.width, window);
        let bg = self.frame.as_ref().map_or(0x1c1c1c, |f| f.default_bg);
        let editor_box = || {
            div()
                .absolute()
                .left(ed_left)
                .top(ed_top)
                .w(vp.width)
                .h(vp.height)
        };

        let root = div()
            .size_full()
            .relative()
            .bg(rgb(bg))
            .track_focus(&self.focus)
            // ⌘O opens the launcher, except in the form (`menu::bind_keys`).
            .key_context(if self.ws.modal() { "form" } else { "workspace" })
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|v, _: &menu::NewWindow, _, cx| v.new_window(cx)))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_middle_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up));
        on_menu_actions(root, cx, Self::menu_action)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(crate::titlebar::HEIGHT))
                    .w(win.width)
                    .h(body_h)
                    .children(panes)
                    // A zoomed pane hides the editor, and its statusline and
                    // messages (`:` unzooms, for the cmdline).
                    .children((!editor_hidden).then(|| editor_box().child(editor)))
                    .children(splash.map(|s| editor_box().child(s)))
                    .children(status_bar)
                    .children(form)
                    .children(field)
                    .children((!editor_hidden).then(|| editor_box().children(overlays)))
                    .children(labels),
            )
            .children(titlebar)
    }
}

fn is_dark(a: gpui::WindowAppearance) -> bool {
    matches!(
        a,
        gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
    )
}
