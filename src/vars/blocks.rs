//! `[[ … ]]` around variables makes them optional: when one inside has no
//! value, the whole block is left out, so `where true [[and c.name =
//! {channel}]]` drops the condition. `{else}` in a block picks instead:
//! `[[s.name = {server_name} {else} s.id = {@server_id}]]` is the part
//! before it when everything there has a value, else the part after.
//! A `[[ … ]]` with no variable in it (postgres' `ARRAY[[1,2],[3,4]]`) is
//! left as is. Blocks don't nest.

use super::{spot_at, Spot};
use std::collections::HashMap;
use std::ops::Range;

/// A `[[ … ]]`: all of it, and its `{else}` if it has one.
pub(super) struct Block {
    at: Range<usize>,
    otherwise: Option<Range<usize>>,
}

/// The variables in a text and the `[[ … ]]` blocks around some of them.
pub(super) struct Parsed {
    pub spots: Vec<Spot>,
    blocks: Vec<Block>,
}

pub(super) fn parse(text: &str) -> Result<Parsed, String> {
    let b = text.as_bytes();
    let mut spots: Vec<Spot> = Vec::new();
    let mut blocks = Vec::new();
    // The open `[[`: where it starts, the first spot after it, its `{else}`.
    let mut open: Option<(usize, usize, Option<Range<usize>>)> = None;
    let mut i = 0;
    while i < b.len() {
        if let Some(end) = crate::sql::skip_quoted(b, i) {
            i = end;
            continue;
        }
        if b[i..].starts_with(b"[[") && open.is_none() {
            open = Some((i, spots.len(), None));
            i += 2;
            continue;
        }
        if let Some((_, _, otherwise @ None)) = &mut open {
            if b[i..].starts_with(b"{else}") {
                *otherwise = Some(i..i + 6);
                i += 6;
                continue;
            }
        }
        if b[i..].starts_with(b"]]") {
            if let Some((start, first, otherwise)) = open.take() {
                // Only a block when it holds a variable.
                if spots.len() > first {
                    for s in &mut spots[first..] {
                        s.block = Some(blocks.len());
                        s.otherwise = otherwise.as_ref().is_some_and(|e| s.at.start > e.start);
                    }
                    blocks.push(Block {
                        at: start..i + 2,
                        otherwise,
                    });
                }
                i += 2;
                continue;
            }
        }
        if b[i] == b'{' {
            if let Some(s) = spot_at(text, i)? {
                i = s.at.end;
                spots.push(s);
                continue;
            }
        }
        i += 1;
    }
    Ok(Parsed { spots, blocks })
}

/// Which part of each block is used: Some(false) the part before `{else}`
/// (all of it without one), Some(true) the part after, None neither.
fn chosen(p: &Parsed, lits: &HashMap<String, String>) -> Vec<Option<bool>> {
    let complete = |b: usize, otherwise: bool| {
        p.spots
            .iter()
            .filter(|s| s.block == Some(b) && s.otherwise == otherwise)
            .all(|s| lits.contains_key(&s.var.name))
    };
    (0..p.blocks.len())
        .map(|b| {
            if complete(b, false) {
                Some(false)
            } else if p.blocks[b].otherwise.is_some() {
                Some(true)
            } else {
                None
            }
        })
        .collect()
}

/// `text` with every variable replaced by its literal from `lits`
/// (`literals`); ones missing from it are left as written, except inside
/// `[[ … ]]`: a block missing one is left out (or its `{else}` part is
/// used), the others lose their brackets.
pub fn fill(text: &str, lits: &HashMap<String, String>) -> String {
    let Ok(p) = parse(text) else {
        return text.to_string();
    };
    let chosen = chosen(&p, lits);
    // What to put where, in order: they never overlap.
    let mut edits: Vec<(Range<usize>, &str)> = Vec::new();
    for (b, block) in p.blocks.iter().enumerate() {
        let at = &block.at;
        match (chosen[b], &block.otherwise) {
            (None, _) => edits.push((at.clone(), "")),
            (Some(false), None) => {
                edits.push((at.start..at.start + 2, ""));
                edits.push((at.end - 2..at.end, ""));
            }
            // The part before `{else}`: the rest goes, brackets and all.
            (Some(false), Some(e)) => {
                edits.push((at.start..at.start + 2, ""));
                edits.push((e.start..at.end, ""));
            }
            (Some(true), e) => {
                let e_end = e.as_ref().map_or(at.start + 2, |e| e.end);
                edits.push((at.start..e_end, ""));
                edits.push((at.end - 2..at.end, ""));
            }
        }
    }
    for s in &p.spots {
        let used = s.block.is_none_or(|b| chosen[b] == Some(s.otherwise));
        if let Some(l) = lits.get(&s.var.name).filter(|_| used) {
            edits.push((s.at.clone(), l));
        }
    }
    edits.sort_by_key(|(at, _)| at.start);
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (at, with) in edits {
        out.push_str(&text[last..at.start]);
        out.push_str(with);
        last = at.end;
    }
    out.push_str(&text[last..]);
    out
}

/// What's missing when a block's `{else}` part is used but has no value
/// for one of its variables (they're optional until then).
pub fn check(text: &str, lits: &HashMap<String, String>) -> Result<(), String> {
    let p = parse(text)?;
    let chosen = chosen(&p, lits);
    let missing = p.spots.iter().find(|s| {
        s.otherwise
            && s.block.is_some_and(|b| chosen[b] == Some(true))
            && !lits.contains_key(&s.var.name)
    });
    match missing {
        None => Ok(()),
        Some(s) if s.var.fixed => Err(format!(
            "@{0}: the connection has no {0} in its vars",
            s.var.name
        )),
        Some(s) => Err(format!("{} is needed", s.var.name)),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{find, literals};
    use super::*;

    fn none() -> HashMap<String, String> {
        HashMap::new()
    }

    #[test]
    fn optional_blocks_drop_out_when_blank() {
        let sql = "select * from messages m join channels c on c.id = m.channel_id\n\
                   where [[c.name = {channel} and]] c.server_id = {server='VGdn''5'}\n\
                   [[and m.user_id = {user:int} and m.kind = {kind=chat}]] limit 5";
        let vars = find(sql).unwrap();
        let optional: Vec<(&str, bool)> =
            vars.iter().map(|v| (v.name.as_str(), v.optional)).collect();
        assert_eq!(
            optional,
            [
                ("channel", true),
                ("server", false),
                ("user", true),
                ("kind", true)
            ]
        );
        // A quoted default is the value inside the quotes.
        assert_eq!(vars[1].default.as_deref(), Some("VGdn'5"));

        let blank = literals(&vars, &HashMap::new(), &none()).unwrap();
        assert_eq!(
            fill(sql, &blank),
            "select * from messages m join channels c on c.id = m.channel_id\n\
             where  c.server_id = 'VGdn''5'\n limit 5"
        );
        let typed = HashMap::from([
            ("channel".to_string(), "general".to_string()),
            ("user".to_string(), "4".to_string()),
        ]);
        assert_eq!(
            fill(sql, &literals(&vars, &typed, &none()).unwrap()),
            "select * from messages m join channels c on c.id = m.channel_id\n\
             where c.name = 'general' and c.server_id = 'VGdn''5'\n\
             and m.user_id = 4 and m.kind = 'chat' limit 5"
        );
        // A bad optional value is still an error.
        let bad = HashMap::from([("user".to_string(), "x".to_string())]);
        assert_eq!(
            literals(&vars, &bad, &none()).unwrap_err(),
            "user should be a whole number"
        );
    }

    #[test]
    fn brackets_without_variables_are_sql() {
        let sql = "select ARRAY[[1,2],[3,4]], {a} [[and b = {b}";
        let vars = find(sql).unwrap();
        // An unclosed [[ isn't a block: b is needed.
        assert!(vars.iter().all(|v| !v.optional));
        let lits = HashMap::from([
            ("a".to_string(), "1".to_string()),
            ("b".to_string(), "2".to_string()),
        ]);
        assert_eq!(fill(sql, &lits), "select ARRAY[[1,2],[3,4]], 1 [[and b = 2");
        // Used outside a block too: needed.
        let vars = find("select {a} [[where x = {a}]]").unwrap();
        assert!(!vars[0].optional);
    }

    #[test]
    fn else_picks_one_condition() {
        let sql = "select * from m join servers s on s.id = m.server_id\n\
                   where [[json_extract(s.settings, '$.name') = {server_name} {else} s.id = {@server_id}]];";
        let vars = find(sql).unwrap();
        // Both sides are optional until the else side is the one used.
        assert!(vars.iter().all(|v| v.optional), "{vars:?}");
        let conn = HashMap::from([("server_id".to_string(), "VGdn".to_string())]);
        let lits = literals(&vars, &none(), &conn).unwrap();
        assert_eq!(
            fill(sql, &lits),
            "select * from m join servers s on s.id = m.server_id\nwhere  s.id = 'VGdn';"
        );
        assert_eq!(check(sql, &lits), Ok(()));
        let typed = HashMap::from([("server_name".to_string(), "harmony".to_string())]);
        let lits = literals(&vars, &typed, &conn).unwrap();
        assert_eq!(
            fill(sql, &lits),
            "select * from m join servers s on s.id = m.server_id\nwhere json_extract(s.settings, '$.name') = 'harmony' ;"
        );
        // Named, the connection needn't have an id; neither: the else side's is missing.
        let lits = literals(&vars, &typed, &none()).unwrap();
        assert_eq!(check(sql, &lits), Ok(()));
        let lits = literals(&vars, &none(), &none()).unwrap();
        assert_eq!(
            check(sql, &lits).unwrap_err(),
            "@server_id: the connection has no server_id in its vars"
        );
        // `{else}` outside a block is just text.
        assert!(find("select '{else}', {else}").unwrap().is_empty());
    }
}
