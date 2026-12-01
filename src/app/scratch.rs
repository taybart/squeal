//! Scratch pads: `<squeal dir>/scratch/<name>.sql`, one per connection,
//! starting with `-- squeal: <name>` so running in it uses that connection.
//! Connecting opens the pad unless you're in a file of your own
//! (nvim/lua/squeal/scratch.lua decides, since only nvim knows).

use super::App;
use rmpv::Value;
use std::path::PathBuf;

/// A file name for a connection: safe characters kept, the rest `_`, and a
/// short hash when anything changed so "pg dev" and "pg_dev" don't share a pad.
pub fn file_name(conn: &str) -> String {
    let safe: String =
        conn.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
    let safe = safe.trim_matches('.').to_string();
    if safe == conn && !safe.is_empty() {
        return format!("{safe}.sql");
    }
    // FNV-1a: stable across runs (unlike std's hasher).
    let hash = conn.bytes().fold(0x811c9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x01000193));
    let base = if safe.is_empty() { "connection".to_string() } else { safe };
    format!("{base}-{hash:08x}.sql")
}

impl App {
    pub fn scratch_dir(&self) -> PathBuf {
        self.settings_path.parent().unwrap_or(std::path::Path::new(".")).join("scratch")
    }

    pub fn scratch_path(&self, conn: &str) -> PathBuf {
        self.scratch_dir().join(file_name(conn))
    }

    /// Tell nvim where pads live and whether to autosave them.
    pub(super) fn setup_scratch(&self) {
        let opts = Value::Map(vec![
            (Value::from("dir"), Value::from(self.scratch_dir().to_string_lossy().as_ref())),
            (Value::from("autosave"), Value::from(self.settings.scratch_autosave)),
        ]);
        self.nvim.exec_lua("require('squeal.scratch').setup(...)", vec![opts]);
    }

    /// Open `conn`'s pad, creating it with its header. `only_if_free`: not
    /// over a file you opened yourself (connecting); `:Squeal scratch` always opens.
    pub fn open_scratch(&self, conn: &str, only_if_free: bool) {
        // A temporary connection's pad is an unsaved buffer (scratch.lua).
        if self.settings.connection(conn).is_some_and(|c| c.source == crate::settings::Source::Temp) {
            let path = self.scratch_dir().join("unsaved").join(file_name(conn));
            return self.nvim.exec_lua(
                "require('squeal.scratch').open(...)",
                vec![Value::from(path.to_string_lossy().as_ref()), Value::from(only_if_free), Value::from(conn)],
            );
        }
        let path = self.scratch_path(conn);
        if !path.exists() {
            let _ = std::fs::create_dir_all(self.scratch_dir());
            if let Err(e) = std::fs::write(&path, format!("-- squeal: {conn}\n\n")) {
                return self.nvim.echo(&format!("squeal: {}: {e}", path.display()), "ErrorMsg");
            }
        }
        self.nvim.exec_lua(
            "require('squeal.scratch').open(...)",
            vec![Value::from(path.to_string_lossy().as_ref()), Value::from(only_if_free)],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::file_name;

    #[test]
    fn pad_names_are_safe_and_distinct() {
        assert_eq!(file_name("lite"), "lite.sql");
        assert_eq!(file_name("pg-dev_2.x"), "pg-dev_2.x.sql");
        let (a, b) = (file_name("pg dev"), file_name("pg_dev"));
        assert!(a.starts_with("pg_dev-") && a.ends_with(".sql"), "{a}");
        assert_ne!(a, b);
        assert_eq!(file_name("pg dev"), a, "stable");
        // Never a path: no separators, no leading dots.
        for n in ["../../etc", "a/b", ".hidden"] {
            let f = file_name(n);
            assert!(!f.contains('/') && !f.starts_with('.'), "{n} → {f}");
        }
        assert_eq!(&file_name("ü")[..2], "_-");
        assert!(file_name("").starts_with("connection-"));
    }
}
