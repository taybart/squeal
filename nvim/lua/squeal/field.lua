-- A one-line field (a grid cell now, form fields later): a real buffer in an
-- external window, which squeal draws over the field itself (ext_multigrid).
-- Inside it's plain nvim with your config: insert mode, `jk`, motions, undo.
--
-- Leaving it hands the value to squeal as `{ sub = 'field', args = { id, action } }`:
--   <Esc> (normal mode)  done, stay       <CR>         done, next row
--   <Tab> / <S-Tab>      done, next/prev  <Up>/<Down>  done, move
--   <D-s>                done, then save  <C-c>, :q    cancel
-- (squeal also commits with 'test' / 'save' for ⌘t / ⌘↵ in a form.)

local M = {}

-- { id, win, buf } of the open field.
local cur

local function finish(action, keep)
  local f = cur
  if not f then return end
  cur = nil
  local lines = vim.api.nvim_buf_is_valid(f.buf) and vim.api.nvim_buf_get_lines(f.buf, 0, -1, false) or {}
  if keep and #lines > 1 then
    vim.notify('squeal: a cell holds one line here; kept the first (E edits multi-line values)', vim.log.levels.WARN)
  end
  vim.cmd('stopinsert')
  if vim.api.nvim_win_is_valid(f.win) then pcall(vim.api.nvim_win_close, f.win, true) end
  require('squeal').notify({ sub = 'field', args = { f.id, action }, lines = keep and { lines[1] or '' } or {} })
end

-- Keep the value; `action` says where to go next.
function M.commit(action) finish(action or 'stay', true) end

function M.cancel() finish('cancel', false) end

function M.is_open() return cur ~= nil end

-- `start`: 'i' (cursor at the start), 'a' (at the end) or 'n' (normal mode).
function M.open(id, text, width, start)
  if cur then M.commit('stay') end
  local buf = vim.api.nvim_create_buf(false, true)
  vim.bo[buf].bufhidden = 'wipe'
  -- Completion menus would open in the editor, away from the field.
  vim.b[buf].completion = false
  vim.api.nvim_buf_set_lines(buf, 0, -1, false, { text })
  -- border = 'none': a one-row window has no room for 'winborder'.
  local cfg = { width = math.max(width, 1), height = 1, style = 'minimal', border = 'none', external = true }
  local ok, win = pcall(vim.api.nvim_open_win, buf, true, cfg)
  if not ok then
    -- No multigrid UI (SQUEAL_MULTIGRID=0): a plain float in the editor.
    cfg.external, cfg.relative, cfg.row, cfg.col, cfg.border = nil, 'editor', 1, 2, 'rounded'
    win = vim.api.nvim_open_win(buf, true, cfg)
  end
  vim.wo[win].wrap = false
  vim.wo[win].winbar = ''
  -- Same colors as the box squeal draws under it, not the float colors.
  vim.wo[win].winhighlight = 'NormalFloat:Normal,FloatBorder:Normal'
  vim.wo[win].sidescrolloff = 0
  local f = { id = id, win = win, buf = buf }
  cur = f
  -- Which window is this field's, so squeal never draws another one over it.
  require('squeal').notify({ sub = 'field_open', args = { id, tostring(win) } })

  local function map(modes, lhs, fn)
    vim.keymap.set(modes, lhs, fn, { buffer = buf, nowait = true, desc = 'squeal field' })
  end
  local function commit(action) return function() M.commit(action) end end
  map('n', '<Esc>', commit('stay'))
  map({ 'n', 'i' }, '<CR>', commit('down'))
  map({ 'n', 'i' }, '<Tab>', commit('right'))
  map({ 'n', 'i' }, '<S-Tab>', commit('left'))
  map({ 'n', 'i' }, '<Up>', commit('up'))
  map({ 'n', 'i' }, '<Down>', commit('down'))
  map({ 'n', 'i' }, '<D-s>', commit('save'))
  map({ 'n', 'i' }, '<C-c>', M.cancel)

  -- Closed some other way (`:q`): cancel. Left for another window: keep it.
  vim.api.nvim_create_autocmd('WinClosed', {
    pattern = tostring(win),
    once = true,
    callback = function() vim.schedule(function() if cur == f then M.cancel() end end) end,
  })
  vim.api.nvim_create_autocmd('WinLeave', {
    buffer = buf,
    once = true,
    callback = function() vim.schedule(function() if cur == f then M.commit('stay') end end) end,
  })

  if start == 'i' then
    vim.api.nvim_win_set_cursor(win, { 1, 0 })
    vim.cmd('startinsert')
  elseif start == 'a' then
    vim.cmd('startinsert!')
  end
end

return M
