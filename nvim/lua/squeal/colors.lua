-- Colors squeal's native UI needs that nvim doesn't report to GUIs (only
-- builtin UI groups arrive as `hl_group_set`): diagnostics for badges,
-- Comment for muted text, NormalFloat/FloatBorder for the form. Sent as
-- `squeal_hl` now and on every :colorscheme.

local M = {}

M.groups = {
  'DiagnosticError', 'DiagnosticWarn', 'DiagnosticOk', 'DiagnosticInfo', 'DiagnosticHint',
  'Comment', 'NormalFloat', 'FloatBorder', 'FloatTitle',
}

function M.send()
  local chan = require('squeal').chan()
  if not chan then return end
  local out = {}
  for _, name in ipairs(M.groups) do
    local ok, hl = pcall(vim.api.nvim_get_hl, 0, { name = name, link = false })
    if ok and hl then
      out[name] = { fg = hl.fg, bg = hl.bg, reverse = hl.reverse or false }
    end
  end
  vim.rpcnotify(chan, 'squeal_hl', out)
end

function M.setup()
  vim.api.nvim_create_autocmd('ColorScheme', {
    group = vim.api.nvim_create_augroup('squeal_colors', { clear = true }),
    callback = function() vim.schedule(M.send) end,
  })
  M.send()
end

return M
