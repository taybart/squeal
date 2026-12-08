//! Asking you in squeal before an MCP client goes further. Three kinds:
//!
//! - **connect**: the first time a client uses a connection this session
//!   (`mcp.approve_connect`, on by default). Allowed or denied, that sticks
//!   for the session; turning mcp off forgets it.
//! - **write**: every statement that changes data, every time.
//! - **raise**: config.lua giving a connection more access than you last
//!   confirmed (`confirmed.rs`). Until you allow it, the old level stands.
//!
//! A tool call that asks waits for the answer (up to [`WAIT`]); every window
//! shows the oldest request as a dialog (`approval.rs`), and answering in
//! one answers for all. squeal comes forward and posts a notification.

use crate::settings::mcp::Access;
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::oneshot;

/// How long a call waits for you.
pub const WAIT: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Connect {
        conn: String,
        access: Access,
    },
    Write {
        conn: String,
        statements: Vec<String>,
        /// The saved query it came from.
        saved: Option<String>,
    },
    Raise {
        conn: String,
        from: Option<Access>,
        to: Access,
    },
}

impl Ask {
    pub fn conn(&self) -> &str {
        match self {
            Ask::Connect { conn, .. } | Ask::Write { conn, .. } | Ask::Raise { conn, .. } => conn,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub id: u64,
    /// Who asked (a raise has no client: config.lua changed).
    pub client: String,
    pub ask: Ask,
    /// `HH:MM:SS`.
    pub when: String,
    /// A write's dry run (`dry.rs`), once you've asked for one.
    pub dry: Option<Dry>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Dry {
    Running,
    /// What it would change, or why it couldn't run.
    Done(Result<String, String>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer {
    Allow,
    Deny,
    /// Deny, and open the SQL in a tab for you (writes).
    Edit,
    TimedOut,
}

struct Waiting {
    req: Request,
    /// Calls waiting on it (parallel calls asking the same thing share one).
    replies: Vec<oneshot::Sender<Answer>>,
}

struct Queue {
    next: u64,
    waiting: Vec<Waiting>,
    /// (client, connection) allowed / refused this session.
    granted: Vec<(String, String)>,
    refused: Vec<(String, String)>,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    next: 1,
    waiting: Vec::new(),
    granted: Vec::new(),
    refused: Vec::new(),
});

fn now() -> String {
    crate::log::now()
        .split(' ')
        .nth(1)
        .unwrap_or("")
        .to_string()
}

/// Queue `ask` (or join the same one already waiting); its id, and a
/// receiver when `wait`.
fn push(client: &str, ask: Ask, wait: bool) -> (u64, Option<oneshot::Receiver<Answer>>) {
    let mut q = QUEUE.lock().unwrap();
    let (tx, rx) = oneshot::channel();
    if let Some(w) = q
        .waiting
        .iter_mut()
        .find(|w| w.req.client == client && w.req.ask == ask)
    {
        if wait {
            w.replies.push(tx);
        }
        return (w.req.id, wait.then_some(rx));
    }
    let id = q.next;
    q.next += 1;
    q.waiting.push(Waiting {
        req: Request {
            id,
            client: client.to_string(),
            ask,
            when: now(),
            dry: None,
        },
        replies: if wait { vec![tx] } else { Vec::new() },
    });
    (id, wait.then_some(rx))
}

/// Ask and wait for the answer.
pub async fn ask(client: &str, ask: Ask) -> Answer {
    let what = describe(client, &ask);
    let (id, rx) = push(client, ask, true);
    notify(&what);
    super::activity::changed();
    let rx = rx.expect("waits");
    match tokio::time::timeout(WAIT, rx).await {
        Ok(Ok(a)) => a,
        _ => {
            // Nobody answered: it goes, for every call waiting on it.
            let gone = {
                let mut q = QUEUE.lock().unwrap();
                q.waiting
                    .iter()
                    .position(|w| w.req.id == id)
                    .map(|i| q.waiting.remove(i))
            };
            if let Some(w) = gone {
                for r in w.replies {
                    let _ = r.send(Answer::TimedOut);
                }
            }
            super::activity::changed();
            Answer::TimedOut
        }
    }
}

/// Queue a raise (nothing waits on it); none if the same one is queued.
pub(super) fn ask_raise(conn: &str, from: Option<Access>, to: Access) {
    let ask = Ask::Raise {
        conn: conn.to_string(),
        from,
        to,
    };
    notify(&describe("", &ask));
    push("", ask, false);
}

/// Raises for `conn` that no longer match what config.lua says go.
pub(super) fn drop_raises(keep: impl Fn(&str, Access) -> bool) {
    QUEUE.lock().unwrap().waiting.retain(|w| match &w.req.ask {
        Ask::Raise { conn, to, .. } => keep(conn, *to),
        _ => true,
    });
}

/// Set request `id`'s dry run; false if it's not waiting any more.
pub(super) fn set_dry(id: u64, dry: Dry) -> bool {
    let found = {
        let mut q = QUEUE.lock().unwrap();
        match q.waiting.iter_mut().find(|w| w.req.id == id) {
            Some(w) => {
                w.req.dry = Some(dry);
                true
            }
            None => false,
        }
    };
    super::activity::changed();
    found
}

/// Every request waiting, oldest first.
pub fn pending() -> Vec<Request> {
    QUEUE
        .lock()
        .unwrap()
        .waiting
        .iter()
        .map(|w| w.req.clone())
        .collect()
}

/// Answer request `id`; the request, if it was still waiting.
pub fn answer(id: u64, a: Answer) -> Option<Request> {
    let w = {
        let mut q = QUEUE.lock().unwrap();
        let i = q.waiting.iter().position(|w| w.req.id == id)?;
        q.waiting.remove(i)
    };
    for r in w.replies {
        let _ = r.send(a);
    }
    if let Ask::Raise { conn, to, .. } = &w.req.ask {
        super::raise_answered(conn, *to, a == Answer::Allow);
    }
    super::activity::changed();
    Some(w.req)
}

/// Ok if `client` may use `conn` this session, asking you the first time.
pub async fn may_use(client: &str, conn: &str, access: Access) -> Result<(), String> {
    let key = (client.to_string(), conn.to_string());
    {
        let q = QUEUE.lock().unwrap();
        if q.granted.contains(&key) {
            return Ok(());
        }
        if q.refused.contains(&key) {
            return Err(format!(
                "the user didn't allow this client to use '{conn}' this session"
            ));
        }
    }
    let answer = ask(
        client,
        Ask::Connect {
            conn: conn.to_string(),
            access,
        },
    )
    .await;
    let mut q = QUEUE.lock().unwrap();
    match answer {
        Answer::Allow => {
            q.granted.push(key);
            Ok(())
        }
        Answer::TimedOut => Err(format!(
            "the user didn't answer within {} s whether this client may use '{conn}'",
            WAIT.as_secs()
        )),
        Answer::Deny | Answer::Edit => {
            q.refused.push(key);
            Err(format!("the user didn't allow this client to use '{conn}'"))
        }
    }
}

/// mcp went off: forget the session's grants, and deny what's waiting.
pub(super) fn reset() {
    let waiting = {
        let mut q = QUEUE.lock().unwrap();
        q.granted.clear();
        q.refused.clear();
        std::mem::take(&mut q.waiting)
    };
    for w in waiting {
        for r in w.replies {
            let _ = r.send(Answer::Deny);
        }
    }
}

fn describe(client: &str, ask: &Ask) -> String {
    match ask {
        Ask::Connect { conn, .. } => format!("{client} wants to use {conn}"),
        Ask::Write { conn, .. } => format!("{client} wants to change data on {conn}"),
        Ask::Raise { conn, to, .. } => {
            format!("config.lua gives {conn} {} access over mcp", to.name())
        }
    }
}

/// A macOS notification, so a request isn't missed with squeal behind.
fn notify(text: &str) {
    if cfg!(test) {
        return;
    }
    let clean = |s: &str| s.replace(['"', '\\'], "");
    let script = format!(
        "display notification \"{}\" with title \"squeal\" sound name \"Glass\"",
        clean(text)
    );
    let _ = std::process::Command::new("osascript")
        .args(["-e", &script])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    /// Answer the first waiting request from `client` once it's queued.
    fn answer_soon(client: &'static str, a: Answer) -> std::thread::JoinHandle<Request> {
        std::thread::spawn(move || loop {
            if let Some(r) = pending().into_iter().find(|r| r.client == client) {
                answer(r.id, a);
                return r;
            }
            std::thread::sleep(Duration::from_millis(5));
        })
    }

    #[test]
    fn writes_wait_for_the_answer() {
        let h = answer_soon("t-write", Answer::Deny);
        let ask_ = Ask::Write {
            conn: "c".into(),
            statements: vec!["delete from t".into()],
            saved: None,
        };
        assert_eq!(rt().block_on(ask("t-write", ask_.clone())), Answer::Deny);
        assert_eq!(h.join().unwrap().ask, ask_);
        assert!(!pending().iter().any(|r| r.client == "t-write"));
    }

    #[test]
    fn connect_answers_stick_for_the_session() {
        let h = answer_soon("t-conn", Answer::Allow);
        rt().block_on(may_use("t-conn", "a", Access::Read)).unwrap();
        h.join().unwrap();
        // No second ask.
        rt().block_on(may_use("t-conn", "a", Access::Read)).unwrap();

        let h = answer_soon("t-conn", Answer::Deny);
        let e = rt()
            .block_on(may_use("t-conn", "b", Access::Read))
            .unwrap_err();
        assert!(e.contains("didn't allow"), "{e}");
        h.join().unwrap();
        assert!(rt().block_on(may_use("t-conn", "b", Access::Read)).is_err());
    }

    #[test]
    fn the_same_ask_in_parallel_is_one_request() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let ask_ = || Ask::Connect {
            conn: "p".into(),
            access: Access::Saved,
        };
        let a = rt.spawn(ask("t-par", ask_()));
        let b = rt.spawn(ask("t-par", ask_()));
        // Both queued as one.
        loop {
            let mine: Vec<Request> = pending()
                .into_iter()
                .filter(|r| r.client == "t-par")
                .collect();
            if !mine.is_empty() {
                std::thread::sleep(Duration::from_millis(20));
                let mine: Vec<Request> = pending()
                    .into_iter()
                    .filter(|r| r.client == "t-par")
                    .collect();
                assert_eq!(mine.len(), 1);
                answer(mine[0].id, Answer::Allow);
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(rt.block_on(a).unwrap(), Answer::Allow);
        assert_eq!(rt.block_on(b).unwrap(), Answer::Allow);
    }
}
