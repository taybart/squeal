-- Tabs: squeal's tab bar shows nvim's listed buffers (help, quickfix and
-- terminal buffers aside), so `:e`, `:bd` and buffer plugins all work on it.
-- This side keeps the app's copy current (a `tabs` notify with the list as
-- JSON) and does the switching and closing; the app paints the bar and
-- keeps a results grid per tab.
--
-- A table tab (from an older session; the explorer now runs a table's
-- select straight into the grid) is an unwritten buffer holding its
-- `select` under a `-- squeal: <connection>` header.

local M = {}

local skip = { help = true, quickfix = true, terminal = true, prompt = true }

local function is_tab(b)
  return b and vim.api.nvim_buf_is_valid(b) and vim.bo[b].buflisted and not skip[vim.bo[b].buftype]
end

--- The listed buffers, in buffer number order: the order :bnext and
--- :bprevious walk them, so the bar always agrees with them (tabs can't be
--- dragged into another order: nvim can't renumber buffers).
function M.list()
  return vim.tbl_filter(is_tab, vim.api.nvim_list_bufs())
end

--- The tab buffer: the last tab entered in a normal (not floating) window.
--- Entering a float (a cell's `E` buffer, a picker) doesn't change it.
M.current = nil

local function normal_win(w)
  return vim.api.nvim_win_get_config(w or 0).relative == ''
end

--- The tab that commands from the current buffer belong to: the buffer
--- itself if it's a tab, else the current tab (e.g. from a float).
function M.owner()
  local b = vim.api.nvim_get_current_buf()
  if is_tab(b) then return b end
  return is_tab(M.current) and M.current or nil
end

local function label(b)
  local t = vim.b[b].squeal_table
  if t then return t end
  return vim.fn.fnamemodify(vim.api.nvim_buf_get_name(b), ':t')
end

local function text(b)
  return table.concat(vim.api.nvim_buf_get_lines(b, 0, -1, false), '\n')
end

--- Unsaved changes. nvim never marks an unwritten (`nofile`) buffer
--- modified, so a table tab or temp pad compares against the text it
--- opened with (`b:squeal_text`).
function M.modified(b)
  if vim.bo[b].modified then return true end
  local orig = vim.b[b].squeal_text
  return orig ~= nil and vim.api.nvim_buf_is_loaded(b) and text(b) ~= orig
end

--- Remember `b`'s text as unchanged (see `modified`).
function M.mark_clean(b)
  vim.b[b].squeal_text = text(b)
end

local queued, last = false, nil

--- Tell the app about the tabs (soon, once per burst of events; only when
--- something it shows changed).
function M.send()
  if queued then return end
  queued = true
  vim.schedule(function()
    queued = false
    if not is_tab(M.current) then
      local b = vim.api.nvim_get_current_buf()
      M.current = (is_tab(b) and normal_win()) and b or nil
    end
    local tabs = {}
    for _, b in ipairs(M.list()) do
      table.insert(tabs, {
        buf = b,
        name = label(b),
        conn = require('squeal.scratch').connection(b),
        modified = M.modified(b),
        table = vim.b[b].squeal_table ~= nil,
        -- For the session (squeal/session.rs): files reopen, tables keep their text.
        path = (vim.bo[b].buftype == '' and vim.api.nvim_buf_get_name(b) ~= '') and vim.api.nvim_buf_get_name(b) or nil,
        text = (vim.b[b].squeal_table and vim.api.nvim_buf_is_loaded(b)) and text(b) or nil,
      })
    end
    local payload = vim.json.encode({ current = M.current, tabs = tabs })
    if payload ~= last and require('squeal').notify({ sub = 'tabs', args = { payload } }) then last = payload end
  end)
end

-- A window to show a tab in: the current one unless it's a float.
local function target_win()
  if normal_win() then return 0 end
  for _, w in ipairs(vim.api.nvim_tabpage_list_wins(0)) do
    if normal_win(w) then return w end
  end
  return 0
end

--- Show tab `b`: its window if one shows it already, else in this one.
function M.switch(b)
  if not is_tab(b) then return end
  local shown = vim.fn.bufwinid(b)
  if shown ~= -1 and normal_win(shown) then return vim.api.nvim_set_current_win(shown) end
  local w = target_win()
  if w ~= 0 then vim.api.nvim_set_current_win(w) end
  vim.api.nvim_set_current_buf(b)
end

--- Open file `path` as a tab, in a normal window (not a float).
function M.open_file(path)
  local w = target_win()
  if w ~= 0 then vim.api.nvim_set_current_win(w) end
  vim.cmd.edit(vim.fn.fnameescape(path))
end

local function index_of(list, b)
  for i, x in ipairs(list) do
    if x == b then return i end
  end
end

--- The n-th tab (⌘1…⌘8); n = -1 is the last one (⌘9).
function M.go(n)
  local l = M.list()
  M.switch(n == -1 and l[#l] or l[n])
end

--- The next (d = 1) or previous (d = -1) tab, wrapping around.
function M.cycle(d)
  local l = M.list()
  if #l == 0 then return end
  local i = index_of(l, M.current) or index_of(l, vim.api.nvim_get_current_buf()) or 1
  M.switch(l[(i - 1 + d) % #l + 1])
end

--- Close tab `b` (the current one by default), asking first about unsaved
--- changes. The windows showing it stay open, on the next tab.
-- Nothing left to close: the window goes. Quitting nvim closes squeal's
-- window (squeal itself, when it's the last); anything unsaved asks first.
local function close_window()
  vim.schedule(function() pcall(vim.cmd, 'confirm qall') end)
end

-- Close tab `b`, asking about unsaved text. ⌘W (no `b`: the current tab)
-- on the last tab, or with none open, closes the window too; a middle click
-- on the last tab leaves an empty one.
function M.close(b)
  local key = b == nil
  b = b or M.current
  if not is_tab(b) then
    if key and #M.list() == 0 then close_window() end
    return
  end
  local name = label(b) ~= '' and label(b) or '[No Name]'
  if M.modified(b) then
    local file = vim.bo[b].buftype == '' and vim.api.nvim_buf_get_name(b) ~= ''
    if file then
      local c = vim.fn.confirm(('Save changes to "%s"?'):format(name), "&Save\n&Don't save\n&Cancel", 3, 'Question')
      if c == 1 then
        local ok, err = pcall(vim.api.nvim_buf_call, b, function() vim.cmd('write') end)
        if not ok then return vim.notify(tostring(err), vim.log.levels.ERROR) end
      elseif c ~= 2 then
        return
      end
    elseif vim.fn.confirm(('Close "%s"? Its text will be lost.'):format(name), '&Discard\n&Cancel', 2, 'Question') ~= 1 then
      return
    end
  end
  local l = M.list()
  local i = index_of(l, b)
  local next = l[i + 1] or l[i - 1]
  if key and not next then
    -- The last tab: it goes (as answered above, so it isn't reopened next
    -- launch), then the window.
    pcall(vim.cmd, (vim.bo[b].buftype ~= '' and 'bwipeout! ' or 'bdelete! ') .. b)
    close_window()
    return
  end
  for _, w in ipairs(vim.fn.win_findbuf(b)) do
    if normal_win(w) then
      if next then
        vim.api.nvim_win_set_buf(w, next)
      else
        vim.api.nvim_win_call(w, function() vim.cmd('enew') end)
      end
    end
  end
  -- Unwritten buffers (tables, temp pads) go for good; files just unlist.
  pcall(vim.cmd, (vim.bo[b].buftype ~= '' and 'bwipeout! ' or 'bdelete! ') .. b)
end

-- A table tab's buffer: unwritten, holding `lines` (its select under a
-- `-- squeal: <conn>` header).
local function table_buf(conn, label, lines)
  local b = vim.api.nvim_create_buf(true, false)
  pcall(vim.api.nvim_buf_set_name, b, 'squeal://' .. conn .. '/' .. label)
  vim.bo[b].buftype = 'nofile'
  vim.bo[b].bufhidden = 'hide'
  vim.bo[b].swapfile = false
  vim.b[b].squeal_table = label
  vim.b[b].squeal_table_conn = conn
  vim.api.nvim_buf_set_lines(b, 0, -1, false, lines)
  vim.bo[b].filetype = 'sql'
  M.mark_clean(b)
  return b
end

--- A new tab on `conn` holding `text` under its `-- squeal:` header: an
--- MCP write you chose to look at instead of running (src/mcp/approvals.rs).
--- Unwritten, and not a table tab, so nothing runs until you run it; it
--- goes when closed, like a temp pad.
function M.open_text(conn, label, text)
  local b = vim.api.nvim_create_buf(true, false)
  pcall(vim.api.nvim_buf_set_name, b, 'squeal://' .. conn .. '/' .. label)
  vim.bo[b].buftype = 'nofile'
  vim.bo[b].bufhidden = 'hide'
  vim.bo[b].swapfile = false
  local lines = { '-- squeal: ' .. conn }
  vim.list_extend(lines, vim.split(text, '\n', { plain = true }))
  vim.api.nvim_buf_set_lines(b, 0, -1, false, lines)
  vim.bo[b].filetype = 'sql'
  M.switch(b)
end

-- Run a table tab's select, from its second line (under the header).
local function run_table(b)
  if vim.api.nvim_get_current_buf() ~= b then return end
  vim.api.nvim_win_set_cursor(0, { math.min(2, vim.api.nvim_buf_line_count(b)), 0 })
  vim.cmd('Squeal run')
end

--- Reopen the last session's tabs (squeal/session.rs): `list` holds
--- `{ file = path }` and `{ table = label, conn = …, text = … }`; `current`
--- (1-based) is shown. Table tabs run their select when first entered, so
--- nothing connects until its tab is looked at.
function M.restore(list, current)
  local start = vim.api.nvim_get_current_buf()
  local show
  for i, t in ipairs(list) do
    local b
    if t.file then
      if vim.fn.filereadable(t.file) == 1 then
        b = vim.fn.bufadd(t.file)
        vim.bo[b].buflisted = true
      end
    elseif t.table and t.conn then
      b = table_buf(t.conn, t.table, vim.split(t.text or '', '\n', { plain = true }))
      vim.b[b].squeal_run_on_enter = true
    end
    if b and (i == current or not show) then show = b end
  end
  if not show then return end
  M.switch(show)
  -- nvim's empty startup buffer isn't worth a tab.
  if start ~= show and vim.api.nvim_buf_is_valid(start) and vim.api.nvim_buf_get_name(start) == ''
    and not vim.bo[start].modified and vim.api.nvim_buf_line_count(start) == 1
    and vim.api.nvim_buf_get_lines(start, 0, 1, false)[1] == '' then
    pcall(vim.cmd, 'bwipeout ' .. start)
  end
end

--- Keep the app's tab list current. Called once at startup.
function M.watch()
  local group = vim.api.nvim_create_augroup('squeal_tabs', { clear = true })
  vim.api.nvim_create_autocmd('BufEnter', {
    group = group,
    callback = function(ev)
      if is_tab(ev.buf) and normal_win() then
        M.current = ev.buf
        -- A table tab from the last session: its rows, now that it's looked at.
        if vim.b[ev.buf].squeal_run_on_enter then
          vim.b[ev.buf].squeal_run_on_enter = nil
          vim.schedule(function() run_table(ev.buf) end)
        end
      end
      M.send()
    end,
  })
  vim.api.nvim_create_autocmd({
    'BufAdd', 'BufDelete', 'BufWipeout', 'BufFilePost', 'BufModifiedSet', 'BufWritePost', 'InsertLeave', 'TextChanged',
    'TextChangedI',
  }, { group = group, callback = M.send })
  vim.api.nvim_create_autocmd('OptionSet', { group = group, pattern = { 'buflisted', 'buftype' }, callback = M.send })
  M.send()
end

return M
