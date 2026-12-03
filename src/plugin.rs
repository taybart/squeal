//! squeal's nvim plugin (`nvim/lua/squeal/` in the repo): the `:Squeal`
//! command, keymaps, the settings loader, the cell float, cmdline completion
//! as you type, sql completion from the connection's schema, and adjustments
//! to other plugins (`squeal.compat`). The files are built into the binary so
//! they always match it; at startup they're written to a cache dir that goes
//! on 'runtimepath' once nvim is up. (lazy.nvim resets 'runtimepath' while
//! starting, so adding it on the command line wouldn't survive.)

use crate::rpc::Nvim;
use rmpv::Value;
use std::path::{Path, PathBuf};

const FILES: &[(&str, &str)] = &[
    (
        "lua/squeal/init.lua",
        include_str!("../nvim/lua/squeal/init.lua"),
    ),
    (
        "lua/squeal/settings.lua",
        include_str!("../nvim/lua/squeal/settings.lua"),
    ),
    (
        "lua/squeal/colors.lua",
        include_str!("../nvim/lua/squeal/colors.lua"),
    ),
    (
        "lua/squeal/scratch.lua",
        include_str!("../nvim/lua/squeal/scratch.lua"),
    ),
    (
        "lua/squeal/tabs.lua",
        include_str!("../nvim/lua/squeal/tabs.lua"),
    ),
    (
        "lua/squeal/cell.lua",
        include_str!("../nvim/lua/squeal/cell.lua"),
    ),
    (
        "lua/squeal/field.lua",
        include_str!("../nvim/lua/squeal/field.lua"),
    ),
    (
        "lua/squeal/buffers.lua",
        include_str!("../nvim/lua/squeal/buffers.lua"),
    ),
    (
        "lua/squeal/scripts.lua",
        include_str!("../nvim/lua/squeal/scripts.lua"),
    ),
    (
        "lua/squeal/cmdline.lua",
        include_str!("../nvim/lua/squeal/cmdline.lua"),
    ),
    (
        "lua/squeal/complete.lua",
        include_str!("../nvim/lua/squeal/complete.lua"),
    ),
    (
        "lua/squeal/ask.lua",
        include_str!("../nvim/lua/squeal/ask.lua"),
    ),
    (
        "lua/squeal/complete_blink.lua",
        include_str!("../nvim/lua/squeal/complete_blink.lua"),
    ),
    (
        "lua/squeal/compat/init.lua",
        include_str!("../nvim/lua/squeal/compat/init.lua"),
    ),
    (
        "lua/squeal/compat/blink.lua",
        include_str!("../nvim/lua/squeal/compat/blink.lua"),
    ),
];

/// `$XDG_CACHE_HOME/squeal/nvim`, default ~/.cache/squeal/nvim (tests use a
/// temp dir).
pub fn dir() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join(format!("squeal-plugin-{}", std::process::id()));
    }
    let cache = std::env::var("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".cache")
        });
    cache.join("squeal").join("nvim")
}

/// Write the plugin under `dir`, skipping files that are already current.
/// Each write goes through a temp file and a rename, so an nvim reading the
/// files (another squeal, a test) never sees half of one.
pub fn install(dir: &Path) -> std::io::Result<()> {
    for (rel, text) in FILES {
        let p = dir.join(rel);
        if std::fs::read_to_string(&p).is_ok_and(|cur| cur == *text) {
            continue;
        }
        std::fs::create_dir_all(p.parent().expect("files are in a dir"))?;
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = p.with_extension(format!("tmp{}-{n}", std::process::id()));
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &p)?;
    }
    Ok(())
}

const LOAD: &str = r#"
local dir, subs = ...
vim.opt.rtp:prepend(dir)
for name in pairs(package.loaded) do
  if name == 'squeal' or name:find('^squeal%.') then package.loaded[name] = nil end
end
require('squeal').setup(subs)
"#;

/// Install the plugin, put it on 'runtimepath' and set it up with the
/// `:Squeal` subcommands.
pub fn load(nvim: &Nvim, subs: Value) {
    let dir = dir();
    if let Err(e) = install(&dir) {
        nvim.echo(
            &format!(
                "squeal: couldn't write its nvim plugin to {}: {e}",
                dir.display()
            ),
            "ErrorMsg",
        );
        return;
    }
    nvim.exec_lua(
        LOAD,
        vec![Value::from(dir.to_string_lossy().as_ref()), subs],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_writes_and_refreshes() {
        let dir = std::env::temp_dir().join(format!("squeal-plugin-test-{}", std::process::id()));
        install(&dir).unwrap();
        let init = dir.join("lua/squeal/init.lua");
        assert_eq!(std::fs::read_to_string(&init).unwrap(), FILES[0].1);
        // A stale copy (older squeal) is replaced.
        std::fs::write(&init, "-- old").unwrap();
        install(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(&init).unwrap(), FILES[0].1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
