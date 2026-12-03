//! Minimal msgpack-rpc client for `nvim --embed` over stdio.
//!
//! Everything we send is a *notification* (type 2), so there is no response
//! bookkeeping. Errors from nvim come back as `nvim_error_event` notifications.
//! A dedicated writer thread owns stdin so the UI thread never blocks on a pipe.

use rmpv::Value;
use std::io::{BufReader, BufWriter, Write};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::thread;

#[derive(Clone)]
pub struct Nvim {
    tx: mpsc::Sender<Vec<u8>>,
}

impl Nvim {
    /// Send a notification. Never blocks the caller.
    pub fn notify(&self, method: &str, args: Vec<Value>) {
        let msg = Value::Array(vec![
            Value::from(2),
            Value::from(method),
            Value::Array(args),
        ]);
        let mut buf = Vec::with_capacity(64);
        rmpv::encode::write_value(&mut buf, &msg).expect("encode to Vec cannot fail");
        let _ = self.tx.send(buf);
    }

    pub fn exec_lua(&self, code: &str, args: Vec<Value>) {
        self.notify("nvim_exec_lua", vec![Value::from(code), Value::Array(args)]);
    }

    /// Show a message (comes back to us as `msg_show`, so it renders as a toast).
    pub fn echo(&self, text: &str, hl: &str) {
        let chunk = Value::Array(vec![Value::from(text), Value::from(hl)]);
        self.notify(
            "nvim_echo",
            vec![
                Value::Array(vec![chunk]),
                Value::from(true),
                Value::Map(vec![]),
            ],
        );
    }

    pub fn edit(&self, path: &std::path::Path) {
        self.exec_lua(
            "vim.cmd.edit(vim.fn.fnameescape(...))",
            vec![Value::from(path.to_string_lossy().as_ref())],
        );
    }

    pub fn input(&self, keys: &str) {
        self.notify("nvim_input", vec![Value::from(keys)]);
    }

    pub fn input_mouse(&self, button: &str, action: &str, mods: &str, row: u64, col: u64) {
        self.input_mouse_on(0, button, action, mods, row, col);
    }

    /// A mouse event on one grid (`grid` 0: screen coordinates, nvim finds the window).
    pub fn input_mouse_on(
        &self,
        grid: u64,
        button: &str,
        action: &str,
        mods: &str,
        row: u64,
        col: u64,
    ) {
        self.notify(
            "nvim_input_mouse",
            vec![
                Value::from(button),
                Value::from(action),
                Value::from(mods),
                Value::from(grid),
                Value::from(row),
                Value::from(col),
            ],
        );
    }

    /// `ext`: externalize cmdline, popupmenu, messages and the tabline (we draw them natively).
    /// `multigrid`: one grid per window (`grid::multi` composites them).
    pub fn ui_attach(&self, cols: u64, rows: u64, ext: bool, multigrid: bool) {
        let opts = Value::Map(vec![
            (Value::from("rgb"), Value::from(true)),
            (Value::from("ext_linegrid"), Value::from(true)),
            (Value::from("ext_multigrid"), Value::from(multigrid)),
            (Value::from("ext_cmdline"), Value::from(ext)),
            (Value::from("ext_popupmenu"), Value::from(ext)),
            (Value::from("ext_messages"), Value::from(ext)),
            // squeal draws its own tab bar (`tabs.rs`); nvim's tabline would repeat it.
            (Value::from("ext_tabline"), Value::from(ext)),
        ]);
        self.notify(
            "nvim_ui_attach",
            vec![Value::from(cols), Value::from(rows), opts],
        );
    }

    /// Paste text at the cursor in whatever mode nvim is in.
    pub fn paste(&self, text: &str) {
        self.notify(
            "nvim_paste",
            vec![Value::from(text), Value::from(false), Value::from(-1)],
        );
    }

    /// Tell nvim whether the editor has focus (fires FocusGained/FocusLost).
    pub fn ui_set_focus(&self, gained: bool) {
        self.notify("nvim_ui_set_focus", vec![Value::from(gained)]);
    }

    /// Put text in nvim's unnamed register, so `p` in the editor pastes a yank from a pane.
    pub fn set_unnamed(&self, text: &str) {
        self.exec_lua("vim.fn.setreg('\"', ...)", vec![Value::from(text)]);
    }

    pub fn ui_try_resize(&self, cols: u64, rows: u64) {
        self.notify(
            "nvim_ui_try_resize",
            vec![Value::from(cols), Value::from(rows)],
        );
    }
}

/// Every window's nvim, so quitting can end them all.
static CHILDREN: std::sync::Mutex<Vec<Child>> = std::sync::Mutex::new(Vec::new());

/// Keep `child` to kill when squeal quits; reaps the ones that already exited.
pub fn keep(child: Child) {
    let mut c = CHILDREN.lock().unwrap_or_else(|e| e.into_inner());
    c.retain_mut(|c| !matches!(c.try_wait(), Ok(Some(_))));
    c.push(child);
}

/// Squeal is quitting: end every nvim it started.
pub fn kill_all() {
    let mut c = CHILDREN.lock().unwrap_or_else(|e| e.into_inner());
    for child in c.iter_mut() {
        let _ = child.kill();
        let _ = child.wait();
    }
    c.clear();
}

/// Spawn `nvim --embed` with the user's normal config. Extra CLI args (files
/// to open, `-u`, etc.) are passed straight through.
pub fn spawn(extra_args: &[String]) -> std::io::Result<(Nvim, Child, ChildStdout)> {
    use std::os::unix::process::CommandExt;
    let bin = std::env::var("SQUEAL_NVIM").unwrap_or_else(|_| "nvim".into());
    let mut cmd = Command::new(bin);
    cmd.arg("--embed")
        .args(extra_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    // Its own session, so no controlling terminal: launched from a tmux
    // pane, it would otherwise show up in `ps -t <pane tty>`, and
    // vim-tmux-navigator style bindings would send pane-switch keys into a
    // pane nothing reads. It still exits when squeal closes its stdin.
    // SAFETY: setsid is async-signal-safe, and nothing else runs here.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;

    let stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");

    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    thread::Builder::new()
        .name("nvim-writer".into())
        .spawn(move || {
            let mut w = BufWriter::new(stdin);
            while let Ok(buf) = rx.recv() {
                if w.write_all(&buf).is_err() {
                    break;
                }
                // Coalesce anything already queued into the same write.
                while let Ok(more) = rx.try_recv() {
                    if w.write_all(&more).is_err() {
                        return;
                    }
                }
                if w.flush().is_err() {
                    break;
                }
            }
        })?;

    Ok((Nvim { tx }, child, stdout))
}

pub enum Incoming {
    /// A notification: method name + params.
    Notification(String, Vec<Value>),
    /// nvim sent us a request; we must answer or it may block.
    Request(String),
}

/// Blocking read loop. Calls `on_msg` for each message until EOF.
pub fn read_loop(stdout: ChildStdout, nvim: Nvim, mut on_msg: impl FnMut(Incoming)) {
    let mut r = BufReader::with_capacity(1 << 16, stdout);
    loop {
        let v = match rmpv::decode::read_value(&mut r) {
            Ok(v) => v,
            Err(e) => {
                // EOF / broken pipe when nvim exits; anything else is a real decode error.
                if !matches!(&e, rmpv::decode::Error::InvalidMarkerRead(io) if io.kind() == std::io::ErrorKind::UnexpectedEof)
                {
                    eprintln!("squeal: msgpack decode error, reader stopping: {e}");
                }
                return;
            }
        };
        let Value::Array(mut parts) = v else { continue };
        match parts.first().and_then(Value::as_u64) {
            Some(2) if parts.len() >= 3 => {
                let params = match parts.pop() {
                    Some(Value::Array(a)) => a,
                    _ => vec![],
                };
                let method = parts[1].as_str().unwrap_or_default().to_string();
                on_msg(Incoming::Notification(method, params));
            }
            Some(0) if parts.len() >= 4 => {
                let id = parts[1].as_u64().unwrap_or(0);
                let method = parts[2].as_str().unwrap_or_default().to_string();
                // Reply with an error so nvim never waits on us.
                let resp = Value::Array(vec![
                    Value::from(1),
                    Value::from(id),
                    Value::from(format!("squeal: unsupported request {method}")),
                    Value::Nil,
                ]);
                let mut buf = Vec::new();
                rmpv::encode::write_value(&mut buf, &resp).ok();
                let _ = nvim.tx.send(buf);
                on_msg(Incoming::Request(method));
            }
            _ => {} // responses: we never send requests
        }
    }
}

#[cfg(test)]
mod tty_tests {
    /// tmux's "is this pane vim?" check (`ps -t <pane tty>`) must not see
    /// the embedded nvim: no controlling terminal.
    #[test]
    fn embedded_nvim_has_no_terminal() {
        let Ok((_nvim, mut child, _out)) = super::spawn(&["--clean".into()]) else {
            return;
        };
        let out = std::process::Command::new("ps")
            .args(["-o", "tty=", "-p", &child.id().to_string()])
            .output()
            .unwrap();
        let _ = child.kill();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "??");
    }
}
