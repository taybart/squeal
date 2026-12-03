-- squeal's side of nvim. The app ships these files inside its binary, writes
-- them to a cache dir at startup, puts that on 'runtimepath' and calls
-- `setup` (see src/plugin.rs). Edit them in the repo's nvim/ dir, not the
-- cache: the cache is rewritten on every launch.
--
-- `_G.squeal` is this module, so config.lua can say `squeal.op(...)`.

local M = _G.squeal or {}
_G.squeal = M
M.complete = M.complete or {}

--- The app's RPC channel (the attached UI), or nil before it's listed.
function M.chan()
  for _, ui in ipairs(vim.api.nvim_list_uis()) do
    if ui.chan and ui.chan > 0 then return ui.chan end
  end
end

--- Tell the app something (`squeal_cmd`); false if it isn't attached yet.
function M.notify(payload)
  local chan = M.chan()
  if not chan then return false end
  vim.rpcnotify(chan, 'squeal_cmd', payload)
  return true
end

--- Ask a yes/no question about `msg`, vim style: `question [y/N]`, one key.
--- Only `y` says yes; anything else (Esc, <C-c>, Enter) is no. Shown as a
--- `confirm` message, so the app centers it and sends keys to nvim.
function M.ask(msg, question)
  vim.api.nvim_echo({ { msg }, { '\n\n' .. question .. ' [y/N] ', 'Question' } }, false, { kind = 'confirm' })
  local ok, ch = pcall(vim.fn.getcharstr)
  vim.cmd.echo([['']]) -- an `empty` message clears it
  return ok and (ch == 'y' or ch == 'Y')
end

--- 1Password: a marker the app resolves with `op read` on first connect.
--- `account` (optional): which signed-in account to read from (`op --account`).
function M.op(ref, account) return { __op = ref, account = account } end

--- macOS Keychain: a generic password by service name, read on first connect.
function M.keychain(service) return { __keychain = service } end

local function find(name)
  for _, s in ipairs(M.subs or {}) do
    if s.name == name then return s end
  end
end

local function command(o)
  local sub = o.fargs[1] or ''
  local p = { sub = sub, args = vim.list_slice(o.fargs, 2), file = vim.api.nvim_buf_get_name(0) }
  local def = find(sub)
  if def and def.buffer then
    p.lines = vim.api.nvim_buf_get_lines(0, 0, -1, false)
    local c = vim.api.nvim_win_get_cursor(0)
    p.cursor = { c[1] - 1, c[2] }
    if o.range > 0 then p.range = { o.line1, o.line2 } end
    -- `-- squeal: <name>` on the first line runs against that connection.
    p.conn = require('squeal.scratch').connection(0)
    -- Its results go to this buffer's tab (squeal/tabs.lua).
    p.buf = require('squeal.tabs').owner()
  end
  if not M.notify(p) then vim.notify('squeal: no UI channel', vim.log.levels.ERROR) end
end

local function complete(lead, line, pos)
  local words = vim.split(line:sub(1, pos), '%s+')
  local items = {}
  if #words <= 2 then
    for _, s in ipairs(M.subs or {}) do table.insert(items, s.name) end
  else
    local def = find(words[2])
    if def and def.arg then items = M.complete[def.arg] or {} end
  end
  if lead == '' then return items end
  return vim.fn.matchfuzzy(items, lead)
end

-- ⌘↵ runs the statement under the cursor (or the selected ones), ⇧⌘↵ the
-- whole buffer. A mapping from the user's config wins.
local function map(modes, lhs, rhs, desc)
  for _, m in ipairs(modes) do
    -- The full mapping: a Lua-function mapping has an empty rhs string.
    local e = vim.fn.maparg(lhs, m, false, true)
    local ours = (e.rhs and e.rhs:find('Squeal')) or (e.desc and e.desc:find('^squeal'))
    if vim.tbl_isempty(e) or ours then
      vim.keymap.set(m, lhs, rhs, { silent = true, desc = desc })
    end
  end
end

-- <C-w>h/j/k/l: the next nvim window that way, or past the last one,
-- squeal's pane on that side (explorer left, results below).
local function wincmd_or_pane(dir)
  return function()
    if vim.fn.winnr(dir) ~= vim.fn.winnr() then
      vim.cmd(vim.v.count1 .. 'wincmd ' .. dir)
    else
      M.notify({ sub = 'focus', args = { dir } })
    end
  end
end

--- <C-w><Space> (in nvim or a pane): pick a window or pane to jump to.
--- The app adds its panes and either draws a letter over each (it needs
--- where nvim's windows are) or hands the list back to `select_window`.
function M.pick_window()
  local wins = {}
  local cur = vim.api.nvim_get_current_win()
  for _, w in ipairs(vim.api.nvim_tabpage_list_wins(0)) do
    if vim.api.nvim_win_get_config(w).relative == '' then
      local pos = vim.api.nvim_win_get_position(w)
      local name = vim.api.nvim_buf_get_name(vim.api.nvim_win_get_buf(w))
      table.insert(wins, {
        id = w,
        row = pos[1],
        col = pos[2],
        width = vim.api.nvim_win_get_width(w),
        height = vim.api.nvim_win_get_height(w),
        name = name == '' and '[No Name]' or vim.fn.fnamemodify(name, ':~:.'),
        current = w == cur,
      })
    end
  end
  M.notify({ sub = 'pick_window', args = { vim.json.encode(wins) } })
end

--- `ui.window_picker = 'fuzzy'`: the app's list of windows and panes
--- (`[{ key, text }, …]`, the one you're on last) in vim.ui.select, so
--- your picker takes it if it replaces that. The choice goes back as
--- `window_picked` (an empty key: none).
function M.select_window(json)
  local items = vim.json.decode(json)
  vim.ui.select(items, {
    prompt = 'Window',
    format_item = function(i) return i.text end,
  }, function(item)
    vim.schedule(function()
      local id = item and item.key:match('^win:(%d+)$')
      if id then pcall(vim.api.nvim_set_current_win, tonumber(id)) end
      M.notify({ sub = 'window_picked', args = { item and item.key or '' } })
    end)
  end)
end

local function feed(keys)
  vim.api.nvim_feedkeys(vim.api.nvim_replace_termcodes(keys, true, false, true), 'n', false)
end

--- ⌘K: the cmdline with `:Squeal ` typed (history's <Up> then filters by
--- it). From insert mode it comes back after; a selection keeps its range.
function M.cmdline()
  local mode = vim.api.nvim_get_mode().mode
  if mode:find('^i') then
    feed('<C-o>:Squeal ')
  elseif mode:find('^[vV\22]') then
    feed(':Squeal ')
  else
    feed('<C-\\><C-n>:Squeal ')
  end
end

-- Subcommands whose argument is typed rather than picked.
local typed = { new = true }

--- ⇧⌘K: pick a subcommand with vim.ui.select (your picker, if it replaces
--- it), then its argument from the same list `:Squeal <sub> <Tab>` offers.
function M.pick()
  local subs = vim.tbl_filter(function(s) return s.name ~= '' end, M.subs or {})
  local width = 0
  for _, s in ipairs(subs) do width = math.max(width, #s.name) end
  vim.ui.select(subs, {
    prompt = 'Squeal',
    format_item = function(s) return s.name .. string.rep(' ', width - #s.name + 2) .. s.desc end,
  }, function(sub)
    if not sub then return end
    local items = sub.arg and M.complete[sub.arg] or {}
    if typed[sub.name] or (sub.arg and #items == 0) then
      return vim.schedule(function() feed('<C-\\><C-n>:Squeal ' .. sub.name .. ' ') end)
    end
    if not sub.arg then
      return vim.schedule(function() vim.cmd('Squeal ' .. sub.name) end)
    end
    vim.schedule(function()
      vim.ui.select(items, { prompt = 'Squeal ' .. sub.name }, function(arg)
        if arg then vim.schedule(function() vim.cmd('Squeal ' .. sub.name .. ' ' .. arg) end) end
      end)
    end)
  end)
end

-- A pane's `:` sets g:squeal_cmdline_from ('results' / 'explorer' / 'saved'). From
-- the grid `:w` saves its edits, after a confirm dialog, instead of the
-- buffer; from either pane `:bd` (`:bw`, `:bun`, `:bp | bd #`...) hides the
-- pane instead of deleting the editor's buffer.
local write_cmds = { w = true, ['w!'] = true, write = true, ['write!'] = true, up = true, update = true }
local delete_cmds = { bdelete = true, bwipeout = true, bunload = true }

--- Does cmdline `line` delete a buffer (any of its `|`-separated commands)?
function M.deletes_buffer(line)
  for part in (line:gsub('<[Bb][Aa][Rr]>', '|')):gmatch('[^|]+') do
    local ok, cmd = pcall(vim.api.nvim_parse_cmd, part, {})
    if ok and delete_cmds[cmd.cmd] then return true end
  end
  return false
end

local function pane_cmdline(ev)
  local from = vim.g.squeal_cmdline_from
  vim.g.squeal_cmdline_from = nil
  if (from ~= 'results' and from ~= 'explorer' and from ~= 'saved') or vim.v.event.cmdtype ~= ':' or vim.v.event.abort then return end
  local line = vim.fn.getcmdline()
  local action
  if from == 'results' and write_cmds[(line:gsub('%s', ''))] then
    action = { sub = 'save', args = { 'confirm' } }
  elseif M.deletes_buffer(line) then
    action = { sub = from, args = { 'hide' } }
  else
    return
  end
  -- vim.v.event is a copy in Lua; only :let reaches the real one.
  vim.cmd('let v:event.abort = v:true')
  vim.schedule(function() M.notify(action) end)
end

--- The leader typed in pane `from`, then a key: `lhs` is `<leader>key`.
--- When your normal-mode map of it deletes a buffer (`:bp | bd #<CR>`,
--- `<Cmd>bd<CR>`), the pane hides, like `:bd` from it. Other maps act on
--- the editor, so they're left alone.
function M.pane_map(from, lhs)
  local m = vim.fn.maparg(lhs, 'n', false, true)
  if m.rhs and M.deletes_buffer((m.rhs:gsub('^<[Cc][Mm][Dd]>', ''):gsub('^:', ''):gsub('<[Cc][Rr]>$', ''))) then
    M.notify({ sub = from, args = { 'hide' } })
  end
end

--- Called by the app once nvim is up. `subs`: the `:Squeal` subcommands
--- ({ name, desc, buffer, arg? }). Safe to call again.
function M.setup(subs)
  M.subs = subs
  vim.api.nvim_create_user_command('Squeal', command, {
    nargs = '*',
    range = true,
    desc = 'squeal app commands',
    complete = complete,
  })
  map({ 'n', 'i' }, '<D-CR>', '<Cmd>Squeal run<CR>', 'squeal: run statement')
  map({ 'x' }, '<D-CR>', ':Squeal run<CR>', 'squeal: run selection')
  map({ 'n', 'i', 'x' }, '<D-S-CR>', '<Cmd>%Squeal run<CR>', 'squeal: run buffer')
  map({ 'n', 'i' }, '<D-e>', '<Cmd>Squeal scratch<CR>', 'squeal: scratch pad')
  map({ 'n', 'i' }, '<D-S-s>', '<Cmd>Squeal savequery<CR>', 'squeal: save statement as a query')
  map({ 'x' }, '<D-S-s>', ':Squeal savequery<CR>', 'squeal: save selection as a query')
  map({ 'n', 'i', 'x' }, '<D-b>', '<Cmd>Squeal explorer toggle<CR>', 'squeal: show/hide the explorer')
  map({ 'n', 'i', 'x' }, '<D-j>', '<Cmd>Squeal results toggle<CR>', 'squeal: show/hide the results')
  map({ 'n', 'i', 'x' }, '<D-S-b>', '<Cmd>Squeal explorer window<CR>', 'squeal: pop out/dock the explorer')
  map({ 'n', 'i', 'x' }, '<D-S-j>', '<Cmd>Squeal results window<CR>', 'squeal: pop out/dock the results')
  map({ 'n', 'i', 'x' }, '<D-k>', M.cmdline, 'squeal: :Squeal cmdline')
  map({ 'n', 'i', 'x' }, '<D-S-k>', M.pick, 'squeal: pick a :Squeal command')
  -- ⌘I: describe a query, get the SQL (squeal/ask.lua).
  map({ 'n', 'i', 'x' }, '<D-i>', function() require('squeal.ask').open() end, 'squeal: ask for a query')
  -- ⌘V / ⌘C like any Mac app: paste the system clipboard (+) in every
  -- mode (nvim_paste knows what to do in each), copy a selection to it.
  map({ 'n', 'i', 'c', 'x', 't' }, '<D-v>', function()
    vim.api.nvim_paste(vim.fn.getreg('+'), true, -1)
  end, 'squeal: paste the clipboard')
  map({ 'x' }, '<D-c>', '"+y', 'squeal: copy to the clipboard')
  -- Tabs (squeal/tabs.lua): ⌘1…⌘8 the n-th, ⌘9 the last, ⇧⌘] / ⇧⌘[ and
  -- <C-Tab> / <C-S-Tab> the next / previous, ⌘W closes.
  local tabs = require('squeal.tabs')
  for n = 1, 9 do
    map({ 'n', 'i', 'x' }, '<D-' .. n .. '>', function() tabs.go(n == 9 and -1 or n) end, 'squeal: tab ' .. n)
  end
  for _, k in ipairs({ '<D-}>', '<D-S-]>', '<C-Tab>' }) do
    map({ 'n', 'i', 'x' }, k, function() tabs.cycle(1) end, 'squeal: next tab')
  end
  for _, k in ipairs({ '<D-{>', '<D-S-[>', '<C-S-Tab>' }) do
    map({ 'n', 'i', 'x' }, k, function() tabs.cycle(-1) end, 'squeal: previous tab')
  end
  map({ 'n', 'i', 'x' }, '<D-w>', function() tabs.close() end, 'squeal: close tab')
  for _, d in ipairs({ 'h', 'j', 'k', 'l' }) do
    local desc = 'squeal: window or pane ' .. d
    map({ 'n' }, '<C-w>' .. d, wincmd_or_pane(d), desc)
    map({ 'n' }, '<C-w><C-' .. d .. '>', wincmd_or_pane(d), desc)
  end
  for _, k in ipairs({ '<C-w><Space>', '<C-w><C-Space>' }) do
    map({ 'n' }, k, M.pick_window, 'squeal: pick a window or pane')
  end
  vim.api.nvim_create_autocmd('CmdlineLeave', {
    group = vim.api.nvim_create_augroup('squeal_grid_write', { clear = true }),
    callback = pane_cmdline,
  })
  -- Written .sql files, so a saved query edited here updates the saved pane.
  vim.api.nvim_create_autocmd('BufWritePost', {
    group = vim.api.nvim_create_augroup('squeal_wrote', { clear = true }),
    pattern = '*.sql',
    callback = function(ev)
      M.notify({ sub = 'wrote', args = { vim.fn.fnamemodify(ev.file, ':p') } })
    end,
  })
  -- The leader, so a pane can hand `<leader>d` to M.pane_map.
  M.notify({ sub = 'leader', args = { vim.g.mapleader or '\\' } })
  require('squeal.scratch').watch()
  require('squeal.tabs').watch()
  require('squeal.cmdline').setup()
  require('squeal.complete').setup()
  require('squeal.colors').setup()
  require('squeal.compat').apply()
end

-- `keys` from config.lua: normal-mode maps in squeal's nvim only. They
-- remap (so `<C-f>h` → `<C-w>h` reaches squeal's pane motions) and win
-- over your config's maps of the same key while squeal runs.
local applied_keys = {}
function M.apply_keys(keys)
  for _, lhs in ipairs(applied_keys) do pcall(vim.keymap.del, 'n', lhs) end
  applied_keys = {}
  if type(keys) ~= 'table' then return end
  for lhs, rhs in pairs(keys) do
    if type(lhs) == 'string' and type(rhs) == 'string' and lhs ~= '' then
      vim.keymap.set('n', lhs, rhs, { remap = true, desc = 'squeal: keys ' .. rhs })
      table.insert(applied_keys, lhs)
    end
  end
end

--- Replace a completion source (`:Squeal <sub> <Tab>`).
function M.set_complete(name, items) M.complete[name] = items end

return M
