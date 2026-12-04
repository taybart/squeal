//! Where you left off, remembered across launches in `session.json` under
//! the state dir: the main window's bounds, which panes were popped out and
//! where their windows were, whether the explorer was showing, the active
//! connection and the open tabs (files, and tables opened from the explorer).
//!
//! Each main window (⌘N opens another) has its own, kept as a list.
//!
//! Restoring connects to nothing on its own: the active connection lists its
//! tables (as picking it would), the other tabs' connections connect when
//! their tab is entered, and a table tab runs its select then too.

use crate::panes::Pane;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A window's place on screen, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WinRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Zoomed (the green button's fill); x/y/w/h are where it un-zooms to.
    pub maximized: bool,
}

impl WinRect {
    pub fn from_bounds(b: gpui::WindowBounds) -> WinRect {
        let (r, maximized) = match b {
            gpui::WindowBounds::Windowed(r) => (r, false),
            gpui::WindowBounds::Maximized(r) => (r, true),
            // Coming back in full screen is jarring; its windowed size is enough.
            gpui::WindowBounds::Fullscreen(r) => (r, false),
        };
        WinRect {
            x: r.origin.x.into(),
            y: r.origin.y.into(),
            w: r.size.width.into(),
            h: r.size.height.into(),
            maximized,
        }
    }

    pub fn bounds(&self) -> gpui::Bounds<gpui::Pixels> {
        gpui::Bounds::new(
            gpui::point(gpui::px(self.x), gpui::px(self.y)),
            gpui::size(gpui::px(self.w), gpui::px(self.h)),
        )
    }

    /// The bounds to open with, if the window would land on a display that's
    /// still connected (else None: open it centered).
    pub fn window_bounds(&self, cx: &gpui::App) -> Option<gpui::WindowBounds> {
        let b = self.bounds();
        // At least a corner's worth of title bar on some display.
        let grab = gpui::Bounds::new(
            b.origin,
            gpui::size(gpui::px(self.w.min(80.)), gpui::px(30.)),
        );
        let on_screen = cx.displays().iter().any(|d| d.bounds().intersects(&grab));
        (on_screen && self.w >= 100. && self.h >= 60.).then(|| {
            if self.maximized {
                gpui::WindowBounds::Maximized(b)
            } else {
                gpui::WindowBounds::Windowed(b)
            }
        })
    }

    fn to_json(self) -> Value {
        json!({ "x": self.x, "y": self.y, "w": self.w, "h": self.h, "maximized": self.maximized })
    }

    fn from_json(v: &Value) -> Option<WinRect> {
        let f = |k: &str| v.get(k).and_then(Value::as_f64).map(|n| n as f32);
        Some(WinRect {
            x: f("x")?,
            y: f("y")?,
            w: f("w")?,
            h: f("h")?,
            maximized: v.get("maximized").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

/// An open tab worth reopening.
#[derive(Clone, Debug, PartialEq)]
pub enum SavedTab {
    /// A file (a script, a scratch pad, config.lua…).
    File(String),
    /// A table opened from the explorer: its connection, label and text (its select).
    Table {
        conn: String,
        label: String,
        text: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub main: Option<WinRect>,
    /// Where each pane's window last was, popped out now or not.
    pub windows: HashMap<Pane, WinRect>,
    /// The panes in their own window.
    pub detached: Vec<Pane>,
    pub explorer_open: bool,
    /// The saved queries pane was showing.
    pub saved_open: bool,
    pub active: Option<String>,
    pub tabs: Vec<SavedTab>,
    /// The tab being shown (an index into `tabs`).
    pub current: Option<usize>,
    /// The connection folder the window shows (`work`, `work:prod`); empty: all.
    pub folder: Vec<String>,
}

/// A new window's: the explorer showing, nothing else.
impl Default for Session {
    fn default() -> Self {
        Self {
            main: None,
            windows: HashMap::new(),
            detached: Vec::new(),
            explorer_open: true,
            saved_open: false,
            active: None,
            tabs: Vec::new(),
            current: None,
            folder: Vec::new(),
        }
    }
}

fn pane_named(name: &str) -> Option<Pane> {
    Pane::ALL.into_iter().find(|p| p.name() == name)
}

impl Session {
    pub fn to_json(&self) -> String {
        format!("{:#}\n", self.to_value())
    }

    pub fn from_json(text: &str) -> Option<Session> {
        Session::from_value(&serde_json::from_str(text).ok()?)
    }

    fn to_value(&self) -> Value {
        let windows: serde_json::Map<String, Value> = Pane::ALL
            .iter()
            .filter_map(|p| Some((p.name().to_string(), self.windows.get(p)?.to_json())))
            .collect();
        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .map(|t| match t {
                SavedTab::File(path) => json!({ "file": path }),
                SavedTab::Table { conn, label, text } => {
                    json!({ "table": label, "conn": conn, "text": text })
                }
            })
            .collect();
        json!({
            "main": self.main.map(WinRect::to_json),
            "windows": windows,
            "detached": self.detached.iter().map(|p| p.name()).collect::<Vec<_>>(),
            "explorer_open": self.explorer_open,
            "saved_open": self.saved_open,
            "active": self.active,
            "tabs": tabs,
            "current": self.current,
            "folder": (!self.folder.is_empty()).then(|| self.folder.join(":")),
        })
    }

    fn from_value(v: &Value) -> Option<Session> {
        v.as_object()?;
        let str_of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let windows = v
            .get("windows")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, r)| Some((pane_named(k)?, WinRect::from_json(r)?)))
                    .collect()
            })
            .unwrap_or_default();
        let detached = v
            .get("detached")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|p| pane_named(p.as_str()?)).collect())
            .unwrap_or_default();
        let tabs = v
            .get("tabs")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|t| match str_of(t, "file") {
                        Some(f) => Some(SavedTab::File(f)),
                        None => Some(SavedTab::Table {
                            conn: str_of(t, "conn")?,
                            label: str_of(t, "table")?,
                            text: str_of(t, "text").unwrap_or_default(),
                        }),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Session {
            main: v.get("main").and_then(WinRect::from_json),
            windows,
            detached,
            explorer_open: v
                .get("explorer_open")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            saved_open: v
                .get("saved_open")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            active: str_of(v, "active"),
            tabs,
            current: v.get("current").and_then(Value::as_u64).map(|n| n as usize),
            folder: str_of(v, "folder")
                .map(|f| crate::settings::folder_path(&f))
                .unwrap_or_default(),
        })
    }

    /// Each window's session, in the order they opened: `{"workspaces": […]}`,
    /// or one session on its own (before there could be more windows).
    pub fn all_to_json(all: &[Session]) -> String {
        let v = json!({ "workspaces": all.iter().map(Session::to_value).collect::<Vec<_>>() });
        format!("{v:#}\n")
    }

    pub fn all_from_json(text: &str) -> Vec<Session> {
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return Vec::new();
        };
        match v.get("workspaces").and_then(Value::as_array) {
            Some(a) => a.iter().filter_map(Session::from_value).collect(),
            None => Session::from_value(&v).into_iter().collect(),
        }
    }

    /// The saved sessions; a missing or unreadable file is a fresh start.
    pub fn load_all(path: &Path) -> Vec<Session> {
        std::fs::read_to_string(path)
            .map(|t| Session::all_from_json(&t))
            .unwrap_or_default()
    }

    pub fn save(text: &str, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Whole or not at all: write beside it, then rename over.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }
}

/// Where the session is kept.
pub fn path() -> PathBuf {
    crate::commands::state_dir().join("session.json")
}

/// The tabs to remember: files and table tabs (unsaved, unnamed buffers
/// aren't kept), and which of them is showing.
pub fn saved_tabs(tabs: &crate::tabs::Tabs) -> (Vec<SavedTab>, Option<usize>) {
    let mut out = Vec::new();
    let mut current = None;
    for t in &tabs.list {
        let saved = match (&t.path, t.table, &t.conn) {
            (Some(p), _, _) => SavedTab::File(p.clone()),
            (None, true, Some(conn)) => SavedTab::Table {
                conn: conn.clone(),
                label: t.name.clone(),
                text: t.text.clone().unwrap_or_default(),
            },
            _ => continue,
        };
        if tabs.current == Some(t.buf) {
            current = Some(out.len());
        }
        out.push(saved);
    }
    (out, current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let r = WinRect {
            x: 10.,
            y: 20.,
            w: 900.,
            h: 420.,
            maximized: false,
        };
        let s = Session {
            main: Some(WinRect {
                maximized: true,
                ..r
            }),
            windows: HashMap::from([(Pane::Results, r)]),
            detached: vec![Pane::Results, Pane::Explorer],
            explorer_open: false,
            saved_open: true,
            active: Some("prod".into()),
            tabs: vec![
                SavedTab::File("/tmp/a.sql".into()),
                SavedTab::Table {
                    conn: "prod".into(),
                    label: "public.users".into(),
                    text: "-- squeal: prod\nselect 1".into(),
                },
            ],
            current: Some(1),
            folder: vec!["work".into(), "prod".into()],
        };
        assert!(s.to_json().contains(r#""folder": "work:prod""#));
        assert_eq!(Session::from_json(&s.to_json()), Some(s));
        assert_eq!(Session::from_json("not json"), None);
        // Missing keys are defaults; unknown panes are skipped.
        let s = Session::from_json(r#"{"detached":["results","nope"]}"#).unwrap();
        assert_eq!(
            (s.detached, s.explorer_open, s.saved_open, s.tabs.len()),
            (vec![Pane::Results], true, false, 0)
        );
    }

    #[test]
    fn keeps_every_window() {
        let a = Session {
            active: Some("a".into()),
            ..Default::default()
        };
        let b = Session {
            active: Some("b".into()),
            explorer_open: true,
            ..Default::default()
        };
        let all = vec![a.clone(), b];
        assert_eq!(Session::all_from_json(&Session::all_to_json(&all)), all);
        // A file from before there were several windows is one of them.
        assert_eq!(Session::all_from_json(&a.to_json()), vec![a]);
        assert!(Session::all_from_json("[]").is_empty());
        assert!(Session::all_from_json("nope").is_empty());
    }

    #[test]
    fn keeps_files_and_tables() {
        use crate::tabs::{Tab, Tabs};
        let tab = |buf, name: &str| Tab {
            buf,
            name: name.into(),
            ..Default::default()
        };
        let tabs = Tabs {
            list: vec![
                Tab {
                    path: Some("/s/a.sql".into()),
                    ..tab(1, "a.sql")
                },
                tab(2, ""),
                Tab {
                    table: true,
                    conn: Some("c".into()),
                    text: Some("select 1".into()),
                    ..tab(3, "users")
                },
            ],
            current: Some(3),
        };
        let (saved, current) = saved_tabs(&tabs);
        assert_eq!(
            saved,
            [
                SavedTab::File("/s/a.sql".into()),
                SavedTab::Table {
                    conn: "c".into(),
                    label: "users".into(),
                    text: "select 1".into()
                }
            ]
        );
        assert_eq!(current, Some(1));
    }
}
