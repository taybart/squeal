-- Scratch pads: one .sql file per connection in squeal's scratch dir, whose
-- first line `-- squeal: <name>` says what it runs against (any file can
-- use that header). Autosave is opt-in: `scratch = { autosave = true }`.

local M = { dir = nil, autosave = false }

--- The connection a buffer's first line names (`-- squeal: pg dev`), if any.
function M.connection(buf)
  local first = vim.api.nvim_buf_get_lines(buf or 0, 0, 1, false)[1] or ''
  local name = first:match('^%s*%-%-%s*squeal:%s*(.-)%s*$')
  if name and name ~= '' then return name end
end

local function in_dir(path)
  return M.dir and path ~= '' and vim.startswith(vim.fn.resolve(path), vim.fn.resolve(M.dir) .. '/')
end

--- Open `path`. With `only_if_free`, only when the current buffer is an
--- empty unnamed one or another scratch pad (never over a file you opened).
--- With `temp_conn` (a `:Squeal connect <uri>` connection), the pad is a
--- buffer that's never written (`buftype=nofile`), kept for the session.
function M.open(path, only_if_free, temp_conn)
  if only_if_free then
    local cur = vim.api.nvim_buf_get_name(0)
    local empty = cur == '' and not vim.bo.modified and vim.api.nvim_buf_line_count(0) <= 1
      and (vim.api.nvim_buf_get_lines(0, 0, 1, false)[1] or '') == ''
    if not (empty or in_dir(cur)) then return end
  end
  if not temp_conn then return vim.cmd.edit(vim.fn.fnameescape(path)) end
  local buf = -1
  for _, b in ipairs(vim.api.nvim_list_bufs()) do
    if vim.api.nvim_buf_get_name(b) == path then buf = b end
  end
  if buf == -1 then
    buf = vim.api.nvim_create_buf(true, false)
    vim.api.nvim_buf_set_name(buf, path)
    vim.bo[buf].buftype = 'nofile'
    vim.bo[buf].bufhidden = 'hide'
    vim.bo[buf].swapfile = false
    vim.bo[buf].filetype = 'sql'
    vim.api.nvim_buf_set_lines(buf, 0, -1, false, { '-- squeal: ' .. temp_conn, '' })
    require('squeal.tabs').mark_clean(buf)
  end
  vim.api.nvim_set_current_buf(buf)
end

-- Entering a buffer with a header makes its connection active, so the
-- explorer, status bar and title show what running in it will use. It waits
-- `M.settle` ms so flipping through buffers doesn't switch on each one.
-- The name is kept in `b:squeal_connection` (for statuslines, a tab bar).
M.settle = 150
local entered = 0

local function on_enter(ev)
  entered = entered + 1
  local mine = entered
  vim.defer_fn(function()
    if mine ~= entered or not vim.api.nvim_buf_is_valid(ev.buf) or vim.api.nvim_get_current_buf() ~= ev.buf then return end
    local name = M.connection(ev.buf)
    vim.b[ev.buf].squeal_connection = name
    if name then require('squeal').notify({ sub = 'buffer', args = { name } }) end
  end, M.settle)
end

--- Follow the current buffer's header (see above). Called once at startup.
function M.watch()
  vim.api.nvim_create_autocmd({ 'BufEnter', 'BufWritePost' }, {
    group = vim.api.nvim_create_augroup('squeal_follow', { clear = true }),
    callback = on_enter,
  })
end

--- `opts`: { dir = path, autosave = bool }.
function M.setup(opts)
  M.dir, M.autosave = opts.dir, opts.autosave
  local group = vim.api.nvim_create_augroup('squeal_scratch', { clear = true })
  if not M.autosave then return end
  vim.api.nvim_create_autocmd({ 'BufLeave', 'FocusLost', 'VimLeavePre' }, {
    group = group,
    callback = function(ev)
      local buf = ev.buf
      if in_dir(vim.api.nvim_buf_get_name(buf)) and vim.bo[buf].modified then
        vim.api.nvim_buf_call(buf, function() vim.cmd('silent! update') end)
      end
    end,
  })
end

return M
