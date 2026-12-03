-- config.lua: evaluated here (so it can use Lua and nvim), then sent to
-- the app as `squeal_settings`, together with connections.lua (connections
-- squeal saves for you; config.lua wins on a name clash). Saving either
-- file reloads both, in squeal or in another editor (a libuv watcher on
-- their directories).

local M = { handles = {} }
local uv = vim.uv or vim.loop

-- What a file looked like (missing, or mtime/size/inode), to tell a real
-- change from one that's already loaded (squeal's own writes, :w in squeal).
local function stamp(path)
  local st = path and uv.fs_stat(path)
  if not st then return 'missing' end
  return ('%d.%d:%d:%d'):format(st.mtime.sec, st.mtime.nsec, st.size, st.ino)
end

local function stamps()
  return stamp(M.path) .. '|' .. stamp(M.connections_path)
end

local function resolve(v)
  if type(v) == 'function' then
    local ok, r = pcall(v)
    if not ok then error('settings function failed: ' .. tostring(r), 0) end
    return resolve(r)
  elseif type(v) == 'table' then
    local t = {}
    for k, x in pairs(v) do t[k] = resolve(x) end
    return t
  end
  return v
end

-- nil when the file doesn't exist, else pcall's (ok, table | error).
local function eval(path)
  if vim.fn.filereadable(path) == 0 then return nil end
  return pcall(function()
    local t = dofile(path)
    if type(t) ~= 'table' then error(vim.fn.fnamemodify(path, ':t') .. ' must return a table', 0) end
    return resolve(t)
  end)
end

--- Evaluate both files and send the result (or the errors) to the app.
function M.load(attempt)
  local chan = require('squeal').chan()
  if not chan then
    -- In case our UI isn't listed yet (early startup), retry for ~2s.
    attempt = (attempt or 0) + 1
    if attempt <= 100 then
      vim.defer_fn(function() M.load(attempt) end, 20)
    end
    return
  end
  -- Before reading, so an edit landing mid-load still triggers another.
  M.loaded = stamps()
  if #M.handles == 0 then M.watch() end
  local payload = { path = M.path, connections_path = M.connections_path }
  local ok, res = eval(M.path)
  if ok == nil then
    payload.missing = true
  elseif ok then
    payload.settings = res
    require('squeal').apply_keys(res.keys)
    require('squeal.ask').configure(res.ai)
  else
    payload.error = tostring(res)
  end
  local cok, cres = eval(M.connections_path)
  if cok then
    payload.connections = cres
  elseif cok == false then
    payload.connections_error = tostring(cres)
  end
  vim.rpcnotify(chan, 'squeal_settings', payload)
end

--- Watch both files' directories (editors often save by renaming a new file
--- over the old one, which a watch on the file itself would lose). Changes
--- settle for 200 ms, then reload if either file differs from what's loaded.
--- A directory that doesn't exist yet is watched once a load finds it.
function M.watch()
  for _, h in ipairs(M.handles) do
    if not h:is_closing() then h:close() end
  end
  M.handles = {}
  M.timer = M.timer or uv.new_timer()
  local names, dirs = {}, {}
  for _, p in ipairs({ M.path, M.connections_path }) do
    -- Both the path and a symlink's target (settings kept in dotfiles).
    for _, f in ipairs({ p, vim.fn.resolve(p) }) do
      names[vim.fs.basename(f)] = true
      dirs[vim.fs.dirname(f)] = true
    end
  end
  for dir in pairs(dirs) do
    local h = uv.new_fs_event()
    local ok = h and h:start(dir, {}, function(err, fname)
      if err or (fname and not names[vim.fs.basename(fname)]) then return end
      M.timer:stop()
      M.timer:start(200, 0, vim.schedule_wrap(function()
        if stamps() == M.loaded then return end
        -- If either file is open here, nvim's usual reload/conflict prompt.
        for _, f in ipairs({ M.path, M.connections_path }) do
          if vim.fn.bufloaded(f) == 1 then vim.cmd('silent! checktime ' .. vim.fn.fnameescape(f)) end
        end
        M.load()
      end))
    end)
    if ok then
      table.insert(M.handles, h)
    elseif h then
      h:close()
    end
  end
end

--- Load `path` and `connections_path` now and again whenever either is written.
function M.start(path, connections_path)
  M.path, M.connections_path = path, connections_path
  M.watch()
  local watched = { [vim.fn.resolve(path)] = true, [vim.fn.resolve(connections_path)] = true }
  vim.api.nvim_create_autocmd('BufWritePost', {
    group = vim.api.nvim_create_augroup('squeal_settings', { clear = true }),
    callback = function(ev)
      if watched[vim.fn.resolve(vim.fn.fnamemodify(ev.file, ':p'))] then M.load() end
    end,
  })
  M.load()
end

return M
