use super::*;
use crate::settings::Source;

fn e(name: &str, folder: &[&str], label: Option<&str>, summary: &str) -> ConnEntry {
    let folder: Vec<String> = folder.iter().map(|s| s.to_string()).collect();
    ConnEntry {
        // Picked by its full name, folders first (as settings.rs names it).
        name: crate::settings::qualified(&folder, name),
        label: label.map(Into::into),
        color: None,
        summary: summary.into(),
        source: Source::Settings,
        folder,
        production: false,
    }
}

fn launcher() -> Launcher {
    let mut l = Launcher::new(
        vec![
            e(
                "api prod",
                &["work"],
                Some("PROD"),
                "postgres · db.internal/app",
            ),
            e("api dev", &["work"], None, "postgres · localhost/app_dev"),
            e("notes", &[], None, "sqlite · ~/notes.db"),
            e("pi", &["home"], None, "sqlite · /srv/pi.db via ssh pi"),
        ],
        None,
        Some("notes"),
    );
    l.place((0, 0, 80, 20));
    l
}

fn names(l: &Launcher) -> Vec<String> {
    l.items()
        .iter()
        .map(|i| match i {
            Item::Conn(e, _) => l.entry(*e).name.clone(),
            Item::Clip => "clip".into(),
            Item::Folder(f, _) => format!("▸{}", l.folder(*f).join(":")),
            Item::New => "new".into(),
        })
        .collect()
}

fn typed(l: &mut Launcher, s: &str) {
    for c in s.chars() {
        l.key(&if c == ' ' {
            "<Space>".to_string()
        } else {
            c.to_string()
        });
    }
}

#[test]
fn lists_by_folder_with_the_default_selected() {
    let l = launcher();
    assert_eq!(
        names(&l),
        ["notes", "home:pi", "work:api dev", "work:api prod", "new"]
    );
    assert_eq!(names(&l)[l.cursor], "notes");
}

#[test]
fn fuzzy_over_name_folder_badge_and_target() {
    let mut l = launcher();
    typed(&mut l, "apd");
    assert_eq!(names(&l)[0], "work:api dev", "{:?}", names(&l));
    assert!(
        matches!(&l.items()[0], Item::Conn(_, hits) if *hits == vec![5, 6, 9]),
        "{:?}",
        l.items()[0]
    );
    // Words each match somewhere: folder, then host.
    l.key("<C-u>");
    typed(&mut l, "work internal");
    assert_eq!(names(&l), ["work:api prod", "new"]);
    // The badge and what it points at.
    l.key("<C-u>");
    typed(&mut l, "PROD");
    assert_eq!(names(&l)[0], "work:api prod");
    l.key("<C-u>");
    typed(&mut l, "ssh");
    assert_eq!(names(&l), ["home:pi", "new"]);
    // No match: only `+ new connection`, and ↵ there opens the form.
    typed(&mut l, "zzz");
    assert_eq!(names(&l), ["new"]);
    assert_eq!(l.key("<CR>"), LauncherOutcome::New(vec![]));
    // <C-w> drops the last word.
    l.key("<C-w>");
    assert_eq!(l.query, "");
}

#[test]
fn keys() {
    let mut l = launcher();
    assert_eq!(l.key("<CR>"), LauncherOutcome::Connect("notes".into()));
    l.key("<C-n>");
    assert_eq!(l.key("<CR>"), LauncherOutcome::Connect("home:pi".into()));
    assert_eq!(l.key("<C-e>"), LauncherOutcome::Edit("home:pi".into()));
    assert_eq!(l.selected_folder(), vec!["home".to_string()]);
    l.key("<Up>");
    l.key("<Up>");
    assert_eq!(l.cursor, 0, "stops at the top");
    // j and k are letters here.
    typed(&mut l, "jk");
    assert_eq!(l.query, "jk");
    l.key("<BS>");
    assert_eq!(l.query, "j");
    assert_eq!(l.key(":"), LauncherOutcome::Cmdline);
    assert_eq!(l.key("<Esc>"), LauncherOutcome::Close);
}

#[test]
fn clipboard_row_and_reload() {
    let mut l = launcher();
    l.set_clipboard(Some("postgres://u@h/x".into()));
    assert_eq!(names(&l)[0], "clip");
    assert_eq!(names(&l)[l.cursor], "notes", "the cursor stays put");
    l.key("<Up>");
    assert_eq!(
        l.key("<CR>"),
        LauncherOutcome::Connect("postgres://u@h/x".into())
    );
    // Typing hides it.
    typed(&mut l, "n");
    assert!(!names(&l).contains(&"clip".to_string()));
    // A reload keeps the cursor on the same connection.
    l.key("<C-u>");
    l.key("<Down>");
    l.key("<Down>");
    assert_eq!(names(&l)[l.cursor], "home:pi");
    l.set_entries(vec![e("pi", &["home"], None, ""), e("a", &[], None, "")]);
    assert_eq!(names(&l)[l.cursor], "home:pi");
}

#[test]
fn clicks() {
    let mut l = launcher();
    let y = list_y();
    assert_eq!(l.click(5, y + 1), LauncherOutcome::None);
    assert_eq!(l.cursor, 1);
    assert_eq!(
        l.click(5, y + 1),
        LauncherOutcome::Connect("home:pi".into())
    );
    assert_eq!(l.click(5, 0), LauncherOutcome::None);
    assert_eq!(l.click(200, 5), LauncherOutcome::Close);
}

#[test]
fn delete() {
    let mut l = Launcher::new(
        vec![
            from("saved", Source::Squeal),
            from("in settings", Source::Settings),
            from("unsaved", Source::Temp),
        ],
        None,
        None,
    );
    l.place((0, 0, 80, 20));
    let at = |l: &mut Launcher, n: &str| l.cursor = names(l).iter().position(|x| x == n).unwrap();
    // connections.lua: asks, y deletes; any other key keeps it (and isn't typed).
    at(&mut l, "saved");
    assert_eq!(l.key("<C-x>"), LauncherOutcome::None);
    assert_eq!(l.confirm_delete.as_deref(), Some("saved"));
    assert_eq!(l.key("n"), LauncherOutcome::None);
    assert_eq!((l.confirm_delete.as_deref(), l.query.as_str()), (None, ""));
    l.key("<C-x>");
    assert_eq!(l.key("y"), LauncherOutcome::Delete("saved".into()));
    // config.lua: a notice. Unsaved: no need to ask.
    at(&mut l, "in settings");
    assert!(matches!(l.key("<C-x>"), LauncherOutcome::Notify(_)));
    at(&mut l, "unsaved");
    assert_eq!(l.key("<C-x>"), LauncherOutcome::Delete("unsaved".into()));
}

fn from(name: &str, source: Source) -> ConnEntry {
    ConnEntry {
        source,
        ..e(name, &[], None, "")
    }
}

#[test]
fn folders_open_windows() {
    let mut l = launcher();
    l.set_folders(vec![vec!["home".into()], vec!["work".into()]]);
    // After the connections, with how many are in each.
    let n = names(&l);
    assert_eq!(n[n.len() - 3..], ["▸home", "▸work", "new"]);
    assert_eq!(l.folder_count(1), 2);
    // Typing its name puts the folder ahead of what's in it.
    typed(&mut l, "work");
    assert_eq!(names(&l)[..3], ["▸work", "work:api dev", "work:api prod"]);
    // ↵: this window shows just it; ⌘N (the view asks): a window for it.
    assert_eq!(l.key("<CR>"), LauncherOutcome::Folder(vec!["work".into()]));
    assert_eq!(l.for_new_window(), NewWindow::Folder(vec!["work".into()]));
    // ⇧⌘N on it: a new connection in that folder.
    assert_eq!(l.selected_folder(), vec!["work".to_string()]);
    // On a connection, ⌘N: a window connected to it.
    l.key("<Down>");
    assert_eq!(
        l.for_new_window(),
        NewWindow::Connect("work:api dev".into())
    );
    // On `+ new connection`: just a new window.
    l.key("<C-u>");
    typed(&mut l, "zzz");
    assert_eq!(l.for_new_window(), NewWindow::Empty);
}
