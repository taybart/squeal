-- Cmdline completion as you type, fuzzy matched, using nvim's own
-- completion (squeal draws it natively next to its cmdline popover).
-- `wildtrigger()` (nvim 0.12) opens the menu on each change; 'wildmode'
-- `noselect` keeps what you typed until you pick an item with <Tab> or
-- <C-n>/<C-p>. Options the user's config already set are left alone.

local M = {}

local function default(name, value)
  if not vim.api.nvim_get_option_info2(name, {}).was_set then vim.o[name] = value end
end

function M.setup()
  if vim.fn.exists('*wildtrigger') == 0 then return end
  default('wildmode', 'noselect:lastused,full')
  default('wildoptions', 'pum,fuzzy')
  vim.api.nvim_create_autocmd('CmdlineChanged', {
    group = vim.api.nvim_create_augroup('squeal_cmdline', { clear = true }),
    pattern = { ':', '/', '?' },
    callback = function() vim.fn.wildtrigger() end,
  })
end

return M
