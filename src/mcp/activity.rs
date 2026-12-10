//! What the splash screen shows of MCP: the last calls, the clients seen
//! this session, and a nudge to every window when either changes (or the
//! server starts or stops), so an open splash repaints.

use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Mutex;

/// Calls kept.
const KEEP: usize = 50;

/// One tool call, as the splash lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Activity {
    /// `HH:MM:SS`.
    pub when: String,
    pub client: String,
    pub tool: String,
    /// Empty for `list_connections`.
    pub conn: String,
    /// The statement's first line, the saved query's name, the table…
    pub what: String,
    /// "5 rows · 22 ms", "1 affected · 3 ms", or why it failed.
    pub outcome: String,
    pub ok: bool,
}

struct Log {
    calls: VecDeque<Activity>,
    /// Client → when it was last seen, newest last.
    clients: Vec<(String, String)>,
}

static LOG: Mutex<Log> = Mutex::new(Log {
    calls: VecDeque::new(),
    clients: Vec::new(),
});

type Nudge = Box<dyn Fn() -> bool + Send>;

/// Each window's way to be told (false once the window is gone).
static WATCHERS: Mutex<Vec<Nudge>> = Mutex::new(Vec::new());

/// Call `f` whenever what the splash shows changes; it returns false once
/// it can't be delivered (its window closed), and is dropped then.
pub fn watch(f: impl Fn() -> bool + Send + 'static) {
    WATCHERS.lock().unwrap().push(Box::new(f));
}

pub(super) fn changed() {
    WATCHERS.lock().unwrap().retain(|f| f());
}

/// Newest first.
pub fn recent(n: usize) -> Vec<Activity> {
    LOG.lock()
        .unwrap()
        .calls
        .iter()
        .rev()
        .take(n)
        .cloned()
        .collect()
}

/// (client, last seen), most recent first.
pub fn clients() -> Vec<(String, String)> {
    LOG.lock().unwrap().clients.iter().rev().cloned().collect()
}

pub(super) fn record(a: Activity) {
    {
        let mut log = LOG.lock().unwrap();
        log.clients.retain(|(c, _)| *c != a.client);
        log.clients.push((a.client.clone(), a.when.clone()));
        log.calls.push_back(a);
        while log.calls.len() > KEEP {
            log.calls.pop_front();
        }
    }
    changed();
}

/// What a call was about, from its arguments.
pub(super) fn what(tool: &str, args: &Value) -> String {
    let s = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("");
    let text = match tool {
        "query" | "execute" => s("sql"),
        "run_saved" => s("name"),
        "describe" => match s("table") {
            "" => "tables",
            t => t,
        },
        _ => "",
    };
    // The first line, squeezed.
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string()
}

/// How a call went, in a few words.
pub(super) fn outcome(result: &Result<Value, String>, ms: u128) -> String {
    let v = match result {
        Err(e) => return e.lines().next().unwrap_or("").to_string(),
        Ok(v) => v,
    };
    let one = |v: &Value| -> Option<String> {
        if let Some(n) = v.get("rows_affected").and_then(Value::as_u64) {
            return Some(format!("{n} affected"));
        }
        let n = v.get("row_count").and_then(Value::as_u64)?;
        let more = if v["truncated"] == Value::Bool(true) {
            "+"
        } else {
            ""
        };
        Some(format!("{n}{more} row{}", if n == 1 { "" } else { "s" }))
    };
    let body = match v {
        // Several statements' results, or a list (connections, saved, tables).
        Value::Array(items) => match items.first().and_then(one) {
            Some(first) if items.len() > 1 => format!("{} results, first {first}", items.len()),
            Some(first) => first,
            None => format!(
                "{} item{}",
                items.len(),
                if items.len() == 1 { "" } else { "s" }
            ),
        },
        v => one(v)
            .or_else(|| v.get("results").and_then(one))
            .unwrap_or_else(|| "ok".into()),
    };
    format!("{body} · {ms} ms")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn summaries() {
        assert_eq!(
            what("query", &json!({ "sql": "\n  select *\n from t" })),
            "select *"
        );
        assert_eq!(what("describe", &json!({})), "tables");
        assert_eq!(what("run_saved", &json!({ "name": "orders" })), "orders");
        let rows = json!({ "row_count": 5, "truncated": true });
        assert_eq!(outcome(&Ok(rows), 3), "5+ rows · 3 ms");
        assert_eq!(
            outcome(&Ok(json!({ "rows_affected": 1 })), 2),
            "1 affected · 2 ms"
        );
        assert_eq!(outcome(&Ok(json!(["a", "b"])), 1), "2 items · 1 ms");
        assert_eq!(outcome(&Err("refused: no\nmore".into()), 1), "refused: no");
    }
}
