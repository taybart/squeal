-- blink.cmp draws its own cmdline completion menu, pinned to the bottom of
-- the editor, while squeal shows nvim's completion (ext_popupmenu) natively
-- next to its cmdline popover. So inside squeal blink's cmdline completion
-- is off and its cmdline keys are removed, which hands <Tab> back to nvim's
-- wildmenu. Insert-mode completion is left alone, apart from adding
-- squeal's own source (squeal.complete_blink) to sql buffers.

local M = {}

function M.loaded()
  return package.loaded['blink.cmp'] ~= nil or package.loaded['blink.cmp.config'] ~= nil
end

function M.apply()
  -- blink reads this whenever it would show a menu.
  require('blink.cmp.config').cmdline.enabled = false
  -- Its cmdline mappings don't check that, so drop them.
  for _, m in ipairs(vim.api.nvim_get_keymap('c')) do
    if m.desc and vim.startswith(m.desc, 'blink.cmp') then pcall(vim.keymap.del, 'c', m.lhs) end
  end
  -- Tables and columns from the connection in sql buffers, next to whatever
  -- sources you have for sql (it adds to `per_filetype.sql`).
  local cmp = require('blink.cmp')
  local providers = require('blink.cmp.config').sources.providers
  if cmp.add_source_provider and not providers.squeal then
    cmp.add_source_provider('squeal', { name = 'squeal', module = 'squeal.complete_blink', score_offset = 5 })
    cmp.add_filetype_source('sql', 'squeal')
  end
end

return M
