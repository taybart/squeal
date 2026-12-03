//! The main window's titlebar: a band of color across the top, drawn by
//! squeal in place of macOS's grey one (the traffic lights stay), so a
//! squeal window is easy to tell from a terminal running the same
//! colorscheme, in Mission Control and side by side.
//!
//! By default the bar is the editor's background tinted with the color,
//! the title in the color and a solid line under it; `ui = { titlebar =
//! 'solid' }` fills it instead. The color, first that applies: red
//! (DiagnosticError) for a production connection, the connection's
//! `color`, `ui.accent` in config.lua, the colorscheme's Title.

use crate::theme::{blend, readable, text_on, Theme};
use gpui::{div, prelude::*, px, rgb, MouseButton, Pixels, SharedString};

/// The bar, including the line along its bottom.
pub const HEIGHT: f32 = 34.0;
const LINE: f32 = 2.0;
/// The traffic lights (14px tall) centered over the line, like the title.
pub const LIGHTS_AT: (f32, f32) = (12.0, (HEIGHT - LINE - 14.0) / 2.0);
/// Room for the traffic lights on the left.
const LIGHTS: f32 = 80.0;

/// The band's color. `conn_color` and `accent` are badge specs
/// (`Theme::badge_color`): a Diagnostic name or `#rrggbb`.
pub fn color(t: &Theme, production: bool, conn_color: Option<&str>, accent: Option<&str>) -> u32 {
    if production {
        t.diag[0]
    } else if let Some(c) = conn_color.or(accent) {
        t.badge_color(Some(c))
    } else {
        t.title
    }
}

pub struct Bar {
    pub title: String,
    pub color: u32,
    /// Fullscreen hides the traffic lights, so the title moves left.
    pub fullscreen: bool,
    /// Filled with the color, rather than tinted.
    pub solid: bool,
}

/// (background, title, the "squeal" mark, the line under it).
fn paints(color: u32, t: &Theme, solid: bool) -> (u32, u32, u32, u32) {
    if solid {
        let ink = text_on(t.bg, t.fg, color);
        (color, ink, blend(ink, color, 0.7), color)
    } else {
        let band = blend(color, t.bg, 0.14);
        let ink = if readable(color, band) {
            color
        } else {
            text_on(t.fg, t.bg, band)
        };
        (band, ink, blend(t.fg, band, 0.45), color)
    }
}

impl Bar {
    pub fn element(self, t: &Theme, family: SharedString, width: Pixels) -> impl IntoElement {
        let (band, ink, mark, line) = paints(self.color, t, self.solid);
        div()
            .absolute()
            .top_0()
            .left_0()
            .w(width)
            .h(px(HEIGHT))
            .flex()
            .items_center()
            .justify_between()
            .pl(px(if self.fullscreen { 12.0 } else { LIGHTS }))
            .pr(px(12.0))
            .bg(rgb(band))
            .border_b(px(LINE))
            .border_color(rgb(line))
            .text_color(rgb(ink))
            .font_family(family)
            .text_size(px(12.0))
            .overflow_hidden()
            // Dragging moves the window (AppKit does that in its top 28px); a
            // double click zooms or minimizes, per System Settings.
            .on_mouse_down(MouseButton::Left, |ev, window, cx| {
                if ev.click_count == 2 {
                    window.titlebar_double_click();
                }
                cx.stop_propagation();
            })
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .child(div().font_weight(gpui::FontWeight::BOLD).child(self.title))
            .child(div().text_color(rgb(mark)).child("squeal"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme() -> Theme {
        let mut t = crate::theme::tests::sample();
        t.title = 0x00ff00;
        t.diag = [0xff0000, 0xffff00, 0x00ff88, 0x0000ff, 0x00ffff];
        t
    }

    #[test]
    fn tint_keeps_the_dark_background() {
        let mut t = theme();
        (t.fg, t.bg) = (0xc0caf5, 0x1a1b26);
        let red = 0xf7768e;
        let (band, ink, _, line) = paints(red, &t, false);
        assert_eq!(band, blend(red, t.bg, 0.14));
        assert_eq!(
            (ink, line),
            (red, red),
            "red title and line on the dark band"
        );
        let (band, ink, _, _) = paints(red, &t, true);
        assert_eq!((band, ink), (red, t.bg), "solid: dark text on red");
    }

    #[test]
    fn production_wins() {
        let t = theme();
        assert_eq!(color(&t, true, Some("blue"), Some("#123456")), 0xff0000);
    }

    #[test]
    fn connection_then_accent_then_title() {
        let t = theme();
        assert_eq!(color(&t, false, Some("blue"), Some("#123456")), 0x0000ff);
        assert_eq!(color(&t, false, None, Some("#123456")), 0x123456);
        assert_eq!(color(&t, false, None, None), 0x00ff00);
    }
}
