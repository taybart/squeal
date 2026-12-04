//! The macOS menu bar: squeal → New Window (⌘N: another set of tabs, with
//! its own nvim), Settings… (⌘,) and Quit, a Connection
//! menu with every connection (the active one checked), New/Edit, Reload
//! Settings and Show Connections (⌘O: the launcher), and a View menu to show
//! or hide each pane (checked when showing) and pop it out into its own
//! window or dock it back. Rebuilt when settings reload, the active
//! connection changes, or a pane is shown, hidden, popped out or docked.
//! The view in front handles the actions (and builds the bar); the app
//! handles New Window.

use crate::panes::Pane;
use crate::settings::{Connection, Settings};
use gpui::{actions, App, KeyBinding, Menu, MenuItem};

actions!(
    squeal,
    [
        OpenSettings,
        NewConnection,
        EditConnection,
        ReloadSettings,
        ShowConnections,
        NewWindow,
        ToggleSaved,
        Quit
    ]
);

/// Connection menu item: make this connection active.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = squeal, no_json)]
pub struct Connect {
    pub name: String,
}

/// Connection menu item (on each folder): a new window showing just that
/// folder's connections.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = squeal, no_json)]
pub struct FolderWindow {
    pub folder: Vec<String>,
}

/// Connection menu item in a window showing one folder: show them all.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = squeal, no_json)]
pub struct AllConnections;

/// View menu item: show or hide a pane.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = squeal, no_json)]
pub struct TogglePane {
    pub pane: Pane,
}

/// View menu item: pop a pane out into its own window, or dock it back.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = squeal, no_json)]
pub struct TogglePaneWindow {
    pub pane: Pane,
}

/// Each pane's state, for the View menu: (pane, showing, in its own window).
pub type PaneStates = Vec<(Pane, bool, bool)>;

/// Call once at startup. Keybindings run before the view's key handler, so
/// these keys never reach nvim. ⌘O is the launcher's only outside the
/// connection form (the view's key context is `form` there, `workspace`
/// otherwise), where it picks from 1Password.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-shift-n", NewConnection, None),
        KeyBinding::new("cmd-o", ShowConnections, Some("workspace")),
        // Here rather than nvim maps so the View menu shows them; not in
        // the connection form.
        KeyBinding::new(
            "cmd-b",
            TogglePane {
                pane: Pane::Explorer,
            },
            Some("workspace"),
        ),
        KeyBinding::new(
            "cmd-j",
            TogglePane {
                pane: Pane::Results,
            },
            Some("workspace"),
        ),
        KeyBinding::new(
            "cmd-shift-b",
            TogglePaneWindow {
                pane: Pane::Explorer,
            },
            Some("workspace"),
        ),
        KeyBinding::new(
            "cmd-shift-j",
            TogglePaneWindow {
                pane: Pane::Results,
            },
            Some("workspace"),
        ),
        KeyBinding::new("cmd-alt-b", ToggleSaved, Some("workspace")),
        KeyBinding::new("cmd-n", NewWindow, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
}

/// The connections in folder `at`: a submenu per folder, then the
/// connections there (✓ on the active one).
fn tree_items(conns: &[Connection], at: &[String], active: Option<&str>) -> Vec<MenuItem> {
    let mut subs: Vec<&String> = conns
        .iter()
        .filter(|c| c.folder.len() > at.len() && c.folder.starts_with(at))
        .map(|c| &c.folder[at.len()])
        .collect();
    subs.sort();
    subs.dedup();
    let mut items: Vec<MenuItem> = subs
        .into_iter()
        .map(|s| {
            let mut path = at.to_vec();
            path.push(s.clone());
            let holds_active = conns
                .iter()
                .any(|c| Some(c.name.as_str()) == active && c.folder.starts_with(&path));
            let mark = if holds_active { "✓ " } else { "    " };
            let mut items = vec![
                MenuItem::action(
                    "Open in New Window",
                    FolderWindow {
                        folder: path.clone(),
                    },
                ),
                MenuItem::separator(),
            ];
            items.extend(tree_items(conns, &path, active));
            MenuItem::submenu(Menu {
                name: format!("{mark}{s}").into(),
                items,
            })
        })
        .collect();
    items.extend(conns.iter().filter(|c| c.folder == at).map(|c| {
        // gpui 0.2.2 menus have no checkmark state, so it's in the title.
        let mark = if active == Some(c.name.as_str()) {
            "✓ "
        } else {
            "    "
        };
        MenuItem::action(
            format!("{mark}{}", c.leaf()),
            Connect {
                name: c.name.clone(),
            },
        )
    }));
    items
}

/// The Connection menu's items: connections first, folders as submenus.
/// `scope`: the folder this window shows (empty: all), which the list starts in.
fn connection_items(settings: &Settings, scope: &[String], active: Option<&str>) -> Vec<MenuItem> {
    let mut items = tree_items(&settings.connections, scope, active);
    if !items.is_empty() {
        items.push(MenuItem::separator());
    }
    items.push(MenuItem::action("New Connection…", NewConnection));
    if active.is_some() {
        items.push(MenuItem::action("Edit Current Connection…", EditConnection));
    }
    items.push(MenuItem::action("Show Connections", ShowConnections));
    if !scope.is_empty() {
        items.push(MenuItem::action(
            format!("Show All Connections Here (not just {})", scope.join(":")),
            AllConnections,
        ));
    }
    items.push(MenuItem::separator());
    items.push(MenuItem::action("Reload Settings", ReloadSettings));
    items
}

/// The View menu: show/hide each pane (and the saved queries, which stay
/// docked), then pop out / dock each.
fn view_items(panes: &PaneStates, saved: bool) -> Vec<MenuItem> {
    let mark = |shown: bool| if shown { "✓ " } else { "    " };
    let mut items: Vec<MenuItem> = panes
        .iter()
        .map(|&(pane, shown, _)| {
            MenuItem::action(
                format!("{}{}", mark(shown), pane.title()),
                TogglePane { pane },
            )
        })
        .collect();
    items.push(MenuItem::action(
        format!("{}Saved Queries", mark(saved)),
        ToggleSaved,
    ));
    items.push(MenuItem::separator());
    items.extend(panes.iter().map(|&(pane, _, detached)| {
        let what = if detached { "Dock" } else { "Pop Out" };
        MenuItem::action(
            format!("{what} {}", pane.title()),
            TogglePaneWindow { pane },
        )
    }));
    items
}

pub fn set(
    cx: &mut App,
    settings: &Settings,
    scope: &[String],
    active: Option<&str>,
    panes: &PaneStates,
    saved: bool,
) {
    cx.set_menus(vec![
        Menu {
            name: "squeal".into(),
            items: vec![
                MenuItem::action("New Window", NewWindow),
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::separator(),
                MenuItem::action("Quit squeal", Quit),
            ],
        },
        Menu {
            name: "Connection".into(),
            items: connection_items(settings, scope, active),
        },
        Menu {
            name: "View".into(),
            items: view_items(panes, saved),
        },
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(items: &[MenuItem]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                MenuItem::Action { name, .. } => name.to_string(),
                MenuItem::Separator => "-".into(),
                MenuItem::Submenu(m) => format!("{} > {}", m.name, names(&m.items).join(",")),
                _ => "?".into(),
            })
            .collect()
    }

    #[test]
    fn view_menu_checks_showing_panes() {
        let panes = vec![
            (Pane::Explorer, true, false),
            (Pane::Results, true, true),
            (Pane::Inspector, false, false),
        ];
        assert_eq!(
            names(&view_items(&panes, true)),
            [
                "✓ Explorer",
                "✓ Results",
                "    Inspector",
                "✓ Saved Queries",
                "-",
                "Pop Out Explorer",
                "Dock Results",
                "Pop Out Inspector"
            ]
        );
    }

    #[test]
    fn connection_menu_checks_the_active_one() {
        let c = |name: &str| Connection {
            name: name.into(),
            ..crate::db::driver_tests::conn("m", crate::settings::DbKind::Sqlite)
        };
        let s = Settings {
            connections: vec![c("a"), c("b")],
            ..Default::default()
        };
        assert_eq!(
            names(&connection_items(&s, &[], Some("b"))),
            [
                "    a",
                "✓ b",
                "-",
                "New Connection…",
                "Edit Current Connection…",
                "Show Connections",
                "-",
                "Reload Settings"
            ]
        );
        // Nothing active, nothing to edit; no connections, no list.
        assert!(!names(&connection_items(&s, &[], None))
            .contains(&"Edit Current Connection…".to_string()));
        assert_eq!(
            names(&connection_items(&Settings::default(), &[], None))[0],
            "New Connection…"
        );
        // Folders are submenus, marked when they hold the active one.
        // Items show their own name (the full one is `work:prod:p`).
        let f = |name: &str, folder: &[&str]| {
            let folder: Vec<String> = folder.iter().map(|s| s.to_string()).collect();
            Connection {
                name: crate::settings::qualified(&folder, name),
                folder,
                ..c(name)
            }
        };
        let s = Settings {
            connections: vec![f("p", &["work", "prod"]), f("d", &["work"]), c("t")],
            ..Default::default()
        };
        assert_eq!(
            names(&connection_items(&s, &[], Some("work:prod:p")))[..2],
            [
                "✓ work > Open in New Window,-,✓ prod > Open in New Window,-,✓ p,    d",
                "    t"
            ]
        );
        // A window showing one folder starts there, and can show them all.
        let work = names(&connection_items(&s, &["work".into()], None));
        assert_eq!(
            work[..2],
            ["    prod > Open in New Window,-,    p", "    d"]
        );
        assert!(work
            .iter()
            .any(|n| n.starts_with("Show All Connections Here")));
    }
}
