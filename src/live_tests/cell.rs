//! The cell editor float (`E`, multi-line values) against a real nvim: it
//! closes on `<Esc>`, on leaving its window and on squeal's close (a pane
//! click), sending a changed value back; `:q!` discards.

use super::Live;
use std::time::Duration;

#[test]
fn cell_float_closes_and_keeps_or_discards() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    nv.bootstrap();
    let open = |text: &str| {
        nv.nvim.exec_lua(
            "require('squeal.cell').open('r1:c2', ..., '', 'content · row 2')",
            vec![text.into()],
        );
        nv.sync();
    };
    // The next `cell` message, or None if none comes within `wait`.
    let cell = |wait: Duration| loop {
        match nv.cmds.recv_timeout(wait) {
            Ok(c) if c.sub == "cell" => return Some(c.lines),
            Ok(_) => continue,
            Err(_) => return None,
        }
    };
    let is_open = || {
        nv.nvim.exec_lua(
            "require('squeal').notify({ sub = 'probe', args = { tostring(require('squeal.cell').is_open()) .. ' ' .. #vim.api.nvim_list_wins() } })",
            vec![],
        );
        loop {
            let c = nv.cmds.recv_timeout(Duration::from_secs(5)).expect("probe");
            if c.sub == "probe" {
                return c.args[0].clone();
            }
        }
    };
    let set = |line: &str| {
        nv.nvim.exec_lua(
            "vim.api.nvim_buf_set_lines(0, 0, -1, false, { ... })",
            vec![line.into()],
        );
        nv.sync();
    };

    // <Esc> in normal mode: closed, the change sent.
    open("a\nb");
    set("changed");
    nv.nvim.input("<Esc>");
    assert_eq!(
        cell(Duration::from_secs(5)),
        Some(vec!["changed".to_string()])
    );
    assert_eq!(is_open(), "false 1");

    // Unchanged: closes without sending anything.
    open("a\nb");
    nv.nvim.input("<Esc>");
    nv.sync();
    assert_eq!(cell(Duration::from_millis(300)), None);
    assert_eq!(is_open(), "false 1");

    // Leaving its window (a click elsewhere in the editor) keeps it.
    open("a\nb");
    set("left");
    nv.nvim.input("<C-w>p");
    assert_eq!(cell(Duration::from_secs(5)), Some(vec!["left".to_string()]));
    assert_eq!(is_open(), "false 1");

    // squeal's close (a click in a pane) keeps it.
    open("a\nb");
    set("pane");
    nv.nvim.exec_lua("require('squeal.cell').close()", vec![]);
    assert_eq!(cell(Duration::from_secs(5)), Some(vec!["pane".to_string()]));
    assert_eq!(is_open(), "false 1");

    // :q! throws it away.
    open("a\nb");
    set("thrown");
    nv.nvim.input(":q!<CR>");
    nv.sync();
    assert_eq!(cell(Duration::from_millis(300)), None);
    assert_eq!(is_open(), "false 1");
}
