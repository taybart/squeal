//! Tabs (squeal/tabs.lua): the list nvim sends, ⌘1…⌘9 / <C-Tab> to move,
//! ⌘W to close (windows stay; unsaved text asks first; the last tab closes
//! the window).

use super::Live;
use crate::tabs::Tabs;
use std::time::Duration;

/// Run `lua` (a function body) in nvim and get what it returns, as a string.
fn eval(nv: &Live, lua: &str) -> String {
    nv.nvim.exec_lua(
        &format!("vim.rpcnotify(_G.squeal.chan(), 'squeal_cmd', {{ sub = '__eval', args = {{ tostring((function() {lua} end)()) }} }})"),
        vec![],
    );
    loop {
        let c = nv
            .cmds
            .recv_timeout(Duration::from_secs(5))
            .expect("eval result");
        if c.sub == "__eval" {
            return c.args[0].clone();
        }
    }
}

/// Tab lists until one satisfies `pred`.
fn tabs_until(nv: &Live, what: &str, pred: impl Fn(&Tabs) -> bool) -> Tabs {
    let mut last = None;
    loop {
        let Ok(c) = nv.tabs.recv_timeout(Duration::from_secs(5)) else {
            panic!("no tab list where {what}; last: {last:?}")
        };
        let t = Tabs::parse(&c.args[0]).expect("tab list");
        if pred(&t) {
            return t;
        }
        last = Some(t);
    }
}

fn current_name(t: &Tabs) -> Option<&str> {
    let cur = t.current?;
    t.list
        .iter()
        .find(|x| x.buf == cur)
        .map(|x| x.name.as_str())
}

#[test]
fn tab_keys_switch_and_close() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    nv.bootstrap();
    let dir = std::env::temp_dir().join(format!("squeal-tabs-{}", std::process::id()));
    for n in ["a.sql", "b.sql", "c.sql"] {
        nv.nvim.exec_lua(
            "vim.cmd.badd(...)",
            vec![dir.join(n).to_string_lossy().as_ref().into()],
        );
    }
    let t = tabs_until(&nv, "three files listed", |t| t.list.len() == 4);
    let names: Vec<&str> = t.list.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, ["", "a.sql", "b.sql", "c.sql"]);

    nv.nvim.input("<D-2>");
    tabs_until(&nv, "⌘2 on a.sql", |t| current_name(t) == Some("a.sql"));
    nv.nvim.input("<D-9>");
    tabs_until(&nv, "⌘9 on the last", |t| {
        current_name(t) == Some("c.sql")
    });
    nv.nvim.input("<C-Tab>");
    tabs_until(&nv, "<C-Tab> wraps to the first", |t| {
        current_name(t) == Some("")
    });
    nv.nvim.input("<C-S-Tab>");
    tabs_until(&nv, "<C-S-Tab> back to the last", |t| {
        current_name(t) == Some("c.sql")
    });

    // ⌘W with c.sql in both halves of a split: the split stays, on b.sql.
    nv.nvim.exec_lua("vim.cmd('vsplit')", vec![]);
    nv.nvim.input("<D-w>");
    let t = tabs_until(&nv, "c.sql closed", |t| t.list.len() == 3);
    assert_eq!(current_name(&t), Some("b.sql"));
    assert_eq!(eval(&nv, "return vim.fn.winnr('$')"), "2");
    assert_eq!(eval(&nv, "return vim.api.nvim_buf_get_name(vim.fn.winbufnr(1)) == vim.api.nvim_buf_get_name(vim.fn.winbufnr(2))"), "true");

    // A table tab with edits asks first: Cancel keeps it, Discard closes it.
    nv.nvim.exec_lua(
        "require('squeal.tabs').restore({ { table = 'things', conn = 'lite', text = '-- squeal: lite\\nselect 1' } }, 1)",
        vec![],
    );
    let t = tabs_until(&nv, "the table tab", |t| current_name(t) == Some("things"));
    let table = t.current.unwrap();
    assert!(t
        .list
        .iter()
        .any(|x| x.buf == table && x.table && x.conn.as_deref() == Some("lite")));
    nv.nvim.exec_lua(
        "vim.api.nvim_buf_set_lines(0, 1, 2, false, { 'select 2' })",
        vec![],
    );
    tabs_until(&nv, "the table tab is modified", |t| {
        t.list.iter().any(|x| x.buf == table && x.modified)
    });
    nv.nvim.input("<D-w>");
    nv.nvim.input("c");
    assert_eq!(
        eval(&nv, &format!("return vim.bo[{table}].buflisted")),
        "true",
        "cancelled"
    );
    nv.nvim.input("<D-w>");
    nv.nvim.input("d");
    let t = tabs_until(&nv, "the table tab closed", |t| !t.contains(table));
    assert_eq!(t.list.len(), 3);
    assert_eq!(
        eval(&nv, &format!("return vim.api.nvim_buf_is_valid({table})")),
        "false",
        "unwritten buffers are wiped"
    );
}

#[test]
fn restoring_a_session_reopens_tabs() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    nv.bootstrap();
    let dir = std::env::temp_dir().join(format!("squeal-restore-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.sql");
    std::fs::write(&file, "select 1;\n").unwrap();
    let file = file.canonicalize().unwrap().to_string_lossy().to_string();
    let gone = dir.join("deleted.sql").to_string_lossy().to_string();
    // What App::restore_session sends: a file, one that's since been
    // deleted (skipped), and a table tab, shown.
    let tabs = format!(
        r#"{{ {{ file = {file:?} }}, {{ file = {gone:?} }}, {{ table = 'users', conn = 'lite', text = "-- squeal: lite\nselect * from users" }} }}"#
    );
    nv.nvim.exec_lua(
        &format!("require('squeal.tabs').restore({tabs}, 3)"),
        vec![],
    );
    let t = tabs_until(&nv, "the session's tabs", |t| {
        t.list.len() == 2 && current_name(t) == Some("users")
    });
    assert_eq!(
        t.list[0].path.as_deref(),
        Some(file.as_str()),
        "the startup [No Name] is gone"
    );
    assert!(t.list[1].table && t.list[1].conn.as_deref() == Some("lite"));
    assert_eq!(
        t.list[1].text.as_deref(),
        Some("-- squeal: lite\nselect * from users")
    );
    assert_eq!(
        crate::session::saved_tabs(&t).0,
        [
            crate::session::SavedTab::File(file.clone()),
            crate::session::SavedTab::Table {
                conn: "lite".into(),
                label: "users".into(),
                text: "-- squeal: lite\nselect * from users".into()
            }
        ]
    );
    // Shown, so its select runs (only now: nothing ran before it was entered).
    loop {
        let c = nv
            .cmds
            .recv_timeout(Duration::from_secs(5))
            .expect("the table tab runs");
        if c.sub == "run" {
            break;
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// nvim has quit (squeal closes the window then): its channel is closed.
fn quits(nv: &Live) -> bool {
    use std::sync::mpsc::RecvTimeoutError;
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < until {
        if let Err(RecvTimeoutError::Disconnected) =
            nv.cmds.recv_timeout(Duration::from_millis(200))
        {
            return true;
        }
    }
    false
}

#[test]
fn cmd_w_on_the_last_tab_closes_the_window() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    nv.bootstrap();
    let dir = std::env::temp_dir().join(format!("squeal-lasttab-{}", std::process::id()));
    nv.nvim.exec_lua(
        "vim.cmd.edit(...)",
        vec![dir.join("only.sql").to_string_lossy().as_ref().into()],
    );
    tabs_until(&nv, "one tab", |t| current_name(t) == Some("only.sql"));
    // Unsaved text asks first: Cancel keeps it all.
    nv.nvim.exec_lua(
        "vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'x' })",
        vec![],
    );
    tabs_until(&nv, "it's modified", |t| t.list.iter().any(|x| x.modified));
    nv.nvim.input("<D-w>");
    nv.nvim.input("c");
    assert_eq!(
        eval(&nv, "return #require('squeal.tabs').list()"),
        "1",
        "cancelled"
    );
    // Don't save: the tab, then the window.
    nv.nvim.input("<D-w>");
    nv.nvim.input("D");
    assert!(quits(&nv), "nvim quit");
}

#[test]
fn cmd_w_with_no_tabs_closes_the_window() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    nv.bootstrap();
    nv.sync();
    // Only the empty [No Name] (the bar hides it): nothing to close but the window.
    nv.nvim.input("<D-w>");
    assert!(quits(&nv), "nvim quit");
}

#[test]
fn reorder_moves_tabs_and_new_ones_go_last() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    nv.bootstrap();
    let dir = std::env::temp_dir().join(format!("squeal-reorder-{}", std::process::id()));
    for n in ["a.sql", "b.sql", "c.sql"] {
        nv.nvim.exec_lua(
            "vim.cmd.edit(...)",
            vec![dir.join(n).to_string_lossy().as_ref().into()],
        );
    }
    let names = |t: &Tabs| t.list.iter().map(|x| x.name.clone()).collect::<Vec<_>>();
    let t = tabs_until(&nv, "three tabs", |t| t.list.len() == 3);
    let (a, b, c) = (t.list[0].buf, t.list[1].buf, t.list[2].buf);
    // What a drag of c to the front sends.
    nv.nvim.exec_lua(
        "require('squeal.tabs').reorder(...)",
        vec![rmpv::Value::Array(vec![c.into(), a.into(), b.into()])],
    );
    tabs_until(&nv, "c first", |t| names(t) == ["c.sql", "a.sql", "b.sql"]);
    // ⌘2 follows the bar's order; a new tab goes on the end.
    nv.nvim.exec_lua("require('squeal.tabs').go(2)", vec![]);
    tabs_until(&nv, "on a", |t| current_name(t) == Some("a.sql"));
    nv.nvim.exec_lua(
        "vim.cmd.edit(...)",
        vec![dir.join("d.sql").to_string_lossy().as_ref().into()],
    );
    tabs_until(&nv, "d last", |t| {
        names(t) == ["c.sql", "a.sql", "b.sql", "d.sql"]
    });
}
