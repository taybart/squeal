-- Watches $SQUEAL_DIR/scripts and its folders, so saved queries added,
-- renamed or deleted anywhere (Finder, a shell, another editor, oil.nvim)
-- show up in the saved pane. Tells the app `scripts_changed`, at most every
-- 150ms. libuv watches subfolders on macOS and Windows; on Linux only the
-- top folder.

local M = {}
local uv = vim.uv or vim.loop

function M.watch(dir)
  M.dir = dir
  if M.handle and not M.handle:is_closing() then M.handle:close() end
  M.handle = nil
  M.timer = M.timer or uv.new_timer()
  vim.fn.mkdir(dir, 'p')
  local h = uv.new_fs_event()
  local ok = h and h:start(dir, { recursive = true }, function(err)
    if err then return end
    M.timer:stop()
    M.timer:start(150, 0, vim.schedule_wrap(function()
      require('squeal').notify({ sub = 'scripts_changed' })
    end))
  end)
  if ok then
    M.handle = h
  elseif h then
    h:close()
  end
end

-- A saved query's file moved from `old` to `new`: buffers showing it follow
-- (they're unmodified: renaming asks first otherwise).
function M.renamed(old, new)
  for _, b in ipairs(vim.api.nvim_list_bufs()) do
    local name = vim.api.nvim_buf_get_name(b)
    if name ~= '' and vim.fn.resolve(name) == vim.fn.resolve(old) then
      vim.api.nvim_buf_call(b, function()
        vim.cmd('keepalt file ' .. vim.fn.fnameescape(new))
        vim.cmd('silent! edit!')
      end)
    end
  end
end

-- Is `path` open with unsaved changes?
function M.modified(path)
  for _, b in ipairs(vim.api.nvim_list_bufs()) do
    local name = vim.api.nvim_buf_get_name(b)
    if name ~= '' and vim.fn.resolve(name) == vim.fn.resolve(path) and vim.bo[b].modified then
      return true
    end
  end
  return false
end

return M
