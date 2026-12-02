//! Drives a real `nvim --embed --clean` with ext_cmdline/popupmenu/messages
//! and checks our model against what nvim actually sends (not just the docs).
//! Skips quietly if no `nvim` binary is on PATH.

use crate::app;
use crate::commands;
use crate::ext::line_text;
use crate::grid::{Frame, UiState};
use crate::rpc::{self, Incoming};
use crate::settings::{self, Loaded};
use rmpv::Value;
use std::sync::mpsc;
use std::time::Duration;

mod colors;
mod complete;
mod context_menu;
mod form;
mod grid_edit;
mod keys;
mod multigrid;
mod onepassword;
mod pane_windows;
mod production;
mod scratch;
mod tabs;
mod uri;
mod watcher;

struct Live {
    nvim: rpc::Nvim,
    frames: mpsc::Receiver<Frame>,
    cmds: mpsc::Receiver<commands::AppCommand>,
    /// `buffer` events (entering a buffer with a header), kept apart so
    /// they don't land where a test waits for its `:Squeal` command.
    buffers: mpsc::Receiver<commands::AppCommand>,
    /// `tabs` lists (squeal/tabs.lua), apart for the same reason.
    tabs: mpsc::Receiver<commands::AppCommand>,
    settings: mpsc::Receiver<Loaded>,
    _child: std::process::Child,
}

impl Live {
    fn start() -> Option<Self> {
        Self::start_with(true)
    }

    fn start_with(multigrid: bool) -> Option<Self> {
        let (nvim, child, stdout) =
            rpc::spawn(&if std::env::var("SQUEAL_LIVE_USER_CONFIG").is_ok() {
                vec!["-n".to_string()]
            } else {
                vec!["--clean".to_string(), "-n".to_string()]
            })
            .ok()?;
        let (tx, rx) = mpsc::channel();
        let (ctx, crx) = mpsc::channel();
        let (stx, srx) = mpsc::channel();
        let (btx, brx) = mpsc::channel();
        let (ttx, trx) = mpsc::channel();
        let n = nvim.clone();
        std::thread::spawn(move || {
            let mut ui = UiState::default();
            rpc::read_loop(stdout, n, |msg| {
                if let Incoming::Notification(m, p) = msg {
                    if m == "redraw" {
                        if let Some(f) = ui.apply_redraw(p) {
                            let _ = tx.send(f);
                        }
                    } else if m == "squeal_hl" {
                        if let Some(f) = ui.apply_extra_hl(&p) {
                            let _ = tx.send(f);
                        }
                    } else if m == "nvim_error_event" {
                        eprintln!("nvim error: {p:?}");
                    } else if m == "squeal_settings" {
                        let _ = stx.send(settings::parse(&p));
                    } else if m == "squeal_cmd" {
                        if let Some(c) = commands::parse(&p) {
                            let _ = match c.sub.as_str() {
                                "buffer" => btx.send(c),
                                "tabs" => ttx.send(c),
                                _ => ctx.send(c),
                            };
                        }
                    }
                }
            });
        });
        nvim.ui_attach(80, 24, true, multigrid);
        Some(Self {
            nvim,
            frames: rx,
            cmds: crx,
            buffers: brx,
            tabs: trx,
            settings: srx,
            _child: child,
        })
    }

    /// Define `:Squeal` and wait until nvim has run it. `nvim_input` is a
    /// "fast" call that can overtake queued `exec_lua`, so typing `:Squeal …`
    /// right after bootstrapping can hit an undefined command.
    fn bootstrap(&self) {
        commands::bootstrap(&self.nvim);
        self.sync();
    }

    /// Wait until nvim has run everything sent with `exec_lua` so far.
    fn sync(&self) {
        self.nvim.exec_lua(
            "vim.rpcnotify(_G.squeal.chan(), 'squeal_cmd', { sub = '__ready' })",
            vec![],
        );
        loop {
            let c = self
                .cmds
                .recv_timeout(Duration::from_secs(5))
                .expect("nvim ran the queued lua");
            if c.sub == "__ready" {
                return;
            }
        }
    }

    /// Replace lines `start..end` (0-based, end exclusive, -1 = to the end)
    /// of the current buffer, put the cursor on 1-based `row`, and wait.
    /// Tests don't type text in insert mode: the user's lazy-loaded insert
    /// plugins (e.g. blink mapping `<C-n>` on InsertEnter) race the
    /// `<C-\><C-n>` that leaves it, and an `<Esc>` right before `:` reads as
    /// `<M-:>`. Either way `:Squeal …` ends up typed into the buffer.
    fn set_lines(&self, start: i64, end: i64, lines: &[&str], row: i64) {
        let lines = Value::Array(lines.iter().map(|l| Value::from(*l)).collect());
        self.nvim.exec_lua(
            "local s, e, l, row = ...; vim.api.nvim_buf_set_lines(0, s, e, false, l); vim.api.nvim_win_set_cursor(0, { row, 0 })",
            vec![start.into(), end.into(), lines, row.into()],
        );
        self.sync();
    }

    /// Wait for a frame matching `pred`, up to 5s.
    fn wait(&self, what: &str, pred: impl Fn(&Frame) -> bool) -> Frame {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match self.frames.recv_timeout(left) {
                Ok(f) if pred(&f) => return f,
                Ok(_) => {}
                Err(_) => panic!("timed out waiting for: {what}"),
            }
        }
    }
}

#[test]
fn ext_events_from_real_nvim() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };

    // Highlight groups for styling our popovers.
    nv.wait("hl_group_set Pmenu", |f| {
        f.ext.hl_groups.contains_key("Pmenu")
    });

    // Cmdline: typed text, cursor position, firstc.
    nv.nvim.input(":echo 'hello'");
    let f = nv.wait("cmdline content", |f| {
        f.ext
            .cmdlines
            .last()
            .is_some_and(|c| line_text(&c.content) == "echo 'hello'")
    });
    let cl = f.ext.cmdlines.last().unwrap();
    assert_eq!(cl.firstc, ":");
    assert_eq!(cl.pos, "echo 'hello'".len());

    // Submitting hides the cmdline and shows the message.
    nv.nvim.input("<CR>");
    let f = nv.wait("echo message", |f| {
        f.ext
            .messages
            .iter()
            .any(|m| line_text(&m.content) == "hello")
    });
    assert!(f.ext.cmdlines.is_empty());
    let m = f
        .ext
        .messages
        .iter()
        .find(|m| line_text(&m.content) == "hello")
        .unwrap();
    assert_eq!(m.kind, "echo");

    // Errors come through with an error kind.
    nv.nvim.input(":definitelynotacommand<CR>");
    nv.wait("error message", |f| {
        f.ext.messages.iter().any(|m| m.kind == "emsg")
    });

    // Cmdline completion goes to ext_popupmenu, anchored to the cmdline (grid -1).
    nv.nvim.input(":colorscheme <Tab>");
    let f = nv.wait("wildmenu popupmenu", |f| f.ext.pum.is_some());
    let pum = f.ext.pum.as_ref().unwrap();
    assert_eq!(pum.grid, -1);
    assert!(
        pum.items.iter().any(|i| i.word == "default"),
        "items: {:?}",
        pum.items.len()
    );
    nv.nvim.input("<Esc>");
    nv.wait("cmdline + pum hidden", |f| {
        f.ext.cmdlines.is_empty() && f.ext.pum.is_none()
    });

    // :messages -> msg_history_show
    nv.nvim.input(":messages<CR>");
    let f = nv.wait("history", |f| f.ext.history_seq > 0);
    // (:echo isn't kept in history; the E492 error is.)
    assert!(
        f.ext
            .history
            .iter()
            .any(|m| line_text(&m.content).contains("definitelynotacommand")),
        "history: {:?}",
        f.ext
            .history
            .iter()
            .map(|m| line_text(&m.content))
            .collect::<Vec<_>>()
    );

    // Insert-mode completion (no plugins in --clean): popupmenu on the grid.
    nv.nvim.input("ihello help helium<CR>he<C-n>");
    let f = nv.wait("insert popupmenu", |f| {
        f.ext.pum.as_ref().is_some_and(|p| p.grid != -1)
    });
    let pum = f.ext.pum.as_ref().unwrap();
    assert_eq!(pum.row, 1);
    assert!(pum.items.len() >= 3);

    // showmode is externalized too.
    assert!(
        line_text(&f.ext.showmode).contains("INSERT")
            || line_text(&f.ext.showmode).contains("Keyword")
    );
}

#[test]
fn squeal_commands_round_trip() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    nv.bootstrap();
    commands::set_completion(
        &nv.nvim,
        "scripts",
        &["Acme/users.sql".into(), "scratch.sql".into()],
    );

    // Completion opens as you type (wildtrigger) and matches fuzzily: no <Tab>.
    nv.nvim.input(":Sqel");
    nv.wait("fuzzy command pum while typing", |f| {
        f.ext
            .pum
            .as_ref()
            .is_some_and(|p| p.items.iter().any(|i| i.word == "Squeal"))
    });
    nv.nvim.input("<Esc>");

    // Subcommand completion comes through ext_popupmenu like any cmdline completion.
    nv.nvim.input(":Squeal <Tab>");
    let subs: Vec<String> = commands::SUBS.iter().map(|s| s.name.to_string()).collect();
    nv.wait("subcommand pum", |f| {
        f.ext
            .pum
            .as_ref()
            .is_some_and(|p| p.items.iter().map(|i| &i.word).eq(subs.iter()))
    });
    nv.nvim.input("<Esc>");

    // Argument completion from the app-pushed list, fuzzy matched.
    nv.nvim.input(":Squeal open usr<Tab>");
    let f = nv.wait("script pum or completed", |f| {
        f.ext
            .pum
            .as_ref()
            .is_some_and(|p| p.items.iter().any(|i| i.word == "Acme/users.sql"))
            || f.ext
                .cmdlines
                .last()
                .is_some_and(|c| line_text(&c.content) == "Squeal open Acme/users.sql")
    });
    drop(f);
    nv.nvim.input("<Esc>");

    // run: buffer + cursor arrive with the command over our channel.
    nv.set_lines(0, -1, &["select 1;", "select 2", "  from t;"], 2);
    nv.nvim.input(":Squeal run<CR>");
    let cmd = nv
        .cmds
        .recv_timeout(Duration::from_secs(5))
        .expect("squeal_cmd notification");
    assert_eq!(cmd.sub, "run");
    assert_eq!(cmd.lines, vec!["select 1;", "select 2", "  from t;"]);
    assert_eq!(cmd.cursor.0, 1);
    assert_eq!(commands::statements(&cmd), ["select 2\n  from t;"]);

    // Range form.
    nv.nvim.input(":1,1Squeal run<CR>");
    let cmd = nv
        .cmds
        .recv_timeout(Duration::from_secs(5))
        .expect("ranged squeal_cmd");
    assert_eq!(cmd.range, Some((1, 1)));
    assert_eq!(commands::statements(&cmd), ["select 1;"]);

    // ⌘↵ runs the statement under the cursor, ⇧⌘↵ the whole buffer.
    nv.nvim.input("<D-CR>");
    let cmd = nv
        .cmds
        .recv_timeout(Duration::from_secs(5))
        .expect("⌘↵ squeal_cmd");
    assert_eq!((cmd.sub.as_str(), cmd.range), ("run", None));
    nv.nvim.input("<D-S-CR>");
    let cmd = nv
        .cmds
        .recv_timeout(Duration::from_secs(5))
        .expect("⇧⌘↵ squeal_cmd");
    assert_eq!(cmd.range, Some((1, 3)));
    assert_eq!(
        commands::statements(&cmd),
        ["select 1;", "select 2\n  from t;"]
    );
}

/// blink.cmp's cmdline menu is turned off inside squeal (ours is native) and
/// its cmdline keys removed, whether blink is loaded before squeal sets up
/// or later (lazy.nvim's `User LazyLoad`). A stand-in blink module keeps this
/// independent of the user's config.
#[test]
fn blink_cmdline_is_handed_to_squeal() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let fake = r#"
        package.preload['blink.cmp.config'] = function() return { cmdline = { enabled = true } } end
        package.preload['blink.cmp'] = function() return {} end
        function _G.fake_blink()
          require('blink.cmp')
          vim.keymap.set('c', '<Tab>', '<Nop>', { desc = 'blink.cmp: show' })
        end
        function _G.blink_report()
          local maps = 0
          for _, m in ipairs(vim.api.nvim_get_keymap('c')) do
            if m.desc and vim.startswith(m.desc, 'blink.cmp') then maps = maps + 1 end
          end
          local enabled = tostring(require('blink.cmp.config').cmdline.enabled)
          require('squeal').notify({ sub = '__blink', args = { enabled, tostring(maps) } })
        end"#;
    let report = |nv: &Live| {
        nv.nvim.exec_lua("blink_report()", vec![]);
        let c = nv
            .cmds
            .recv_timeout(Duration::from_secs(5))
            .expect("blink report");
        assert_eq!(c.sub, "__blink");
        c.args
    };

    // Loaded before squeal: fixed at setup.
    nv.nvim.exec_lua(fake, vec![]);
    nv.nvim.exec_lua("fake_blink()", vec![]);
    nv.bootstrap();
    assert_eq!(report(&nv), ["false", "0"]);

    // `:` completion is nvim's own again, which squeal shows as ext_popupmenu.
    nv.nvim.input(":Squeal <Tab>");
    nv.wait("native pum for :Squeal", |f| f.ext.pum.is_some());
    nv.nvim.input("<Esc>");

    // Loaded later by lazy.nvim: fixed on its LazyLoad event.
    nv.nvim.exec_lua(
        "for k in pairs(package.loaded) do if k:find('^blink') then package.loaded[k] = nil end end
         require('squeal.compat').applied = {}
         fake_blink()
         vim.api.nvim_exec_autocmds('User', { pattern = 'LazyLoad', data = 'blink.cmp' })",
        vec![],
    );
    assert_eq!(report(&nv), ["false", "0"]);
}

#[test]
fn settings_load_and_hot_reload() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!("squeal-settings-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.lua");
    std::fs::write(
        &path,
        r#"return {
  default_connection = 'a',
  connections = {
    a = { type = 'sqlite', path = '/tmp/a.db' },
    b = { type = 'postgres', host = 'h', password = function() return 'from-fn' end },
    c = { type = 'postgres', host = 'h', password = squeal.op('op://v/i/pw') },
  },
}"#,
    )
    .unwrap();
    // connections.lua next to it: merged in, config.lua wins on a clash.
    let conns = settings::connections_path_for(&path);
    std::fs::write(&conns, "return {\n  d = { type = 'sqlite', path = '/tmp/d.db' },\n  a = { type = 'sqlite', path = '/tmp/other.db' },\n}\n")
        .unwrap();

    nv.bootstrap();
    settings::load_from(&nv.nvim, &path);
    let recv = || {
        nv.settings
            .recv_timeout(Duration::from_secs(5))
            .expect("settings notification")
    };
    let Loaded::Ok(s) = recv() else {
        panic!("expected settings")
    };
    assert_eq!(s.connections.len(), 4);
    assert_eq!(s.connection("d").unwrap().source, settings::Source::Squeal);
    assert_eq!(
        s.connection("a").unwrap().path.as_deref(),
        Some("/tmp/a.db")
    );
    assert!(
        s.warnings.iter().any(|w| w.contains("'a' is in both")),
        "{:?}",
        s.warnings
    );
    // squeal.op(...) arrives as a reference to read on connect, not a value.
    let c = s.connection("c").unwrap();
    assert_eq!(
        (c.password.as_deref(), c.secrets[0].reference.as_str()),
        (None, "op://v/i/pw")
    );
    assert_eq!(s.default_connection.as_deref(), Some("a"));
    // Function values are evaluated by nvim at load time.
    assert_eq!(
        s.connection("b").unwrap().password.as_deref(),
        Some("from-fn")
    );

    // Edit + :w inside nvim reloads (BufWritePost).
    // nvim_input is a "fast" call that can overtake the queued edit, so wait
    // for the file to be loaded before typing.
    nv.nvim.edit(&path);
    nv.wait("config.lua loaded", |f| {
        f.rows[0]
            .cells
            .iter()
            .map(|c| c.text.as_str())
            .collect::<String>()
            .starts_with("return {")
    });
    nv.set_lines(0, 0, &["local x = 1"], 1);
    nv.nvim.input(":w<CR>");
    let Loaded::Ok(s) = recv() else {
        panic!("expected reloaded settings")
    };
    assert_eq!(s.connections.len(), 4);

    // Saving connections.lua reloads too.
    nv.nvim.edit(&conns);
    nv.wait("connections.lua loaded", |f| {
        screen(f).contains("/tmp/d.db")
    });
    nv.set_lines(1, 1, &["  e = { type = 'sqlite', path = '/tmp/e.db' },"], 2);
    nv.nvim.input(":w<CR>");
    let Loaded::Ok(s) = recv() else {
        panic!("expected reload after connections.lua")
    };
    assert_eq!(
        s.connection("e").map(|c| c.source),
        Some(settings::Source::Squeal)
    );
    nv.nvim.edit(&path);
    nv.wait("config.lua again", |f| screen(f).contains("local x = 1"));

    // A syntax error comes back as an error, not a crash.
    nv.set_lines(0, 0, &["this is not lua"], 1);
    nv.nvim.input(":w<CR>");
    assert!(matches!(recv(), Loaded::Error(_)));

    let _ = std::fs::remove_dir_all(&dir);
}

fn screen(f: &Frame) -> String {
    f.rows
        .iter()
        .map(|r| r.cells.iter().map(|c| c.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn run_and_select_end_to_end() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let fixture = crate::db::driver_tests::sqlite_fixture("e2e");
    let (dtx, drx) = mpsc::channel();
    let worker = crate::db::worker::Worker::spawn(move |r| {
        // Completion's schema (sent alongside the tables) isn't what these wait for.
        if !matches!(r, crate::db::worker::JobResult::Schema { .. }) {
            let _ = dtx.send(r);
        }
    });
    let mut app = app::App::new(nv.nvim.clone(), worker);
    nv.bootstrap();
    app.on_settings(Loaded::Ok(settings::Settings {
        connections: vec![
            fixture.clone(),
            settings::Connection {
                name: "lite b".into(),
                ..fixture.clone()
            },
        ],
        default_connection: Some("lite".into()),
        ..Default::default()
    }));
    assert_eq!(app.active, None, "never connects on its own");
    app.connect("lite");
    assert_eq!(app.active.as_deref(), Some("lite"));
    // Activation fetched tables for completion.
    let tables = drx.recv_timeout(Duration::from_secs(10)).unwrap();
    app.on_db(tables);

    let mut ws = crate::workspace::Workspace::new();
    // Startup opens the launcher; <Esc> goes to the editor.
    ws.sync(&mut app);
    assert!(ws.launcher.is_some());
    assert!(matches!(
        ws.launcher_key("<Esc>", &mut app),
        crate::workspace::Action::None
    ));
    assert!(ws.launcher.is_none());
    assert_eq!(ws.focus, crate::panes::Focus::Editor);
    let run = |app: &mut app::App, keys: &str| {
        nv.nvim.input(keys);
        let cmd = nv
            .cmds
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or_else(|_| {
                let last = nv
                    .frames
                    .try_iter()
                    .last()
                    .map(|f| screen(&f))
                    .unwrap_or_default();
                panic!("no squeal_cmd after {keys:?}; screen:\n{last}")
            });
        app.handle(&cmd);
    };

    // :Squeal run on the statement under the cursor: the result lands in the grid.
    nv.set_lines(0, -1, &["select id, name from things order by id;"], 1);
    run(&mut app, ":Squeal run<CR>");
    app.on_db(drx.recv_timeout(Duration::from_secs(10)).unwrap());
    let set = app.results.clone().expect("results");
    assert_eq!(set.sql, "select id, name from things order by id;");
    assert_eq!(set.result.rows.len(), 2);
    ws.sync(&mut app);
    assert!(ws.results.is_some() && ws.results_open);
    assert_eq!(ws.focus, crate::panes::Focus::Editor); // running doesn't steal focus

    // The tab list (squeal/tabs.lua) until `pred` holds.
    let tabs_until = |app: &mut app::App, what: &str, pred: &dyn Fn(&crate::tabs::Tabs) -> bool| loop {
        let cmd = nv
            .tabs
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or_else(|_| panic!("no tab list where {what}: {:?}", app.tabs));
        app.handle(&cmd);
        if pred(&app.tabs) {
            break;
        }
    };
    tabs_until(&mut app, "a buffer is current", &|t| t.current.is_some());
    let script = app.tabs.current.unwrap();
    ws.sync(&mut app);

    // :Squeal select <table> (from the fetched table list) opens the table
    // in a tab of its own, which runs its select into its own grid.
    run(&mut app, ":Squeal select things<CR>");
    let cmd = nv
        .cmds
        .recv_timeout(Duration::from_secs(5))
        .expect("the table tab's run");
    assert_eq!(
        (cmd.sub.as_str(), cmd.conn.as_deref()),
        ("run", Some("lite"))
    );
    let table_tab = cmd.buf.expect("run from a tab");
    assert_ne!(table_tab, script);
    app.handle(&cmd);
    app.on_db(drx.recv_timeout(Duration::from_secs(10)).unwrap());
    let set = app.results.clone().unwrap();
    assert_eq!(
        (set.sql.as_str(), set.tab),
        ("select * from \"things\" limit 1000", Some(table_tab))
    );
    assert!(
        set.edit.is_ok(),
        "a table tab's grid is editable: {:?}",
        set.edit
    );
    tabs_until(&mut app, "the table tab is current", &|t| {
        t.current == Some(table_tab)
    });
    let tab = app.tabs.list.iter().find(|t| t.buf == table_tab).unwrap();
    assert_eq!(
        (tab.name.as_str(), tab.table, tab.conn.as_deref()),
        ("things", true, Some("lite"))
    );
    ws.sync(&mut app);
    let shown = |ws: &crate::workspace::Workspace| {
        ws.results
            .as_ref()
            .map(|r| r.set.sql.clone())
            .unwrap_or_default()
    };
    assert_eq!(shown(&ws), "select * from \"things\" limit 1000");

    // Back on the script, its own grid comes back.
    nv.nvim.exec_lua("require('squeal.tabs').go(1)", vec![]);
    tabs_until(&mut app, "the script is current", &|t| {
        t.current == Some(script)
    });
    ws.sync(&mut app);
    assert_eq!(shown(&ws), "select id, name from things order by id;");
    // Selecting an open table just goes to its tab (no new run).
    run(&mut app, ":Squeal select things<CR>");
    tabs_until(&mut app, "the table tab is current again", &|t| {
        t.current == Some(table_tab)
    });
    ws.sync(&mut app);
    assert_eq!(shown(&ws), "select * from \"things\" limit 1000");
    assert!(nv.cmds.try_recv().is_err(), "not run again");
    assert_eq!(app.tabs.list.len(), 2);

    // :Squeal connect with no name opens the launcher; `:` there goes on to
    // nvim's cmdline.
    run(&mut app, ":Squeal connect<CR>");
    ws.sync(&mut app);
    assert!(ws.launcher.is_some());
    let crate::workspace::Action::Feed(keys) = ws.launcher_key(":", &mut app) else {
        panic!("`:` should feed nvim")
    };
    assert!(ws.launcher.is_none());
    nv.nvim.input(&keys);
    nv.wait("cmdline from the launcher", |f| !f.ext.cmdlines.is_empty());
    nv.nvim.input("<Esc>");

    // :Squeal explorer focuses the explorer, which has the tables.
    run(&mut app, ":Squeal explorer<CR>");
    ws.sync(&mut app);
    assert_eq!(ws.focus, crate::panes::Focus::Explorer);
    ws.compute(120, 40);
    assert!(ws.layout.explorer.is_some() && ws.layout.results.is_some());

    // :Squeal describe shows the table's columns in the grid.
    run(&mut app, ":Squeal describe things<CR>");
    app.on_db(drx.recv_timeout(Duration::from_secs(10)).unwrap());
    let set = app.results.clone().expect("describe result");
    assert_eq!(set.sql, "describe things");
    let id = set
        .result
        .rows
        .iter()
        .find(|r| r[0] == crate::db::Cell::Text("id".into()))
        .expect("id row");
    assert_eq!(id[4], crate::db::Cell::Text("PK".into()));
    assert!(set.edit.is_err());

    // Entering a buffer whose header names another connection switches to
    // it (after a short settle); its tables load. Back again, the first
    // one's tables show at once from the cache while they refresh.
    while nv.buffers.try_recv().is_ok() {}
    nv.set_lines(0, -1, &["-- squeal: lite b", "select 1;"], 1);
    nv.nvim.input(":doautocmd BufEnter<CR>");
    let cmd = nv
        .buffers
        .recv_timeout(Duration::from_secs(5))
        .expect("buffer event");
    assert_eq!(
        (cmd.sub.as_str(), cmd.args.clone()),
        ("buffer", vec!["lite b".to_string()])
    );
    app.handle(&cmd);
    assert_eq!(app.active.as_deref(), Some("lite b"));
    assert_eq!(app.conn_state, app::ConnState::Connecting);
    app.on_db(drx.recv_timeout(Duration::from_secs(10)).unwrap());
    assert_eq!(app.conn_state, app::ConnState::Connected);
    assert!(!app.tables().is_empty());
    app.buffer_entered("lite");
    assert_eq!(
        (app.active.as_deref(), &app.conn_state),
        (Some("lite"), &app::ConnState::Connected)
    );
    assert!(!app.tables().is_empty(), "cached");
    app.on_db(drx.recv_timeout(Duration::from_secs(10)).unwrap()); // the refresh
                                                                   // No header, or one naming no connection: nothing changes.
    app.buffer_entered("nope");
    assert_eq!(app.active.as_deref(), Some("lite"));

    let _ = std::fs::remove_file(fixture.path.unwrap());
}
