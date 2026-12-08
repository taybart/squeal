//! `config.lua`: evaluated by the embedded nvim (`dofile`), so it can use
//! anything nvim's Lua can: `os.getenv`, `vim.fn.system('op read …')`,
//! `require` your own modules. Function values are called at load time.
//! Saving the file reloads it (BufWritePost); `:Squeal reload` does too.
//! `connections.lua` beside it holds connections squeal saves; it's merged
//! in, and config.lua wins on a name clash (each `Connection` has a `source`).
//!
//! ```lua
//! return {
//!   default_connection = 'acme local',
//!   ui = { cmdline = 'bottom' },          -- or 'center'
//!                                         -- window_picker = 'fuzzy': <C-w><Space> lists windows and
//!                                         -- panes in vim.ui.select; 'labels': a letter over each
//!   colorscheme = 'gruvbox',              -- :colorscheme in squeal (your nvim config's otherwise)
//!                                         -- or { dark = 'gruvbox', light = 'catppuccin-latte' }
//!   background = 'system',                -- or 'dark'/'light'; see settings/look.rs
//!   font = { name = 'JetBrainsMono', size = 16 }, -- name may be a list of fallbacks
//!                                         -- ligatures = true: needs a font whose ligatures keep
//!                                         -- one glyph per cell (Fira Code, JetBrains Mono, ...)
//!   max_rows = 100000,                    -- most rows a result loads as you scroll; 0 = no cap
//!   scratch = { autosave = false },       -- write scratch pads on leave/focus loss/quit
//!                                         -- dir = '~/sql/pads' (default ~/.local/state/squeal/scratch)
//!   keys = { ['<C-f>'] = '<C-w>' },       -- key remaps, squeal only: in the explorer and grid
//!                                         -- (one key each), and normal-mode maps in its nvim
//!   connections = {
//!     ['acme local'] = { type = 'sqlite', path = '~/dev/acme/api/acme.db' },
//!     ['pg dev'] = { type = 'postgres', url = 'postgres://me@localhost/dev' },
//!     ['pg prod'] = {
//!       type = 'postgres', host = 'db.internal', user = 'me', database = 'app',
//!       label = 'PROD', color = 'error',     -- badge by the name; error/warn/ok/info/hint or '#hex'
//!       production = true,                    -- confirm before anything that changes data
//!       mcp = 'saved',                        -- LLM clients (squeal --mcp) may run its saved
//!                                             -- queries; 'read'/'write' allow more (settings/mcp.rs)
//!       password = squeal.op('op://prod/db/pw'), -- read with 1Password's `op` on first connect
//!                                                 -- (url/host/port/user/database/path work too)
//!                                                 -- squeal.op(ref, 'my.1password.com'): from that account
//!                                                 -- or squeal.keychain('service'): the macOS Keychain
//!     },
//!     work = {                              -- a folder: a table without `type` (nests);
//!                                           -- this one is picked as 'work:api dev'
//!       vars = { team_id = 7 },             -- values for queries' {team_id} / {@team_id}
//!                                           -- (on a connection too; settings/vars.rs)
//!       ['api dev'] = { type = 'postgres', url = 'postgres://me@localhost/api' },
//!     },
//!   },
//! }
//! ```

pub mod connection;
pub mod look;
pub mod mcp;
pub mod uri;
pub mod vars;
pub mod write;

use crate::overlay::CmdlinePos;
use crate::render::FontSpec;
use crate::rpc::Nvim;
use rmpv::Value;

pub use connection::*;
use std::path::PathBuf;

pub const DEFAULT_MAX_ROWS: usize = 100_000;

pub const TEMPLATE: &str = r#"-- squeal settings: evaluated by neovim, saved = reloaded
return {
  -- default_connection = 'local',
  -- ui = { cmdline = 'bottom' }, -- or 'center' (a floating palette)
  -- ui = { window_picker = 'fuzzy' }, -- <C-w><Space>: or 'labels' (a letter over each window)
  -- colorscheme = 'gruvbox', -- squeal's colorscheme (else your nvim config's)
  -- colorscheme = { dark = 'gruvbox', light = 'catppuccin-latte' }, -- follows macOS light/dark
  -- background = 'system', -- or 'dark' / 'light' (default: 'system' with a dark/light colorscheme)
  -- font = { name = 'JetBrainsMono', size = 16 }, -- name can be a list: { 'Iosevka', 'Menlo' }
  -- font = { ligatures = true }, -- if text drifts out of its cells, use another font or turn it off
  -- max_rows = 100000, -- most rows a result loads as you scroll (0 = no cap)
  -- scratch = { autosave = false, dir = '~/.local/state/squeal/scratch' },
  -- keys = { ['<C-f>'] = '<C-w>' }, -- remaps in squeal only: its panes and its nvim (normal mode)
  connections = {
    -- ['local'] = { type = 'sqlite', path = '~/data/app.db' },
    -- ['pg dev'] = { type = 'postgres', url = 'postgres://me@localhost/dev', label = 'DEV', color = 'ok' },
    -- work = { ['api'] = { type = 'postgres', url = 'postgres://me@db/api' } }, -- a folder
    -- work = { vars = { team_id = 7 } }, -- values queries' {team_id} (default) and {@team_id} (not asked) use
    -- work = { vars = { team_id = { { 7, 'core' }, { 9, 'growth' } } } }, -- a list: a choice in the run form
  },
}
"#;

pub fn path() -> PathBuf {
    let env = std::env::var("SQUEAL_CONFIG")
        .or_else(|_| std::env::var("SQUEAL_SETTINGS"))
        .ok();
    resolve(env.as_deref(), &crate::commands::squeal_dir())
}

/// The env override, else `<dir>/config.lua`, else a `settings.lua` from
/// before the rename (loaded, with a warning to rename it).
fn resolve(env: Option<&str>, dir: &std::path::Path) -> PathBuf {
    if let Some(p) = env {
        return PathBuf::from(expand(p));
    }
    let config = dir.join("config.lua");
    let legacy = dir.join(LEGACY_NAME);
    if !config.exists() && legacy.exists() {
        return legacy;
    }
    config
}

const LEGACY_NAME: &str = "settings.lua";

/// Loaded from a pre-rename `settings.lua`: what to tell the user.
fn legacy_warning(path: &str) -> Option<String> {
    let p = std::path::Path::new(path);
    (p.file_name()? == LEGACY_NAME && p.with_file_name("config.lua") != p)
        .then(|| format!("settings.lua is now config.lua: rename {path}"))
}

/// connections.lua: connections squeal saves, next to config.lua.
pub fn connections_path_for(settings: &std::path::Path) -> PathBuf {
    settings
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .join("connections.lua")
}

pub fn load_from(nvim: &Nvim, path: &std::path::Path) {
    let conns = connections_path_for(path);
    nvim.exec_lua(
        "require('squeal.settings').start(...)",
        vec![
            Value::from(path.to_string_lossy().as_ref()),
            Value::from(conns.to_string_lossy().as_ref()),
        ],
    );
}

pub fn reload(nvim: &Nvim) {
    nvim.exec_lua("require('squeal.settings').load()", vec![]);
}

pub fn expand(p: &str) -> String {
    match p.strip_prefix("~/") {
        Some(rest) => format!("{}/{rest}", std::env::var("HOME").unwrap_or_default()),
        None => p.to_string(),
    }
}

/// How `<C-w><Space>` picks a window or pane (`ui.window_picker`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum WindowPicker {
    /// A list in `vim.ui.select` (your picker, if it replaces it).
    #[default]
    Fuzzy,
    /// A letter over each one.
    Labels,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub connections: Vec<Connection>,
    pub default_connection: Option<String>,
    pub cmdline: Option<CmdlinePos>,
    pub window_picker: WindowPicker,
    /// Overrides 'guifont' (SQUEAL_FONT still wins).
    pub font: Option<FontSetting>,
    /// Most rows a result loads (a page at a time); `Some(0)` means no cap. See `row_cap`.
    pub max_rows: Option<usize>,
    /// Problems with individual entries; the rest still loads.
    pub warnings: Vec<String>,
    /// connections.lua exists but didn't load, so squeal mustn't rewrite it.
    pub connections_broken: bool,
    /// `scratch = { autosave = true }`: write scratch pads on leave/focus loss/quit.
    pub scratch_autosave: bool,
    /// `scratch = { dir = '…' }`: where pads live (tilde-expanded); default
    /// `<state dir>/scratch` (`App::scratch_dir`).
    pub scratch_dir: Option<PathBuf>,
    /// `colorscheme` and `background`: what squeal sets in its nvim.
    pub look: look::Look,
    /// `keys = { ['<C-f>'] = '<C-w>' }`: one pane key standing for another,
    /// in nvim notation (normalized like `keys::to_nvim` sends them).
    /// nvim gets the same table as normal-mode maps (nvim/lua/squeal/init.lua).
    pub keys: Vec<(String, String)>,
    /// `ui = { accent = '…' }`: the titlebar's color (`titlebar.rs`), a
    /// Diagnostic name or `#rrggbb`.
    pub accent: Option<String>,
    /// `ui = { titlebar = 'solid' }`: the whole titlebar in the accent,
    /// rather than tinted with it (`'tint'`, the default).
    pub titlebar_solid: bool,
    /// `ui = { tabs = false }`: no tab bar over the editor (for buffer
    /// pickers instead).
    pub hide_tabs: bool,
    /// `vars = { … }` in `connections` (`vars.rs`): see `vars_for`.
    pub vars: vars::ConnVars,
    /// `mcp = { … }`, and each connection's `mcp = …` (`mcp.rs`).
    pub mcp: mcp::McpSettings,
}

impl Settings {
    /// The row cap for results (default 100k, `max_rows = 0` turns it off).
    pub fn row_cap(&self) -> Option<usize> {
        match self.max_rows {
            Some(0) => None,
            Some(n) => Some(n),
            None => Some(DEFAULT_MAX_ROWS),
        }
    }

    /// A key in the explorer or grid, after `keys` remaps.
    pub fn pane_key<'a>(&'a self, key: &'a str) -> &'a str {
        self.keys
            .iter()
            .find(|(from, _)| from == key)
            .map_or(key, |(_, to)| to.as_str())
    }

    /// The connection by its full name (`acme:local`), or by its own
    /// name alone when only one has it (`default_connection = 'local'`, and
    /// pads from before folders were part of the name).
    pub fn connection(&self, name: &str) -> Option<&Connection> {
        self.connections
            .iter()
            .find(|c| c.name == name)
            .or_else(|| {
                let mut by_leaf = self
                    .connections
                    .iter()
                    .filter(|c| !c.folder.is_empty() && c.leaf() == name);
                match (by_leaf.next(), by_leaf.next()) {
                    (Some(c), None) => Some(c),
                    _ => None,
                }
            })
    }
}

// Built once per settings load, so its size doesn't matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, PartialEq)]
pub enum Loaded {
    Ok(Settings),
    Missing(String),
    Error(String),
}

pub(super) fn get<'a>(m: &'a [(Value, Value)], key: &str) -> Option<&'a Value> {
    m.iter()
        .find(|(k, _)| k.as_str() == Some(key))
        .map(|(_, v)| v)
}

pub(super) fn get_str(m: &[(Value, Value)], key: &str) -> Option<String> {
    get(m, key).and_then(Value::as_str).map(str::to_string)
}

pub(super) fn get_port(m: &[(Value, Value)], key: &str) -> Option<u16> {
    get(m, key)
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
}

/// `<c-f>` → `<C-f>`, `<s-tab>` → `<S-Tab>`: how the panes see keys.
/// Single characters and multi-key sequences stay as written.
fn norm_key(k: &str) -> String {
    let Some(inner) = k
        .strip_prefix('<')
        .and_then(|k| k.strip_suffix('>'))
        .filter(|i| !i.contains('<'))
    else {
        return k.to_string();
    };
    let mut parts: Vec<String> = inner.split('-').map(str::to_string).collect();
    let last = parts.pop().unwrap_or_default();
    let mut out: Vec<String> = parts.iter().map(|m| m.to_uppercase()).collect();
    out.push(if last.chars().count() == 1 {
        last
    } else {
        let mut c = last.chars();
        c.next().map_or(String::new(), |f| {
            f.to_uppercase()
                .chain(c.flat_map(char::to_lowercase))
                .collect()
        })
    });
    let name = out.join("-");
    // nvim's own spellings for a few names.
    let name = match name.as_str() {
        "Cr" | "Return" | "Enter" => "CR".into(),
        "Esc" | "Escape" => "Esc".into(),
        "Bs" => "BS".into(),
        _ => name,
    };
    format!("<{name}>")
}

pub(super) fn as_map(v: &Value) -> &[(Value, Value)] {
    match v {
        Value::Map(m) => m,
        _ => &[], // Lua's {} arrives as an empty array
    }
}

/// `font` from config.lua. Either part may be missing; the rest comes
/// from 'guifont'.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FontSetting {
    pub families: Vec<String>,
    pub size: Option<f32>,
    /// Off by default. Fonts that merge `->` into one glyph break cell
    /// snapping (see `render.rs`); that's on the font, not us.
    pub ligatures: Option<bool>,
}

impl FontSetting {
    /// Fill the gaps from 'guifont'.
    pub fn over(&self, base: FontSpec) -> FontSpec {
        FontSpec {
            families: if self.families.is_empty() {
                base.families
            } else {
                self.families.clone()
            },
            size: self.size.unwrap_or(base.size),
        }
    }
}

/// `font = { name = 'X' | { 'X', 'Y' }, size = 16, ligatures = true }`, or a guifont string `'X:h16'`.
fn parse_font(v: &Value) -> Result<FontSetting, String> {
    if let Some(s) = v.as_str() {
        let f = FontSpec::parse(s);
        return Ok(FontSetting {
            families: f.families,
            size: s.contains(":h").then_some(f.size),
            ligatures: None,
        });
    }
    let m = as_map(v);
    let families: Vec<String> = match get(m, "name") {
        Some(Value::String(s)) => vec![s.as_str().unwrap_or_default().to_string()],
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect(),
        _ => vec![],
    };
    let size = match get(m, "size") {
        None => None,
        Some(v) => match v.as_f64().or_else(|| v.as_u64().map(|n| n as f64)) {
            Some(n) if n > 0.0 && n < 200.0 => Some(n as f32),
            _ => return Err(format!("font.size: expected a number, got {v}")),
        },
    };
    let ligatures = match get(m, "ligatures") {
        None => None,
        Some(v) => match v.as_bool() {
            Some(b) => Some(b),
            None => return Err(format!("font.ligatures: expected true/false, got {v}")),
        },
    };
    if families.is_empty() && size.is_none() && ligatures.is_none() {
        return Err("font: expected { name = '…', size = 14, ligatures = false }".into());
    }
    Ok(FontSetting {
        families,
        size,
        ligatures,
    })
}

/// Parse the `squeal_settings` notification.
pub fn parse(params: &[Value]) -> Loaded {
    let Some(Value::Map(m)) = params.first() else {
        return Loaded::Error("bad settings payload".into());
    };
    let path = get_str(m, "path").unwrap_or_default();
    if let Some(e) = get_str(m, "error") {
        return Loaded::Error(e);
    }
    let missing = get(m, "missing").and_then(Value::as_bool) == Some(true);
    let squeal_conns = get(m, "connections");
    if missing && squeal_conns.is_none() {
        return Loaded::Missing(path);
    }
    // No config.lua but a connections.lua: defaults plus those connections.
    let root = match get(m, "settings") {
        Some(r) => as_map(r),
        None if missing => &[],
        None => return Loaded::Error("no settings in payload".into()),
    };
    let mut s = Settings {
        default_connection: get_str(root, "default_connection"),
        ..Default::default()
    };
    // Not when it was named on purpose (SQUEAL_CONFIG / SQUEAL_SETTINGS).
    if std::env::var_os("SQUEAL_CONFIG").is_none() && std::env::var_os("SQUEAL_SETTINGS").is_none()
    {
        s.warnings.extend(legacy_warning(&path));
    }
    s.look = look::parse(root, &mut s.warnings);
    if let Some(ui) = get(root, "ui") {
        s.cmdline = match get_str(as_map(ui), "cmdline").as_deref() {
            Some("bottom") => Some(CmdlinePos::Bottom),
            Some("center") => Some(CmdlinePos::Center),
            Some(other) => {
                s.warnings.push(format!(
                    "ui.cmdline: expected 'center' or 'bottom', got '{other}'"
                ));
                None
            }
            None => None,
        };
        s.window_picker = match get_str(as_map(ui), "window_picker").as_deref() {
            Some("fuzzy") | None => WindowPicker::Fuzzy,
            Some("labels") => WindowPicker::Labels,
            Some(other) => {
                s.warnings.push(format!(
                    "ui.window_picker: expected 'fuzzy' or 'labels', got '{other}'"
                ));
                WindowPicker::Fuzzy
            }
        };
        s.accent = get_str(as_map(ui), "accent").filter(|a| !a.trim().is_empty());
        s.hide_tabs = match get(as_map(ui), "tabs") {
            None | Some(Value::Nil) => false,
            Some(Value::Boolean(b)) => !b,
            Some(other) => {
                s.warnings
                    .push(format!("ui.tabs: expected true or false, got {other}"));
                false
            }
        };
        s.titlebar_solid = match get_str(as_map(ui), "titlebar").as_deref() {
            Some("solid") => true,
            Some("tint") | None => false,
            Some(other) => {
                s.warnings.push(format!(
                    "ui.titlebar: expected 'tint' or 'solid', got '{other}'"
                ));
                false
            }
        };
    }
    if let Some(f) = get(root, "font") {
        match parse_font(f) {
            Ok(f) => s.font = Some(f),
            Err(e) => s.warnings.push(e),
        }
    }
    if let Some(sc) = get(root, "scratch") {
        s.scratch_autosave = get(as_map(sc), "autosave")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        match get(as_map(sc), "dir") {
            None => {}
            Some(v) => match v.as_str().filter(|d| !d.trim().is_empty()) {
                Some(d) => s.scratch_dir = Some(PathBuf::from(expand(d.trim()))),
                None => s
                    .warnings
                    .push(format!("scratch.dir: expected a path, got {v}")),
            },
        }
    }
    if let Some(v) = get(root, "max_rows") {
        match v.as_u64() {
            Some(n) => s.max_rows = Some(n as usize),
            None => s
                .warnings
                .push(format!("max_rows: expected a whole number, got {v}")),
        }
    }
    if let Some(keys) = get(root, "keys") {
        for (k, v) in as_map(keys) {
            match (k.as_str(), v.as_str()) {
                (Some(from), Some(to)) if !from.is_empty() && !to.is_empty() => {
                    s.keys.push((norm_key(from), norm_key(to)))
                }
                _ => s
                    .warnings
                    .push(format!("keys: expected ['<key>'] = '<key>', got {k} = {v}")),
            }
        }
        s.keys.sort();
    }
    if let Some(v) = get(root, "mcp") {
        mcp::parse_top(v, &mut s.mcp, &mut s.warnings);
    }
    if let Some(conns) = get(root, "connections") {
        walk(
            as_map(conns),
            &mut Vec::new(),
            &mut s.connections,
            &mut s.vars,
            &mut s.mcp.access,
            &mut s.warnings,
            "",
        );
    }
    if let Some(e) = get_str(m, "connections_error") {
        s.warnings.push(format!("connections.lua: {e}"));
        s.connections_broken = true;
    }
    let mut squeal = Vec::new();
    let mut squeal_vars = vars::ConnVars::new();
    walk(
        squeal_conns.map(as_map).unwrap_or(&[]),
        &mut Vec::new(),
        &mut squeal,
        &mut squeal_vars,
        // Only config.lua says what's exposed (the form rewrites connections.lua).
        &mut Default::default(),
        &mut s.warnings,
        "connections.lua: ",
    );
    if squeal_vars.values().any(|v| !v.is_empty()) {
        // The connection form rewrites that file whole: they'd be lost.
        s.warnings.push(
            "connections.lua: vars there aren't used; put them in config.lua's connections".into(),
        );
    }
    for c in squeal {
        if s.connection(&c.name).is_some() {
            s.warnings.push(format!(
                "'{}' is in both config.lua and connections.lua; using config.lua",
                c.name
            ));
            continue;
        }
        s.connections.push(Connection {
            source: Source::Squeal,
            ..c
        });
    }
    s.connections.sort_by(|a, b| a.name.cmp(&b.name));
    if let Some(d) = &s.default_connection {
        if s.connection(d).is_none() {
            s.warnings
                .push(format!("default_connection '{d}' is not defined"));
        }
    }
    Loaded::Ok(s)
}

#[cfg(test)]
mod tests;
