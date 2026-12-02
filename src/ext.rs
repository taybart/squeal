//! State for nvim's externalized UI pieces: `ext_cmdline`, `ext_popupmenu`,
//! `ext_messages` (+ `hl_group_set` so we can style them with Pmenu & co).
//!
//! Lives on the reader thread next to the grid and is cloned into each `Frame`.
//! Timing decisions (fading messages, dismissing :messages) are made by the UI.

use crate::grid::{parse_hl_map, HlAttr};
use rmpv::Value;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum ChunkStyle {
    /// An `hl_attr_define` id.
    Attr(u32),
    /// Attributes given inline (older cmdline chunk format).
    Inline(HlAttr),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    pub text: String,
    pub style: ChunkStyle,
}

pub type Line = Vec<Chunk>;

pub fn line_text(line: &Line) -> String {
    line.iter().map(|c| c.text.as_str()).collect()
}

/// Parse `[[attr, text, hl_id?], ...]` where attr is an id or an attr map.
pub fn parse_line(v: &Value) -> Line {
    let Value::Array(chunks) = v else {
        return Vec::new();
    };
    chunks
        .iter()
        .filter_map(|c| {
            let Value::Array(c) = c else { return None };
            let text = c.get(1)?.as_str()?.to_string();
            let style = match c.first() {
                Some(Value::Map(m)) => ChunkStyle::Inline(parse_hl_map(m)),
                Some(v) => ChunkStyle::Attr(v.as_u64().unwrap_or(0) as u32),
                None => ChunkStyle::Attr(0),
            };
            Some(Chunk { text, style })
        })
        .collect()
}

#[derive(Clone, Debug, Default)]
pub struct Cmdline {
    pub content: Line,
    /// Cursor as a byte offset into the content text.
    pub pos: usize,
    pub firstc: String,
    pub prompt: String,
    pub indent: usize,
    pub level: u64,
    /// Pending special char (after <C-v>, <C-r>, ...) and whether it shifts text.
    pub special: Option<(String, bool)>,
}

#[derive(Clone, Debug)]
pub struct PumItem {
    pub word: String,
    pub kind: String,
    pub menu: String,
}

#[derive(Clone, Debug)]
pub struct Popupmenu {
    pub items: Arc<Vec<PumItem>>,
    pub selected: i64,
    pub row: i64,
    /// Grid column, or byte offset into the cmdline when `grid == -1`.
    pub col: i64,
    pub grid: i64,
}

#[derive(Clone, Debug)]
pub struct Message {
    pub id: String,
    pub kind: String,
    pub content: Line,
    /// Bumped whenever the message is (re)shown, so the UI can restart its timer.
    pub seq: u64,
}

#[derive(Clone, Debug, Default)]
pub struct ExtState {
    /// Nested cmdlines by level; the last one is the active one.
    pub cmdlines: Vec<Cmdline>,
    pub block: Vec<Line>,
    pub pum: Option<Popupmenu>,
    pub messages: Vec<Message>,
    pub history: Vec<Message>,
    /// Bumped on every `msg_history_show`; UI hides the panel once dismissed.
    pub history_seq: u64,
    pub showmode: Line,
    pub showcmd: Line,
    pub ruler: Line,
    pub hl_groups: Arc<HashMap<String, u32>>,
    /// Groups nvim doesn't report to UIs, sent by the plugin (`squeal_hl`,
    /// nvim/lua/squeal/colors.lua): diagnostics, Comment, NormalFloat, ….
    pub extra_hl: Arc<HashMap<String, HlAttr>>,
    next_seq: u64,
}

fn s(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or_default().to_string()
}

fn id_key(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.as_str().unwrap_or_default().to_string(),
        Some(v) if v.is_u64() || v.is_i64() => v.to_string(),
        _ => String::new(),
    }
}

impl ExtState {
    fn seq(&mut self) -> u64 {
        self.next_seq += 1;
        self.next_seq
    }

    /// Returns false for events this module doesn't own.
    pub fn apply(&mut self, name: &str, args: &[Value]) -> bool {
        match name {
            "hl_group_set" => {
                if let (Some(n), Some(id)) = (args.first().and_then(Value::as_str), args.get(1)) {
                    Arc::make_mut(&mut self.hl_groups)
                        .insert(n.to_string(), id.as_u64().unwrap_or(0) as u32);
                }
            }

            "cmdline_show" => {
                let level = args.get(5).and_then(Value::as_u64).unwrap_or(1);
                let cl = Cmdline {
                    content: args.first().map(parse_line).unwrap_or_default(),
                    pos: args.get(1).and_then(Value::as_u64).unwrap_or(0) as usize,
                    firstc: s(args.get(2)),
                    prompt: s(args.get(3)),
                    indent: args.get(4).and_then(Value::as_u64).unwrap_or(0) as usize,
                    level,
                    special: None,
                };
                self.cmdlines.retain(|c| c.level < level);
                self.cmdlines.push(cl);
            }
            "cmdline_pos" => {
                let level = args.get(1).and_then(Value::as_u64).unwrap_or(1);
                if let Some(c) = self.cmdlines.iter_mut().find(|c| c.level == level) {
                    c.pos = args.first().and_then(Value::as_u64).unwrap_or(0) as usize;
                    c.special = None;
                }
            }
            "cmdline_special_char" => {
                let level = args.get(2).and_then(Value::as_u64).unwrap_or(1);
                if let Some(c) = self.cmdlines.iter_mut().find(|c| c.level == level) {
                    c.special = Some((
                        s(args.first()),
                        args.get(1).and_then(Value::as_bool).unwrap_or(false),
                    ));
                }
            }
            "cmdline_hide" => {
                let level = args.first().and_then(Value::as_u64).unwrap_or(1);
                self.cmdlines.retain(|c| c.level < level);
                if self.cmdlines.is_empty() {
                    self.block.clear();
                }
            }
            "cmdline_block_show" => {
                self.block = match args.first() {
                    Some(Value::Array(lines)) => lines.iter().map(parse_line).collect(),
                    _ => Vec::new(),
                };
            }
            "cmdline_block_append" => {
                if let Some(l) = args.first() {
                    self.block.push(parse_line(l));
                }
            }
            "cmdline_block_hide" => self.block.clear(),

            "popupmenu_show" => {
                let items = match args.first() {
                    Some(Value::Array(items)) => items
                        .iter()
                        .map(|it| {
                            let a = it.as_array().map(Vec::as_slice).unwrap_or(&[]);
                            PumItem {
                                word: s(a.first()),
                                kind: s(a.get(1)),
                                menu: s(a.get(2)),
                            }
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                self.pum = Some(Popupmenu {
                    items: Arc::new(items),
                    selected: args.get(1).and_then(Value::as_i64).unwrap_or(-1),
                    row: args.get(2).and_then(Value::as_i64).unwrap_or(0),
                    col: args.get(3).and_then(Value::as_i64).unwrap_or(0),
                    grid: args.get(4).and_then(Value::as_i64).unwrap_or(1),
                });
            }
            "popupmenu_select" => {
                if let Some(p) = &mut self.pum {
                    p.selected = args.first().and_then(Value::as_i64).unwrap_or(-1);
                }
            }
            "popupmenu_hide" => self.pum = None,

            "msg_show" => self.msg_show(args),
            "msg_clear" => self.messages.clear(),
            "msg_showmode" => self.showmode = args.first().map(parse_line).unwrap_or_default(),
            "msg_showcmd" => self.showcmd = args.first().map(parse_line).unwrap_or_default(),
            "msg_ruler" => self.ruler = args.first().map(parse_line).unwrap_or_default(),
            "msg_history_show" => {
                let entries = match args.first() {
                    Some(Value::Array(e)) => e.as_slice(),
                    _ => &[],
                };
                let mut history: Vec<Message> = Vec::new();
                for e in entries {
                    let a = e.as_array().map(Vec::as_slice).unwrap_or(&[]);
                    let content = a.get(1).map(parse_line).unwrap_or_default();
                    let append = a.get(2).and_then(Value::as_bool).unwrap_or(false);
                    match history.last_mut() {
                        Some(last) if append => last.content.extend(content),
                        _ => history.push(Message {
                            id: String::new(),
                            kind: s(a.first()),
                            content,
                            seq: 0,
                        }),
                    }
                }
                self.history = history;
                self.history_seq = self.seq();
            }
            _ => return false,
        }
        true
    }

    fn msg_show(&mut self, args: &[Value]) {
        let kind = s(args.first());
        let content = args.get(1).map(parse_line).unwrap_or_default();
        let replace_last = args.get(2).and_then(Value::as_bool).unwrap_or(false);
        let append = args.get(4).and_then(Value::as_bool).unwrap_or(false);
        let id = id_key(args.get(5));

        if kind == "empty" || (content.is_empty() && !append) {
            self.messages.clear();
            return;
        }
        let seq = self.seq();
        if !id.is_empty() {
            if let Some(m) = self.messages.iter_mut().find(|m| m.id == id) {
                m.kind = kind;
                m.content = content;
                m.seq = seq;
                return;
            }
        }
        match self.messages.last_mut() {
            Some(last) if replace_last => {
                *last = Message {
                    id,
                    kind,
                    content,
                    seq,
                }
            }
            Some(last) if append => {
                last.content.extend(content);
                last.seq = seq;
            }
            _ => self.messages.push(Message {
                id,
                kind,
                content,
                seq,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunks(parts: &[(u64, &str)]) -> Value {
        Value::Array(
            parts
                .iter()
                .map(|(a, t)| Value::Array(vec![Value::from(*a), Value::from(*t), Value::from(0)]))
                .collect(),
        )
    }

    #[test]
    fn cmdline_levels_and_hide() {
        let mut e = ExtState::default();
        let show = |lvl: u64, text: &str| {
            vec![
                chunks(&[(0, text)]),
                Value::from(text.len()),
                Value::from(":"),
                Value::from(""),
                Value::from(0),
                Value::from(lvl),
                Value::from(0),
            ]
        };
        e.apply("cmdline_show", &show(1, "echo "));
        e.apply("cmdline_show", &show(2, "1+1"));
        assert_eq!(e.cmdlines.len(), 2);
        assert_eq!(line_text(&e.cmdlines[1].content), "1+1");
        e.apply("cmdline_hide", &[Value::from(2), Value::from(false)]);
        assert_eq!(e.cmdlines.len(), 1);
        e.apply("cmdline_pos", &[Value::from(2), Value::from(1)]);
        assert_eq!(e.cmdlines[0].pos, 2);
        e.apply("cmdline_hide", &[Value::from(1), Value::from(true)]);
        assert!(e.cmdlines.is_empty());
    }

    #[test]
    fn inline_attr_chunks() {
        let mut m = Vec::new();
        m.push((Value::from("bold"), Value::from(true)));
        let v = Value::Array(vec![Value::Array(vec![Value::Map(m), Value::from("hi")])]);
        let line = parse_line(&v);
        assert_eq!(line[0].text, "hi");
        assert!(matches!(line[0].style, ChunkStyle::Inline(a) if a.bold));
    }

    #[test]
    fn messages_replace_append_and_id() {
        let mut e = ExtState::default();
        let msg = |kind: &str, text: &str, replace: bool, append: bool, id: Value| {
            vec![
                Value::from(kind),
                chunks(&[(0, text)]),
                Value::from(replace),
                Value::from(true),
                Value::from(append),
                id,
            ]
        };
        e.apply("msg_show", &msg("echo", "a", false, false, Value::from(1)));
        e.apply("msg_show", &msg("echo", "b", false, false, Value::from(2)));
        e.apply("msg_show", &msg("echo", "c", true, false, Value::from(3)));
        assert_eq!(
            e.messages
                .iter()
                .map(|m| line_text(&m.content))
                .collect::<Vec<_>>(),
            vec!["a", "c"]
        );
        e.apply("msg_show", &msg("echo", "+", false, true, Value::from(4)));
        assert_eq!(line_text(&e.messages[1].content), "c+");
        // Same id updates in place (progress messages).
        e.apply(
            "msg_show",
            &msg("progress", "50%", false, false, Value::from("lsp")),
        );
        e.apply(
            "msg_show",
            &msg("progress", "90%", false, false, Value::from("lsp")),
        );
        assert_eq!(e.messages.len(), 3);
        assert_eq!(line_text(&e.messages[2].content), "90%");
        e.apply("msg_show", &msg("empty", "", false, false, Value::from(9)));
        assert!(e.messages.is_empty());
    }

    #[test]
    fn popupmenu_show_select_hide() {
        let mut e = ExtState::default();
        let item = |w: &str| Value::Array(vec![w.into(), "v".into(), "[buf]".into(), "".into()]);
        e.apply(
            "popupmenu_show",
            &[
                Value::Array(vec![item("select"), item("set")]),
                0.into(),
                3.into(),
                4.into(),
                Value::from(-1),
            ],
        );
        let p = e.pum.as_ref().unwrap();
        assert_eq!((p.items.len(), p.selected, p.grid), (2, 0, -1));
        e.apply("popupmenu_select", &[1.into()]);
        assert_eq!(e.pum.as_ref().unwrap().selected, 1);
        e.apply("popupmenu_hide", &[]);
        assert!(e.pum.is_none());
    }
}
