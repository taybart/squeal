//! squeal's keys in nvim: <C-w>h/j/k/l moves between nvim windows and, past
//! the last one, into squeal's panes; your own mappings win.

use super::Live;
use crate::app;
use crate::panes::Focus;
use crate::settings::{Loaded, Settings};
use crate::workspace::Workspace;
use std::time::Duration;

#[test]
fn ctrl_w_past_the_edge_focuses_panes() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let (dtx, _drx) = std::sync::mpsc::channel();
    let worker = crate::db::worker::Worker::spawn(move |r| {
        // Completion's schema (sent alongside the tables) isn't what these wait for.
        if !matches!(r, crate::db::worker::JobResult::Schema { .. }) {
            let _ = dtx.send(r);
        }
    });
    let mut app = app::App::new(nv.nvim.clone(), worker);
    // A mapping of the user's own (a Lua function) must survive setup.
    nv.nvim.exec_lua(
        "vim.keymap.set('n', '<C-w>k', function() vim.g.mine = 1 end, { desc = 'mine' })",
        vec![],
    );
    nv.bootstrap();
    app.on_settings(Loaded::Ok(Settings::default()));
    let mut ws = Workspace::new();
    ws.sync(&mut app);
    ws.set_focus(Focus::Editor);

    let focus_cmd = |app: &mut app::App, ws: &mut Workspace| {
        let c = nv
            .cmds
            .recv_timeout(Duration::from_secs(5))
            .expect("a focus command");
        assert_eq!(c.sub, "focus");
        app.handle(&c);
        ws.sync(app);
    };
    // One nvim window: <C-w>h goes to the explorer.
    nv.nvim.input("<C-w>h");
    focus_cmd(&mut app, &mut ws);
    assert_eq!(ws.focus, Focus::Explorer);

    // With a split, <C-w>l / <C-w><C-l> move inside nvim; past the right edge
    // there's no pane, so nothing changes.
    ws.set_focus(Focus::Editor);
    nv.nvim.exec_lua("vim.cmd('vsplit')", vec![]);
    nv.sync();
    nv.nvim.input("<C-w><C-l>");
    nv.sync();
    nv.nvim.exec_lua("vim.rpcnotify(_G.squeal.chan(), 'squeal_cmd', { sub = '__win', args = { tostring(vim.fn.winnr()) } })", vec![]);
    let c = nv.cmds.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(
        (c.sub.as_str(), c.args[0].as_str()),
        ("__win", "2"),
        "moved to the right window, not to a pane"
    );
    nv.nvim.input("<C-w>l");
    focus_cmd(&mut app, &mut ws);
    assert_eq!(ws.focus, Focus::Editor);
    // <C-w>j with no results yet: stays in the editor.
    nv.nvim.input("<C-w>j");
    focus_cmd(&mut app, &mut ws);
    assert_eq!(ws.focus, Focus::Editor);

    // The user's <C-w>k is theirs.
    nv.nvim.input("<C-w>k");
    nv.nvim.exec_lua("vim.rpcnotify(_G.squeal.chan(), 'squeal_cmd', { sub = '__mine', args = { tostring(vim.g.mine) } })", vec![]);
    let c = nv.cmds.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!((c.sub.as_str(), c.args[0].as_str()), ("__mine", "1"));
}

/// ⌘V pastes the clipboard (+) in insert mode and on the cmdline instead of
/// typing `<D-v>`; ⌘C copies a visual selection. A fake clipboard provider
/// keeps the test off your real clipboard.
#[test]
fn cmd_v_pastes_and_cmd_c_copies() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    nv.nvim.exec_lua(
        "local clip = { {}, 'v' }
         vim.g.clipboard = {
           name = 'squeal-test',
           copy = { ['+'] = function(lines, t) clip = { lines, t } end, ['*'] = function(lines, t) clip = { lines, t } end },
           paste = { ['+'] = function() return clip end, ['*'] = function() return clip end },
           cache_enabled = false,
         }",
        vec![],
    );
    nv.bootstrap();
    let ask = |lua: &str| {
        nv.nvim.exec_lua(&format!("vim.rpcnotify(_G.squeal.chan(), 'squeal_cmd', {{ sub = '__q', args = {{ {lua} }} }})"), vec![]);
        loop {
            let c = nv
                .cmds
                .recv_timeout(Duration::from_secs(5))
                .expect("answer");
            if c.sub == "__q" {
                return c.args.first().cloned().unwrap_or_default();
            }
        }
    };
    nv.nvim.exec_lua("vim.fn.setreg('+', 'id 42')", vec![]);
    nv.set_lines(0, -1, &["where id = "], 1);
    nv.nvim.input("A<D-v><Esc>");
    nv.sync();
    assert_eq!(ask("vim.api.nvim_get_current_line()"), "where id = id 42");

    nv.nvim.input(":<D-v>");
    nv.wait("pasted into the cmdline", |f| {
        f.ext
            .cmdlines
            .last()
            .is_some_and(|c| crate::ext::line_text(&c.content) == "id 42")
    });
    nv.nvim.input("<Esc>");

    nv.set_lines(0, -1, &["hello world"], 1);
    nv.nvim.input("0vee<D-c>");
    nv.sync();
    assert_eq!(ask("vim.fn.getreg('+')"), "hello world");
}

/// ⌘K opens `:Squeal ` in the cmdline from normal, insert and visual mode;
/// ⇧⌘K picks a subcommand and then its argument with vim.ui.select.
#[test]
fn cmd_k_cmdline_and_shift_cmd_k_picker() {
    use crate::ext::line_text;
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    nv.bootstrap();
    nv.wait("first frame", |_| true);
    let cmdline_is = |want: &'static str| {
        nv.wait(want, |f| {
            f.ext
                .cmdlines
                .last()
                .is_some_and(|c| line_text(&c.content) == want)
        });
    };
    nv.nvim.input("<D-k>");
    cmdline_is("Squeal ");
    nv.nvim.input("explorer<CR>");
    assert_eq!(
        nv.cmds.recv_timeout(Duration::from_secs(5)).unwrap().sub,
        "explorer"
    );
    // From insert mode (and back to insert after).
    nv.nvim.input("i<D-k>");
    cmdline_is("Squeal ");
    nv.nvim.input("<Esc><Esc>");
    // A selection keeps its range.
    nv.set_lines(0, -1, &["select 1;", "select 2;"], 2);
    nv.nvim.input("ggVj<D-k>");
    cmdline_is("'<,'>Squeal ");
    nv.nvim.input("<Esc>");

    // The picker: a stand-in vim.ui.select that records and chooses.
    nv.nvim.exec_lua(
        "_G.picks = {}
         vim.ui.select = function(items, opts, cb)
           local want = opts.prompt == 'Squeal' and 'connect' or 'pg dev'
           for _, it in ipairs(items) do
             local label = opts.format_item and opts.format_item(it) or it
             if label:find(want, 1, true) == 1 then table.insert(_G.picks, label); return cb(it) end
           end
           cb(nil)
         end
         require('squeal').set_complete('connections', { 'lite', 'pg dev' })",
        vec![],
    );
    // nvim_input is "fast" and can overtake the queued stub; wait for it.
    nv.sync();
    nv.nvim.input("<D-S-k>");
    let c = nv
        .cmds
        .recv_timeout(Duration::from_secs(5))
        .expect("picked command");
    assert_eq!(
        (c.sub.as_str(), c.args.join(" ")),
        ("connect", "pg dev".into())
    );
    // A subcommand with a typed argument goes to the cmdline instead.
    nv.nvim.exec_lua(
        "vim.ui.select = function(items, opts, cb)
           for _, it in ipairs(items) do if it.name == 'new' then return cb(it) end end
         end",
        vec![],
    );
    nv.sync();
    nv.nvim.input("<D-S-k>");
    cmdline_is("Squeal new ");
}

#[test]
fn keys_setting_remaps_in_nvim_and_panes() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let (dtx, _drx) = std::sync::mpsc::channel();
    let worker = crate::db::worker::Worker::spawn(move |r| {
        // Completion's schema (sent alongside the tables) isn't what these wait for.
        if !matches!(r, crate::db::worker::JobResult::Schema { .. }) {
            let _ = dtx.send(r);
        }
    });
    let mut app = app::App::new(nv.nvim.clone(), worker);
    nv.bootstrap();
    let keys = vec![("<C-f>".to_string(), "<C-w>".to_string())];
    app.on_settings(Loaded::Ok(Settings {
        keys,
        ..Default::default()
    }));
    // What config.lua's loader does with the same table.
    nv.nvim
        .exec_lua("_G.squeal.apply_keys({ ['<C-f>'] = '<C-w>' })", vec![]);
    nv.sync();
    let mut ws = Workspace::new();
    ws.sync(&mut app);
    ws.set_focus(Focus::Editor);

    // In nvim: <C-f>h is <C-w>h, so past the only window it's the explorer.
    nv.nvim.input("<C-f>h");
    let c = nv
        .cmds
        .recv_timeout(Duration::from_secs(5))
        .expect("a focus command");
    assert_eq!(c.sub, "focus");
    app.handle(&c);
    ws.sync(&mut app);
    assert_eq!(ws.focus, Focus::Explorer);

    // In a pane: <C-f>l is <C-w>l, back to the editor.
    ws.pane_key("<C-f>", &mut app);
    ws.pane_key("l", &mut app);
    assert_eq!(ws.focus, Focus::Editor);

    // A reload without `keys` takes the nvim map away again.
    nv.nvim.exec_lua("_G.squeal.apply_keys(nil)", vec![]);
    nv.nvim.exec_lua(
        "vim.rpcnotify(_G.squeal.chan(), 'squeal_cmd', { sub = '__map', args = { vim.fn.maparg('<C-f>', 'n') } })",
        vec![],
    );
    let c = nv.cmds.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!((c.sub.as_str(), c.args[0].as_str()), ("__map", ""));
}

#[test]
fn bd_from_a_pane_hides_it() {
    use crate::workspace::Action;
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let (dtx, _drx) = std::sync::mpsc::channel();
    let worker = crate::db::worker::Worker::spawn(move |r| {
        let _ = dtx.send(r);
    });
    let mut app = app::App::new(nv.nvim.clone(), worker);
    nv.nvim.exec_lua(
        "vim.g.mapleader = ' '; vim.keymap.set('n', '<leader>d', ':bp <BAR> bd #<cr>')",
        vec![],
    );
    nv.bootstrap();
    app.on_settings(Loaded::Ok(Settings::default()));
    // bootstrap's sync drained init.lua's `leader` message.
    app.leader = " ".into();
    let mut ws = Workspace::new();
    ws.sync(&mut app);
    let buf = || {
        nv.nvim
            .exec_lua("vim.rpcnotify(_G.squeal.chan(), 'squeal_cmd', { sub = '__buf', args = { tostring(vim.api.nvim_get_current_buf()) } })", vec![]);
        nv.cmds.recv_timeout(Duration::from_secs(5)).unwrap().args[0].clone()
    };
    let before = buf();
    let hidden = |app: &mut app::App, ws: &mut Workspace| {
        let c = nv.cmds.recv_timeout(Duration::from_secs(5)).expect("hide");
        assert_eq!((c.sub.as_str(), c.args[0].as_str()), ("explorer", "hide"));
        app.handle(&c);
        ws.sync(app);
        assert!(!ws.explorer_open);
        assert_eq!(ws.focus, Focus::Editor);
    };

    // `:bd` typed in the explorer hides it; the editor's buffer stays.
    ws.explorer_open = true;
    ws.set_focus(Focus::Explorer);
    let Action::Feed(keys) = ws.pane_key(":", &mut app) else {
        panic!(": should go to nvim")
    };
    nv.nvim.input(&keys);
    nv.nvim.input("bd<CR>");
    hidden(&mut app, &mut ws);
    assert_eq!(buf(), before);

    // `<leader>d` there runs into the user's `:bp | bd #` map: hides it too.
    ws.explorer_open = true;
    ws.set_focus(Focus::Explorer);
    assert!(matches!(ws.pane_key(" ", &mut app), Action::None));
    let Action::Feed(keys) = ws.pane_key("d", &mut app) else {
        panic!("<leader>d should go to nvim")
    };
    nv.nvim.input(&keys);
    hidden(&mut app, &mut ws);
    assert_eq!(buf(), before);

    // `:bd` from the editor still deletes the buffer, not a pane.
    ws.explorer_open = true;
    nv.nvim.exec_lua("vim.cmd.edit('squeal-bd-test')", vec![]);
    // Typed after it, so it runs after it (exec_lua could jump the queue).
    nv.nvim.input(":bd<CR>:lua vim.rpcnotify(_G.squeal.chan(), 'squeal_cmd', { sub = '__listed', args = { tostring(vim.fn.buflisted('squeal-bd-test')) } })<CR>");
    let c = nv.cmds.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!((c.sub.as_str(), c.args[0].as_str()), ("__listed", "0"));
    assert!(ws.explorer_open);
}

/// <C-w><Space> sends nvim's windows; the picker labels them after the
/// explorer, and a label makes that window nvim's current one.
#[test]
fn ctrl_w_space_picks_a_window() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let (dtx, _drx) = std::sync::mpsc::channel();
    let worker = crate::db::worker::Worker::spawn(move |r| {
        let _ = dtx.send(r);
    });
    let mut app = app::App::new(nv.nvim.clone(), worker);
    nv.bootstrap();
    app.on_settings(Loaded::Ok(Settings {
        window_picker: crate::settings::WindowPicker::Labels,
        ..Default::default()
    }));
    let mut ws = Workspace::new();
    ws.sync(&mut app);
    // No connection: the launcher is up, and the labels don't go over it.
    ws.launcher = None;
    ws.compute(120, 40);
    ws.set_focus(Focus::Editor);
    nv.nvim.exec_lua("vim.cmd('vsplit')", vec![]);
    nv.sync();

    nv.nvim.input("<C-w><Space>");
    let c = nv.cmds.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(c.sub, "pick_window");
    app.handle(&c);
    ws.sync(&mut app);
    let labels: Vec<char> = ws
        .picker
        .as_ref()
        .unwrap()
        .items
        .iter()
        .map(|i| i.0)
        .collect();
    assert_eq!(labels, vec!['a', 's', 'd'], "explorer + two nvim windows");

    // `d`: the right-hand window (vsplit left the cursor in the left one).
    ws.picker_key("d", &mut app);
    assert_eq!((ws.picker.is_none(), ws.focus), (true, Focus::Editor));
    nv.sync();
    nv.nvim.exec_lua("vim.rpcnotify(_G.squeal.chan(), 'squeal_cmd', { sub = '__win', args = { tostring(vim.fn.winnr()) } })", vec![]);
    let c = nv.cmds.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!((c.sub.as_str(), c.args[0].as_str()), ("__win", "2"));
}

/// `ui.window_picker = 'fuzzy'` (the default): <C-w><Space> lists windows
/// and panes in vim.ui.select (stubbed here to pick the first), focus goes
/// to nvim while it's up and to the pick after.
#[test]
fn ctrl_w_space_fuzzy_lists_in_ui_select() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let (dtx, _drx) = std::sync::mpsc::channel();
    let worker = crate::db::worker::Worker::spawn(move |r| {
        let _ = dtx.send(r);
    });
    let mut app = app::App::new(nv.nvim.clone(), worker);
    nv.bootstrap();
    app.on_settings(Loaded::Ok(Settings::default()));
    let mut ws = Workspace::new();
    ws.sync(&mut app);
    ws.launcher = None;
    ws.compute(120, 40);
    nv.nvim.exec_lua(
        "vim.ui.select = function(items, opts, cb) \
           vim.g.listed = vim.tbl_map(opts.format_item, items) cb(items[1]) end",
        vec![],
    );
    nv.nvim.exec_lua("vim.cmd('vsplit')", vec![]);
    nv.sync();
    ws.set_focus(Focus::Results); // no results: stays in the editor
    nv.nvim.input("<C-w><Space>");
    let next = |sub: &str| loop {
        let c = nv.cmds.recv_timeout(Duration::from_secs(5)).unwrap();
        if c.sub == sub {
            return c;
        }
    };
    let c = next("pick_window");
    app.handle(&c);
    ws.sync(&mut app);
    assert_eq!(ws.picker, None, "no letters");
    let c = next("window_picked");
    assert_eq!(c.args, vec!["pane:explorer".to_string()]);
    app.handle(&c);
    ws.sync(&mut app);
    assert_eq!(ws.focus, Focus::Explorer);
    nv.nvim.exec_lua(
        "vim.rpcnotify(_G.squeal.chan(), 'squeal_cmd', { sub = '__listed', args = vim.g.listed })",
        vec![],
    );
    let c = next("__listed");
    assert_eq!(c.args.len(), 3, "explorer and two windows: {:?}", c.args);
    assert_eq!(c.args[0], "[explorer]");
}
