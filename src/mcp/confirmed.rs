//! The access you've confirmed per connection, kept in
//! `<state dir>/mcp/access.json`, so an edit to config.lua (by anyone,
//! an LLM client with file access included) can't raise what a client may
//! do on its own. A connection's effective access is the lower of what
//! config.lua says and what you confirmed; a raise waits for you
//! (`approvals.rs`). Lowering takes effect at once, and is remembered.
//! No file yet (first run) means nothing is confirmed: each exposed
//! connection asks once.

use crate::settings::mcp::Access;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Default)]
pub struct Confirmed {
    levels: HashMap<String, Access>,
    /// Raises you said no to this session: not asked again for that level.
    declined: HashMap<String, Access>,
    loaded: bool,
}

fn path() -> PathBuf {
    crate::commands::state_dir().join("mcp").join("access.json")
}

fn parse(name: &str) -> Option<Access> {
    match name {
        "saved" => Some(Access::Saved),
        "read" => Some(Access::Read),
        "write" => Some(Access::Write),
        _ => None,
    }
}

impl Confirmed {
    fn load(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        if cfg!(test) {
            return;
        }
        let Ok(text) = std::fs::read_to_string(path()) else {
            return;
        };
        let Ok(serde_json::Value::Object(m)) = serde_json::from_str(&text) else {
            return;
        };
        self.levels = m
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), parse(v.as_str()?)?)))
            .collect();
    }

    fn save(&self) {
        if cfg!(test) {
            return;
        }
        let m: serde_json::Map<String, serde_json::Value> = self
            .levels
            .iter()
            .map(|(k, v)| (k.clone(), v.name().into()))
            .collect();
        let p = path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, serde_json::Value::Object(m).to_string());
    }

    /// What clients may do now, given what config.lua asks for (`raw`).
    /// Raises above what's confirmed are asked about when `ask` (the
    /// server is on), once per level.
    pub fn effective(
        &mut self,
        raw: &HashMap<String, Access>,
        ask: bool,
    ) -> HashMap<String, Access> {
        self.load();
        let mut out = HashMap::new();
        let mut dirty = false;
        for (name, &want) in raw {
            let have = self.levels.get(name).copied();
            if have >= Some(want) {
                if have > Some(want) {
                    self.levels.insert(name.clone(), want);
                    dirty = true;
                }
                out.insert(name.clone(), want);
                continue;
            }
            if let Some(h) = have {
                out.insert(name.clone(), h);
            }
            if ask && self.declined.get(name) != Some(&want) {
                super::approvals::ask_raise(name, have, want);
            }
        }
        let before = self.levels.len();
        self.levels.retain(|name, _| raw.contains_key(name));
        dirty |= self.levels.len() != before;
        // A raise config.lua no longer asks for, or that's confirmed now, goes.
        let levels = &self.levels;
        super::approvals::drop_raises(|conn, to| {
            ask && raw.get(conn) == Some(&to) && levels.get(conn).copied() < Some(to)
        });
        if dirty {
            self.save();
        }
        out
    }

    pub fn answered(&mut self, conn: &str, to: Access, allowed: bool) {
        self.load();
        if allowed {
            self.levels.insert(conn.to_string(), to);
            self.declined.remove(conn);
            self.save();
        } else {
            self.declined.insert(conn.to_string(), to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(pairs: &[(&str, Access)]) -> HashMap<String, Access> {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    /// The queue is shared: these two shouldn't clear each other's raises.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn raises_wait_lowering_doesnt() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut c = Confirmed::default();
        // Nothing confirmed: nothing exposed yet (not asking, the server's off).
        let got = c.effective(&raw(&[("t-conf-a", Access::Read)]), false);
        assert!(got.is_empty());
        c.answered("t-conf-a", Access::Read, true);
        assert_eq!(
            c.effective(&raw(&[("t-conf-a", Access::Read)]), false)
                .get("t-conf-a"),
            Some(&Access::Read)
        );
        // config.lua says write: still read until allowed.
        let got = c.effective(&raw(&[("t-conf-a", Access::Write)]), false);
        assert_eq!(got.get("t-conf-a"), Some(&Access::Read));
        // Lowering is at once, and then raising back asks again.
        let got = c.effective(&raw(&[("t-conf-a", Access::Saved)]), false);
        assert_eq!(got.get("t-conf-a"), Some(&Access::Saved));
        let got = c.effective(&raw(&[("t-conf-a", Access::Read)]), false);
        assert_eq!(got.get("t-conf-a"), Some(&Access::Saved));
    }

    #[test]
    fn a_raise_is_asked_once_per_level() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut c = Confirmed::default();
        let r = raw(&[("t-conf-b", Access::Write)]);
        c.effective(&r, true);
        c.effective(&r, true);
        let asks = || {
            super::super::approvals::pending()
                .into_iter()
                .filter(|q| q.ask.conn() == "t-conf-b")
                .count()
        };
        assert_eq!(asks(), 1);
        c.answered("t-conf-b", Access::Write, false);
        super::super::approvals::drop_raises(|conn, _| conn != "t-conf-b");
        c.effective(&r, true);
        assert_eq!(asks(), 0, "declined: not asked again");
    }
}
