-- A field: a real buffer in an external window, which squeal draws over the
-- field itself (ext_multigrid). Inside it's plain nvim with your config:
-- insert mode, `jk`, motions, undo. One line over a grid cell or a form
-- field; over a value in the row inspector it can hold several, wraps, and
-- grows and shrinks with what's in it.
--
-- Leaving it hands the value to squeal as `{ sub = 'field', args = { id, action } }`:
--   <Esc> (normal mode)  done, 'esc'      <CR>         done, next row
--   <Tab> / <S-Tab>      done, next/prev  <Up>/<Down>  done, move
--   <D-s>                done, then save  <C-c>, :q    cancel
-- In the inspector <CR> in insert mode is a new line, and in normal mode
-- goes to the next field; <Up>/<Down> move through the lines, then to the
-- field above or below.
-- (squeal also commits with 'test' / 'save' for ⌘t / ⌘↵ in a form.)
-- 'esc' stays on the row like 'stay' (a click elsewhere, leaving the window)
-- except in the variables and save forms, where it closes the form: Esc
-- twice is out.
-- While it's open each edit is sent too, as `{ sub = 'field_change', args = { id } }`.

local M = {}

-- { id, win, buf, multiline } of the open field.
local cur

local function finish(action, keep)
  local f = cur
  if not f then return end
  cur = nil
  local lines = vim.api.nvim_buf_is_valid(f.buf) and vim.api.nvim_buf_get_lines(f.buf, 0, -1, false) or {}
  if keep and not f.multiline and #lines > 1 then
    vim.notify('squeal: a cell holds one line here; kept the first (E edits multi-line values)', vim.log.levels.WARN)
  end
  if keep and not f.multiline then lines = { lines[1] or '' } end
  vim.cmd('stopinsert')
  if vim.api.nvim_win_is_valid(f.win) then pcall(vim.api.nvim_win_close, f.win, true) end
  require('squeal').notify({ sub = 'field', args = { f.id, action }, lines = keep and lines or {} })
end

-- Keep the value; `action` says where to go next.
function M.commit(action) finish(action or 'stay', true) end

function M.cancel() finish('cancel', false) end

function M.is_open() return cur ~= nil end

-- Screen lines `lines` take wrapped at `width` (each with a cell for the cursor).
local function height_for(lines, width)
  local n = 0
  for _, l in ipairs(lines) do
    n = n + math.max(1, math.ceil((vim.fn.strdisplaywidth(l) + 1) / math.max(width, 1)))
  end
  return math.max(n, 1)
end

-- `start`: 'i' (cursor at the start), 'a' (at the end) or 'n' (normal mode).
-- `max_height` > 1 (a value in the row inspector): it may hold several
-- lines, wraps, and the window grows (up to that) or shrinks with them.
function M.open(id, text, width, start, max_height)
  if cur then M.commit('stay') end
  max_height = math.max(max_height or 1, 1)
  local multiline = max_height > 1
  local buf = vim.api.nvim_create_buf(false, true)
  vim.bo[buf].bufhidden = 'wipe'
  -- Completion menus would open in the editor, away from the field.
  vim.b[buf].completion = false
  local lines = multiline and vim.split(text, '\n', { plain = true }) or { text }
  vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines)
  local looks_json = text:match('^%s*[%[{]') and pcall(vim.json.decode, text)
  if multiline and looks_json then vim.bo[buf].filetype = 'json' end
  -- border = 'none': a one-row window has no room for 'winborder'.
  local cfg = {
    width = math.max(width, 1),
    height = math.min(height_for(lines, width), max_height),
    style = 'minimal',
    border = 'none',
    external = true,
  }
  local ok, win = pcall(vim.api.nvim_open_win, buf, true, cfg)
  if not ok then
    -- No multigrid UI (SQUEAL_MULTIGRID=0): a plain float in the editor.
    cfg.external, cfg.relative, cfg.row, cfg.col, cfg.border = nil, 'editor', 1, 2, 'rounded'
    win = vim.api.nvim_open_win(buf, true, cfg)
  end
  vim.wo[win].wrap = multiline
  vim.wo[win].linebreak = false
  -- Taller than the window, a long wrapped line scrolls by screen line.
  vim.wo[win].smoothscroll = multiline
  vim.wo[win].winbar = ''
  -- Same colors as the box squeal draws under it, not the float colors.
  vim.wo[win].winhighlight = 'NormalFloat:Normal,FloatBorder:Normal'
  vim.wo[win].sidescrolloff = 0
  local f = { id = id, win = win, buf = buf, multiline = multiline }
  cur = f
  -- Which window is this field's, so squeal never draws another one over it.
  require('squeal').notify({ sub = 'field_open', args = { id, tostring(win) } })
  -- Each edit, as `field_change` (the field stays open), so squeal can
  -- follow along: the run form's SQL preview fills in as you type.
  vim.api.nvim_create_autocmd({ 'TextChanged', 'TextChangedI', 'TextChangedP' }, {
    buffer = buf,
    callback = function()
      if cur ~= f then return true end
      require('squeal').notify({ sub = 'field_change', args = { id }, lines = vim.api.nvim_buf_get_lines(buf, 0, -1, false) })
    end,
  })

  local function map(modes, lhs, fn)
    vim.keymap.set(modes, lhs, fn, { buffer = buf, nowait = true, desc = 'squeal field' })
  end
  local function commit(action) return function() M.commit(action) end end
  map('n', '<Esc>', commit('esc'))
  map({ 'n', 'i' }, '<Tab>', commit('right'))
  map({ 'n', 'i' }, '<S-Tab>', commit('left'))
  map({ 'n', 'i' }, '<D-s>', commit('save'))
  map({ 'n', 'i' }, '<C-c>', M.cancel)
  if multiline then
    -- The inspector lists fields top to bottom: <CR> (normal mode) goes to
    -- the next one; in insert mode it's a new line. <Up>/<Down> move through
    -- the (wrapped) lines, then to the field above or below.
    map('n', '<CR>', commit('right'))
    map({ 'n', 'i' }, '<Up>', function()
      if vim.fn.winline() > 1 then vim.cmd('normal! gk') else M.commit('left') end
    end)
    map({ 'n', 'i' }, '<Down>', function()
      if vim.fn.winline() < vim.api.nvim_win_get_height(0) then vim.cmd('normal! gj') else M.commit('right') end
    end)
    -- Grow or shrink with the text (a paste, `:Expand`, `o`, undo…).
    vim.api.nvim_create_autocmd({ 'TextChanged', 'TextChangedI', 'TextChangedP' }, {
      buffer = buf,
      callback = function()
        if not vim.api.nvim_win_is_valid(win) then return true end
        local h = math.min(height_for(vim.api.nvim_buf_get_lines(buf, 0, -1, false), width), max_height)
        if vim.api.nvim_win_get_height(win) ~= h then vim.api.nvim_win_set_height(win, h) end
      end,
    })
  else
    map({ 'n', 'i' }, '<CR>', commit('down'))
    map({ 'n', 'i' }, '<Up>', commit('up'))
    map({ 'n', 'i' }, '<Down>', commit('down'))
  end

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
    if multiline then vim.api.nvim_win_set_cursor(win, { #lines, 0 }) end
    vim.cmd('startinsert!')
  end
end

return M
