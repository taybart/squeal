//! MCP server: lets an LLM client (Claude Code, …) use squeal's
//! connections by name: run saved queries, read the schema, run read-only
//! SQL, and write where config.lua allows it (`settings/mcp.rs`). How a
//! connection is made (ssh, proxy, 1Password) never leaves squeal.
//!
//! The running app is the server: it listens on a unix socket,
//! `<state dir>/mcp/squeal.sock` (dir 0700, socket 0600, peers must be
//! the same user), one request per connection, a JSON line each way:
//! `{"client", "tool", "arguments"}` → `{"text", "error"}`. The client
//! launches `squeal --mcp` (`shim.rs`), which speaks MCP over stdio and
//! forwards tool calls here.
//!
//! On when config.lua has `mcp = { enabled = true }`, or after `:Squeal mcp
//! on` (until `:Squeal mcp off` or quitting). Calls run on a runtime and
//! pools of their own, so they never wait behind a window's queries.
//! plans/mcp.md has the rest (approvals, the splash screen).

mod activity;
pub mod approvals;
mod confirmed;
mod dry;
mod guard;
mod render;
mod saved;
pub mod shim;
#[cfg(test)]
mod tests;
mod tools;

use crate::db::worker::Pools;
use crate::settings::Settings;
pub use activity::{watch, Activity};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

pub fn socket_path() -> PathBuf {
    crate::commands::state_dir().join("mcp").join("squeal.sock")
}

/// The longest request line read (a tool call's arguments).
const MAX_REQUEST: u64 = 1 << 20;

struct State {
    /// What calls use: config.lua's, with each connection's access held
    /// to what you've confirmed (`confirmed.rs`).
    settings: Option<Arc<Settings>>,
    /// config.lua's as loaded.
    raw: Option<Settings>,
    confirmed: Option<confirmed::Confirmed>,
    /// `:Squeal mcp on|off`, over config.lua's `enabled` for the session.
    forced: Option<bool>,
    listening: Option<tokio::task::AbortHandle>,
    /// Why it couldn't start, last time it tried.
    error: Option<String>,
}

static STATE: Mutex<State> = Mutex::new(State {
    settings: None,
    raw: None,
    confirmed: None,
    forced: None,
    listening: None,
    error: None,
});

/// What the splash screen shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub on: bool,
    /// The socket, `~/`-shortened.
    pub socket: String,
    pub error: Option<String>,
    pub exposed: Vec<Exposed>,
    /// (client, last seen), most recent first.
    pub clients: Vec<(String, String)>,
    /// Newest first.
    pub recent: Vec<Activity>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Exposed {
    pub name: String,
    pub access: &'static str,
    pub production: bool,
    pub label: Option<String>,
    pub color: Option<String>,
}

pub fn snapshot() -> Snapshot {
    let st = STATE.lock().unwrap();
    let mut exposed: Vec<Exposed> = st
        .settings
        .iter()
        .flat_map(|s| {
            s.connections.iter().filter_map(|c| {
                Some(Exposed {
                    name: c.name.clone(),
                    access: s.mcp.access.get(&c.name)?.name(),
                    production: c.production,
                    label: c.label.clone(),
                    color: c.color.clone(),
                })
            })
        })
        .collect();
    exposed.sort_by(|a, b| a.name.cmp(&b.name));
    let socket = socket_path().to_string_lossy().into_owned();
    let home = std::env::var("HOME").unwrap_or_default();
    let socket = match socket.strip_prefix(&home).filter(|_| !home.is_empty()) {
        Some(rest) => format!("~{rest}"),
        None => socket,
    };
    Snapshot {
        on: st.listening.is_some(),
        socket,
        error: st.error.clone(),
        exposed,
        clients: activity::clients(),
        recent: activity::recent(12),
    }
}

fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("mcp")
            .enable_all()
            .build()
            .expect("mcp runtime")
    })
}

fn pools() -> Pools {
    static POOLS: OnceLock<Pools> = OnceLock::new();
    POOLS.get_or_init(Pools::default).clone()
}

/// Settings (re)loaded in some window: calls use them from now on, and the
/// server starts or stops to match `mcp.enabled`. A message when that
/// changed something, for the window to show.
pub fn settings_changed(s: &Settings) -> Option<String> {
    let mut st = STATE.lock().unwrap();
    st.raw = Some(s.clone());
    reconcile(&mut st)
}

/// The settings calls use: `raw`'s, access held to what's confirmed. A
/// raise is asked about while the server is on.
fn apply_confirmed(st: &mut State) {
    let Some(raw) = st.raw.clone() else {
        return;
    };
    let on = st.listening.is_some();
    let c = st.confirmed.get_or_insert_with(Default::default);
    let mut s = raw;
    s.mcp.access = c.effective(&s.mcp.access, on);
    st.settings = Some(Arc::new(s));
}

/// `d` on a write waiting on you: run it and roll back (`dry.rs`); the
/// result lands on the request, and the dialog shows it.
pub fn dry_run(id: u64) {
    let Some(req) = approvals::pending().into_iter().find(|r| r.id == id) else {
        return;
    };
    let approvals::Ask::Write {
        conn, statements, ..
    } = req.ask
    else {
        return;
    };
    if req.dry == Some(approvals::Dry::Running) {
        return;
    }
    let settings = STATE.lock().unwrap().settings.clone();
    approvals::set_dry(id, approvals::Dry::Running);
    runtime().spawn(async move {
        let result = match settings.as_ref().and_then(|s| s.connection(&conn).cloned()) {
            None => Err(format!("no connection '{conn}' any more")),
            Some(c) if c.production => Err("production: no writes, dry or not".into()),
            Some(c) => {
                let t = std::time::Duration::from_secs(
                    settings.as_ref().map_or(30, |s| s.mcp.timeout_secs),
                );
                dry::run(&pools(), &c, &statements, t).await
            }
        };
        approvals::set_dry(id, approvals::Dry::Done(result));
    });
}

/// You answered a raise (`approvals::answer`).
fn raise_answered(conn: &str, to: crate::settings::mcp::Access, allowed: bool) {
    let mut st = STATE.lock().unwrap();
    st.confirmed
        .get_or_insert_with(Default::default)
        .answered(conn, to, allowed);
    apply_confirmed(&mut st);
}

/// `:Squeal mcp on|off`, for this session.
pub fn force(on: bool) -> String {
    let mut st = STATE.lock().unwrap();
    st.forced = Some(on);
    reconcile(&mut st).unwrap_or_else(|| status_of(&st))
}

pub fn status() -> String {
    status_of(&STATE.lock().unwrap())
}

fn status_of(st: &State) -> String {
    if st.listening.is_none() {
        return "mcp: off (:Squeal mcp on)".into();
    }
    let exposed: Vec<String> = st
        .settings
        .iter()
        .flat_map(|s| {
            let mut v: Vec<String> = s
                .mcp
                .access
                .iter()
                .map(|(n, a)| format!("{n} ({})", a.name()))
                .collect();
            v.sort();
            v
        })
        .collect();
    let exposed = match exposed.is_empty() {
        true => "nothing exposed: add mcp = 'saved'|'read'|'write' to a connection".to_string(),
        false => exposed.join(", "),
    };
    format!("mcp: on · {exposed}")
}

fn reconcile(st: &mut State) -> Option<String> {
    let want = st
        .forced
        .unwrap_or_else(|| st.settings.as_ref().is_some_and(|s| s.mcp.enabled));
    let msg = match (want, st.listening.is_some()) {
        (true, false) => match listen(&socket_path()) {
            Ok(h) => {
                st.listening = Some(h);
                st.error = None;
                Some(format!("{} · {}", status_of(st), socket_path().display()))
            }
            Err(e) => {
                st.error = Some(e.clone());
                Some(format!("mcp: {e}"))
            }
        },
        (false, true) => {
            if let Some(h) = st.listening.take() {
                h.abort();
            }
            let _ = std::fs::remove_file(socket_path());
            st.error = None;
            approvals::reset();
            Some("mcp: off".into())
        }
        _ => None,
    };
    apply_confirmed(st);
    // Exposed connections may have changed even when nothing started.
    activity::changed();
    msg
}

fn listen(path: &std::path::Path) -> Result<tokio::task::AbortHandle, String> {
    let dir = path.parent().expect("socket path has a dir");
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // Only this user may even reach the socket.
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    if path.exists() {
        if std::os::unix::net::UnixStream::connect(path).is_ok() {
            return Err("another squeal is already serving mcp".into());
        }
        let _ = std::fs::remove_file(path);
    }
    let _rt = runtime().enter();
    let listener =
        tokio::net::UnixListener::bind(path).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(runtime().spawn(accept(listener)).abort_handle())
}

async fn accept(listener: tokio::net::UnixListener) {
    let me = unsafe { libc::getuid() };
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        if !stream.peer_cred().is_ok_and(|c| c.uid() == me) {
            continue;
        }
        tokio::spawn(serve(stream));
    }
}

async fn serve(stream: tokio::net::UnixStream) {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    if tokio::io::BufReader::new(read.take(MAX_REQUEST))
        .read_line(&mut line)
        .await
        .is_err()
    {
        return;
    }
    let answer = match handle(&line).await {
        Ok(v) => json!({ "text": text_of(v), "error": false }),
        Err(e) => json!({ "text": e, "error": true }),
    };
    let mut out = answer.to_string();
    out.push('\n');
    let _ = write.write_all(out.as_bytes()).await;
}

fn text_of(v: Value) -> String {
    match v {
        Value::String(s) => s,
        v => v.to_string(),
    }
}

async fn handle(line: &str) -> Result<Value, String> {
    let req: Value = serde_json::from_str(line).map_err(|e| format!("bad request: {e}"))?;
    let tool = req["tool"].as_str().ok_or("bad request: no tool")?;
    let client = req["client"].as_str().unwrap_or("unknown").to_string();
    let empty = json!({});
    let args = req
        .get("arguments")
        .filter(|a| a.is_object())
        .unwrap_or(&empty);
    let start = std::time::Instant::now();
    let result = call(tool, &client, args).await;
    activity::record(Activity {
        when: crate::log::now()
            .split(' ')
            .nth(1)
            .unwrap_or("")
            .to_string(),
        client,
        tool: tool.to_string(),
        conn: args["connection"].as_str().unwrap_or("").to_string(),
        what: activity::what(tool, args),
        outcome: activity::outcome(&result, start.elapsed().as_millis()),
        ok: result.is_ok(),
    });
    result
}

async fn call(tool: &str, client: &str, args: &Value) -> Result<Value, String> {
    let settings = STATE
        .lock()
        .unwrap()
        .settings
        .clone()
        .ok_or("squeal hasn't loaded its settings yet")?;
    let ctx = tools::Ctx {
        settings,
        pools: pools(),
        scripts: crate::commands::Scripts::from_env(),
        client: client.to_string(),
        answer: None,
    };
    tools::call(&ctx, tool, args).await
}
