-- Adjustments to other plugins so they fit squeal's UI, applied only inside
-- squeal (plain nvim with the same config is untouched). Each one runs when
-- its plugin is loaded: now, or later if a plugin manager loads it lazily.

local M = {}

--- name → { loaded = fun(): boolean, apply = fun() }
local fixes = {
  ['blink.cmp'] = require('squeal.compat.blink'),
}

M.applied = {}

local function run(name)
  if M.applied[name] then return end
  local ok, err = pcall(fixes[name].apply)
  if ok then
    M.applied[name] = true
  else
    vim.notify('squeal: adjusting ' .. name .. ' failed: ' .. tostring(err), vim.log.levels.WARN)
  end
end

function M.apply()
  for name, fix in pairs(fixes) do
    if fix.loaded() then run(name) end
  end
  -- lazy.nvim announces each plugin it loads.
  vim.api.nvim_create_autocmd('User', {
    group = vim.api.nvim_create_augroup('squeal_compat', { clear = true }),
    pattern = 'LazyLoad',
    callback = function(ev)
      if fixes[ev.data] then run(ev.data) end
    end,
  })
end

return M
