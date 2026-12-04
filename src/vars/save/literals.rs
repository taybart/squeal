//! Finding the values in a statement that can become variables, and
//! guessing each one's name and type.

use crate::vars::Kind;
use std::ops::Range;

/// A value in the statement that can become a variable.
#[derive(Clone, Debug, PartialEq)]
pub struct Literal {
    pub(super) at: Range<usize>,
    /// As written (`4821`, `'2026-11-01'`).
    pub(super) text: String,
    pub on: bool,
    pub name: String,
    pub kind: Kind,
    /// Keep the value as the variable's default.
    pub default: bool,
}

impl Literal {
    /// The value without quotes (`''` back to `'`).
    pub(super) fn bare(&self) -> String {
        match self
            .text
            .strip_prefix('\'')
            .and_then(|t| t.strip_suffix('\''))
        {
            Some(inner) => inner.replace("''", "'"),
            None => self.text.clone(),
        }
    }

    /// A default can't hold `}` or a line break (it ends the `{…}`).
    pub(super) fn can_default(&self) -> bool {
        !self.bare().contains(['}', '\n'])
    }

    /// `{name:type=default}` (`{name}` for text with no default).
    pub(super) fn var_text(&self) -> String {
        let kind = self.kind.name();
        if self.default && self.can_default() {
            return format!("{{{}:{kind}={}}}", self.name, self.bare());
        }
        match self.kind {
            Kind::Text => format!("{{{}}}", self.name),
            _ => format!("{{{}:{kind}}}", self.name),
        }
    }
}

/// The type a value looks like.
pub(super) fn guess_kind(text: &str) -> Kind {
    let bare = text.trim_matches('\'');
    let quoted = text.starts_with('\'');
    if !quoted {
        return if Kind::Int.literal(bare).is_ok() {
            Kind::Int
        } else {
            Kind::Number
        };
    }
    [Kind::Date, Kind::Timestamp, Kind::Uuid]
        .into_iter()
        .find(|k| k.literal(bare).is_ok())
        .unwrap_or(Kind::Text)
}

/// The word that ends at byte `end` (skipping spaces before it), and where it starts.
fn word_before(s: &str, end: usize) -> Option<(&str, usize)> {
    let head = s[..end].trim_end();
    let start = head
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_' || *c == '.')
        .last()
        .map(|(i, _)| i)?;
    Some((&head[start..], start))
}

/// A name for the value at `at`: the column it's compared with
/// (`o.customer_id = 4821` → customer_id), or the clause it's in
/// (`limit 50` → limit), else `value`.
fn guess_name(s: &str, at: usize) -> String {
    let head = s[..at].trim_end();
    let ops = ["<=", ">=", "<>", "!=", "=", "<", ">"];
    let after_op = ops.iter().find_map(|op| head.strip_suffix(op));
    let column = match after_op {
        Some(rest) => word_before(s, rest.len()).map(|(w, _)| w),
        None => match word_before(s, head.len()) {
            Some((w, start)) if ["like", "ilike"].contains(&w.to_lowercase().as_str()) => {
                word_before(s, start).map(|(w, _)| w)
            }
            Some((w, _)) if ["limit", "offset"].contains(&w.to_lowercase().as_str()) => Some(w),
            _ => None,
        },
    };
    column
        .map(|c| c.rsplit('.').next().unwrap_or(c).to_lowercase())
        .filter(|c| {
            c.chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
        })
        .unwrap_or_else(|| "value".into())
}

/// The numbers and 'strings' in `s`, outside comments, quoted identifiers,
/// dollar quotes and `{variables}` already there.
pub fn literals(s: &str) -> Vec<Literal> {
    let b = s.as_bytes();
    let mut out: Vec<Literal> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let at = if b[i] == b'\'' {
            let end = crate::sql::skip_quoted(b, i).unwrap_or(b.len());
            Some(i..end)
        } else if let Some(end) = crate::sql::skip_quoted(b, i) {
            i = end;
            continue;
        } else if b[i] == b'{' {
            i = s[i..].find('}').map_or(i + 1, |p| i + p + 1);
            continue;
        } else if b[i].is_ascii_digit()
            && !i
                .checked_sub(1)
                .is_some_and(|p| b[p].is_ascii_alphanumeric() || matches!(b[p], b'_' | b'.' | b'$'))
        {
            let mut end = i;
            while end < b.len() && (b[end].is_ascii_digit() || b[end] == b'.') {
                end += 1;
            }
            // Part of a name after all (`2fa`, `1st`).
            if end < b.len() && (b[end].is_ascii_alphabetic() || b[end] == b'_') {
                i = end;
                continue;
            }
            Some(i..end)
        } else {
            None
        };
        match at {
            Some(at) => {
                let text = s[at.clone()].to_string();
                let mut name = guess_name(s, at.start);
                // Another value with the same guessed name gets a number.
                let n = out
                    .iter()
                    .filter(|l| l.name == name || l.name.starts_with(&format!("{name}_")))
                    .count();
                if n > 0 {
                    name = format!("{name}_{}", n + 1);
                }
                i = at.end;
                out.push(Literal {
                    kind: guess_kind(&text),
                    at,
                    text,
                    on: false,
                    name,
                    default: false,
                });
            }
            None => i += 1,
        }
    }
    out
}
