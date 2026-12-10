//! The approval dialog: an MCP request waiting on you
//! (`mcp/approvals.rs`), over the dimmed window like the launcher. Every
//! window shows the oldest one; the rest wait their turn ("1 of 3").
//!
//! - connect: `y` allow for the session, `n` deny.
//! - write: the SQL (highlighted, `j`/`k` scroll), what it changes, and the
//!   saved query it came from. `y` run, `n` deny, `e` deny and open it in
//!   a tab to look at (and run yourself, if you want), `d` dry run: run it
//!   in a transaction and roll back, to see what it would change
//!   (`mcp/dry.rs`).
//! - raise: config.lua gave a connection more access than you confirmed.
//!   `y` allow, `n` keep the old level.
//!
//! `<Esc>` is `n`: a dialog never goes away without an answer.

mod paint;
#[cfg(test)]
mod tests;

use crate::mcp::approvals::{Answer, Ask, Dry, Request};
use crate::settings::Connection;
use crate::splash::{Line, Tone};

#[derive(Clone, Debug)]
pub struct ApprovalView {
    pub req: Request,
    /// Requests waiting, this one included.
    pub total: usize,
    /// (x, y, w, h) in window cells.
    pub rect: (usize, usize, usize, usize),
    /// First SQL line shown.
    pub scroll: usize,
    pub production: bool,
    pub label: Option<String>,
    pub color: Option<String>,
}

/// What a key in the dialog does.
#[derive(Debug, PartialEq)]
pub enum Press {
    Answer(Answer),
    DryRun,
}

/// Rows that aren't the body: border+title, blank, …, blank, hints, border.
const CHROME: usize = 5;
pub const MAX_WIDTH: usize = 96;

impl ApprovalView {
    pub fn new(req: Request, total: usize, conn: Option<&Connection>) -> Self {
        Self {
            req,
            total,
            rect: (0, 0, 0, 0),
            scroll: 0,
            production: conn.is_some_and(|c| c.production),
            label: conn.and_then(|c| c.label.clone()),
            color: conn.and_then(|c| c.color.clone()),
        }
    }

    pub fn key(&mut self, key: &str) -> Option<Press> {
        let write = matches!(self.req.ask, Ask::Write { .. });
        match key {
            "y" | "Y" => Some(Press::Answer(Answer::Allow)),
            "n" | "N" | "<Esc>" => Some(Press::Answer(Answer::Deny)),
            "e" if write => Some(Press::Answer(Answer::Edit)),
            "d" if write && self.req.dry != Some(Dry::Running) => Some(Press::DryRun),
            "j" | "<Down>" | "<C-e>" => {
                self.scroll = (self.scroll + 1).min(self.max_scroll());
                None
            }
            "k" | "<Up>" | "<C-y>" => {
                self.scroll = self.scroll.saturating_sub(1);
                None
            }
            _ => None,
        }
    }

    pub fn title(&self) -> String {
        let who = &self.req.client;
        match &self.req.ask {
            Ask::Connect { .. } => format!(" {who} wants to use a connection "),
            Ask::Write { .. } => format!(" {who} wants to change data "),
            Ask::Raise { .. } => " config.lua raised a connection's mcp access ".into(),
        }
    }

    /// The write's statements as lines, a blank line between them.
    pub fn sql_lines(&self) -> Vec<String> {
        let Ask::Write { statements, .. } = &self.req.ask else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (i, s) in statements.iter().enumerate() {
            if i > 0 {
                out.push(String::new());
            }
            out.extend(s.lines().map(str::to_string));
            if let Some(last) = out.last_mut().filter(|l| !l.trim_end().ends_with(';')) {
                last.push(';');
            }
        }
        out
    }

    /// `pg dev PROD`: the connection with its badge.
    fn conn_line(&self) -> Line {
        let conn = self.req.ask.conn().to_string();
        let mut l = vec![(
            conn,
            if self.production {
                Tone::Error
            } else {
                Tone::Fg
            },
        )];
        if let Some(b) = &self.label {
            l.push((
                format!(" {b}"),
                Tone::Badge(self.color.clone(), self.production),
            ));
        }
        l
    }

    /// Everything above the SQL (all of it for connect and raise).
    pub fn head(&self) -> Vec<Line> {
        let muted = |t: &str| (t.to_string(), Tone::Muted);
        match &self.req.ask {
            Ask::Connect { access, .. } => {
                let mut on = vec![muted("on  ")];
                on.extend(self.conn_line());
                on.push(muted(&format!("   access: {}", access.name())));
                vec![
                    on,
                    Vec::new(),
                    vec![muted("Allow it until you quit squeal or turn mcp off?")],
                ]
            }
            Ask::Write {
                statements, saved, ..
            } => {
                let mut on = vec![muted("on  ")];
                on.extend(self.conn_line());
                let what: Vec<String> = statements.iter().map(|s| crate::sql::summary(s)).collect();
                on.push(muted("   "));
                on.push((what.join(", "), Tone::Accent));
                let mut out = vec![on];
                if let Some(name) = saved {
                    out.push(vec![muted("saved query  "), (name.clone(), Tone::Fg)]);
                }
                match &self.req.dry {
                    None => {}
                    Some(Dry::Running) => out.push(vec![muted("dry run      running…")]),
                    Some(Dry::Done(Ok(s))) => out.push(vec![
                        muted("dry run      "),
                        (s.clone(), Tone::Ok),
                        muted("  (rolled back)"),
                    ]),
                    Some(Dry::Done(Err(e))) => {
                        out.push(vec![muted("dry run      "), (e.clone(), Tone::Error)])
                    }
                }
                out.push(Vec::new());
                out
            }
            Ask::Raise { from, to, .. } => {
                let mut l = self.conn_line();
                l.push(muted(":  "));
                l.push((
                    from.map_or("not exposed", |a| a.name()).to_string(),
                    Tone::Fg,
                ));
                l.push(muted("  →  "));
                let tone = if *to == crate::settings::mcp::Access::Write {
                    Tone::Error
                } else {
                    Tone::Accent
                };
                l.push((to.name().to_string(), tone));
                vec![
                    l,
                    Vec::new(),
                    vec![muted(
                        "If you didn't make this change, say no: an LLM client",
                    )],
                    vec![muted("with file access may have edited config.lua.")],
                ]
            }
        }
    }

    pub fn hints(&self) -> Vec<(&'static str, String)> {
        match &self.req.ask {
            Ask::Connect { .. } => vec![("y", "allow".into()), ("n", "deny".into())],
            Ask::Write { .. } => {
                let mut h = vec![
                    ("y", "run".into()),
                    ("n", "deny".into()),
                    ("e", "open in a tab".into()),
                ];
                if self.req.dry != Some(Dry::Running) {
                    h.push(("d", "dry run".into()));
                }
                if self.sql_lines().len() > self.sql_rows() {
                    h.push(("j/k", "scroll".into()));
                }
                h
            }
            Ask::Raise { from, .. } => vec![
                ("y", "allow".into()),
                (
                    "n",
                    format!("keep {}", from.map_or("it hidden", |a| a.name())),
                ),
            ],
        }
    }

    /// Rows the SQL gets.
    pub fn sql_rows(&self) -> usize {
        let (_, _, _, h) = self.rect;
        h.saturating_sub(CHROME + self.head().len())
    }

    /// Centered, a sixth of the way down, tall enough for everything (up
    /// to most of the window).
    pub fn place(&mut self, cols: usize, rows: usize) {
        let w = cols.saturating_sub(4).clamp(40, MAX_WIDTH);
        let want = CHROME + self.head().len() + self.sql_lines().len();
        let h = want.clamp(8, rows.saturating_sub(4).max(8));
        self.rect = (cols.saturating_sub(w) / 2, rows.saturating_sub(h) / 6, w, h);
        self.scroll = self.scroll.min(self.max_scroll());
    }

    /// The furthest down the SQL scrolls: its last line at the bottom (one
    /// row goes to the "… more" note when it doesn't all fit).
    pub fn max_scroll(&self) -> usize {
        let (len, rows) = (self.sql_lines().len(), self.sql_rows());
        if len <= rows {
            0
        } else {
            len - rows.saturating_sub(1).max(1)
        }
    }
}

/// Words SQL highlighting picks out.
#[rustfmt::skip]
const KEYWORDS: &[&str] = &[
    "select", "from", "where", "update", "set", "delete", "insert", "into", "values", "and", "or",
    "not", "null", "is", "in", "join", "left", "right", "inner", "outer", "on", "as", "order",
    "by", "group", "having", "limit", "offset", "returning", "create", "table", "alter", "drop",
    "add", "column", "index", "truncate", "begin", "commit", "rollback", "with", "union", "all",
    "distinct", "case", "when", "then", "else", "end", "primary", "key", "references", "default",
    "exists", "if", "cascade", "like", "between", "true", "false", "only", "view", "replace",
];

/// One line of SQL in tones: keywords, 'strings', -- comments, the rest.
pub fn highlight(line: &str) -> Line {
    let mut out: Line = Vec::new();
    let push = |out: &mut Line, s: String, t: Tone| match out.last_mut() {
        Some((prev, pt)) if *pt == t => prev.push_str(&s),
        _ => out.push((s, t)),
    };
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '-' && chars.get(i + 1) == Some(&'-') {
            push(&mut out, chars[i..].iter().collect(), Tone::Muted);
            break;
        }
        if c == '\'' {
            let mut j = i + 1;
            while j < chars.len() {
                if chars[j] == '\'' {
                    if chars.get(j + 1) == Some(&'\'') {
                        j += 2;
                        continue;
                    }
                    break;
                }
                j += 1;
            }
            let end = (j + 1).min(chars.len());
            push(&mut out, chars[i..end].iter().collect(), Tone::Ok);
            i = end;
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            let mut j = i;
            while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            let word: String = chars[i..j].iter().collect();
            let tone = if KEYWORDS.contains(&word.to_ascii_lowercase().as_str()) {
                Tone::Accent
            } else {
                Tone::Fg
            };
            push(&mut out, word, tone);
            i = j;
            continue;
        }
        push(&mut out, c.to_string(), Tone::Fg);
        i += 1;
    }
    out
}
