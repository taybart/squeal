//! The macOS menu bar: squeal → Settings… (⌘,) and Quit, and a Connection
//! menu with every connection (the active one checked), New/Edit, Reload
//! Settings and Show Connections (⌘O: the launcher). Rebuilt when settings reload or the
//! active connection changes. The view handles the actions.

use crate::settings::{Connection, Settings};
use gpui::{actions, App, KeyBinding, Menu, MenuItem};

actions!(
    squeal,
    [OpenSettings, NewConnection, EditConnection, ReloadSettings, ShowConnections, Quit]
);

/// Connection menu item: make this connection active.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = squeal, no_json)]
pub struct Connect {
    pub name: String,
}

/// Call once at startup. Keybindings run before the view's key handler, so
/// these keys never reach nvim. ⌘O is the launcher's only outside the
/// connection form (the view's key context is `form` there, `workspace`
/// otherwise), where it picks from 1Password.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-shift-n", NewConnection, None),
        KeyBinding::new("cmd-o", ShowConnections, Some("workspace")),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
}

/// The connections in folder `at`: a submenu per folder, then the
/// connections there (✓ on the active one).
fn tree_items(conns: &[Connection], at: &[String], active: Option<&str>) -> Vec<MenuItem> {
    let mut subs: Vec<&String> =
        conns.iter().filter(|c| c.folder.len() > at.len() && c.folder.starts_with(at)).map(|c| &c.folder[at.len()]).collect();
    subs.sort();
    subs.dedup();
    let mut items: Vec<MenuItem> = subs
        .into_iter()
        .map(|s| {
            let mut path = at.to_vec();
            path.push(s.clone());
            let holds_active = conns.iter().any(|c| Some(c.name.as_str()) == active && c.folder.starts_with(&path));
            let mark = if holds_active { "✓ " } else { "    " };
            MenuItem::submenu(Menu { name: format!("{mark}{s}").into(), items: tree_items(conns, &path, active) })
        })
        .collect();
    items.extend(conns.iter().filter(|c| c.folder == at).map(|c| {
        // gpui 0.2.2 menus have no checkmark state, so it's in the title.
        let mark = if active == Some(c.name.as_str()) { "✓ " } else { "    " };
        MenuItem::action(format!("{mark}{}", c.name), Connect { name: c.name.clone() })
    }));
    items
}

/// The Connection menu's items: connections first, folders as submenus.
fn connection_items(settings: &Settings, active: Option<&str>) -> Vec<MenuItem> {
    let mut items = tree_items(&settings.connections, &[], active);
    if !items.is_empty() {
        items.push(MenuItem::separator());
    }
    items.push(MenuItem::action("New Connection…", NewConnection));
    if active.is_some() {
        items.push(MenuItem::action("Edit Current Connection…", EditConnection));
    }
    items.push(MenuItem::action("Show Connections", ShowConnections));
    items.push(MenuItem::separator());
    items.push(MenuItem::action("Reload Settings", ReloadSettings));
    items
}

pub fn set(cx: &mut App, settings: &Settings, active: Option<&str>) {
    cx.set_menus(vec![
        Menu {
            name: "squeal".into(),
            items: vec![
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::separator(),
                MenuItem::action("Quit squeal", Quit),
            ],
        },
        Menu { name: "Connection".into(), items: connection_items(settings, active) },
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
    fn connection_menu_checks_the_active_one() {
        let c = |name: &str| Connection { name: name.into(), ..crate::db::driver_tests::conn("m", crate::settings::DbKind::Sqlite) };
        let s = Settings { connections: vec![c("a"), c("b")], ..Default::default() };
        assert_eq!(
            names(&connection_items(&s, Some("b"))),
            ["    a", "✓ b", "-", "New Connection…", "Edit Current Connection…", "Show Connections", "-", "Reload Settings"]
        );
        // Nothing active, nothing to edit; no connections, no list.
        assert!(!names(&connection_items(&s, None)).contains(&"Edit Current Connection…".to_string()));
        assert_eq!(names(&connection_items(&Settings::default(), None))[0], "New Connection…");
        // Folders are submenus, marked when they hold the active one.
        let f = |name: &str, folder: &[&str]| Connection { folder: folder.iter().map(|s| s.to_string()).collect(), ..c(name) };
        let s = Settings { connections: vec![f("p", &["work", "prod"]), f("d", &["work"]), c("t")], ..Default::default() };
        assert_eq!(names(&connection_items(&s, Some("p")))[..2], ["✓ work > ✓ prod > ✓ p,    d", "    t"]);
    }
}
