//! settings.lua's `colorscheme`/`background` applied to squeal's nvim, and
//! again whenever macOS switches between light and dark (the view reports it).

use super::App;
use rmpv::Value;

impl App {
    /// The system appearance changed (or is first known).
    pub fn set_system_dark(&mut self, dark: bool) {
        if self.system_dark != dark {
            self.system_dark = dark;
            self.apply_look();
        }
    }

    /// Set `background` (when settings.lua asks) and then the colorscheme for
    /// it, each only when it differs. Setting `background` reloads the
    /// current scheme, which is how gruvbox and friends switch variant. An
    /// unknown scheme warns; removing the settings leaves things as they are.
    pub(super) fn apply_look(&self) {
        if !self.settings_loaded || self.settings.look.is_empty() {
            return;
        }
        let a = self.settings.look.resolve(self.system_dark);
        let opt = |s: Option<&str>| s.map_or(Value::Nil, Value::from);
        self.nvim.exec_lua(
            "local bg, name = ...
             if bg ~= vim.NIL and vim.o.background ~= bg then vim.o.background = bg end
             if name == vim.NIL or vim.g.colors_name == name then return end
             local ok, err = pcall(vim.cmd.colorscheme, name)
             if not ok then
               vim.notify('settings.lua: colorscheme ' .. name .. ': ' .. tostring(err):gsub('^.-E185: ', ''), vim.log.levels.WARN)
             end",
            vec![opt(a.background), opt(a.colorscheme)],
        );
    }
}
