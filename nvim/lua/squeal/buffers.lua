-- What squeal knows about a buffer's connection (its `-- squeal: <name>`
-- header), for buffer pickers and your statusline:
--
--   require('squeal.buffers').connection(buf)
--     --> { name = 'harmony:prod', production = true, badge = 'prod',
--           connected = true } or nil
--   require('squeal.buffers').edits(buf)  --> unsaved grid edits (0 if none)
--
-- With snacks.nvim its buffer picker (and anything else using the "buffer"
-- format) shows, after the flags: the connection (in the error color for
-- production; faded unless it's the one connected), `● N edits` for unsaved
-- grid edits, and squeal's own files
-- by name instead of path (a scratch pad as "scratch", a saved query as
-- its name). Done by wrapping `Snacks.picker.format.buffer`, which snacks
-- looks up by name each time a picker opens.

local M = { conns = {}, dirty = {} }

--- From the app whenever settings load: name -> { production, badge }.
function M.set_connections(conns)
  M.conns = type(conns) == 'table' and conns or {}
  M.patch_snacks()
end

--- From the app when grid edits change: buffer -> count.
function M.set_edits(dirty)
  M.dirty = type(dirty) == 'table' and dirty or {}
end

function M.edits(buf)
  return M.dirty[buf] or 0
end

-- The header of a buffer that isn't loaded yet (a tab restored from the
-- last session, not visited since): its file's first line.
local function header_on_disk(buf)
  local path = vim.api.nvim_buf_get_name(buf)
  local f = path ~= '' and io.open(path, 'r')
  if not f then return nil end
  local first = f:read('*l') or ''
  f:close()
  local name = first:match('^%s*%-%-%s*squeal:%s*(.-)%s*$')
  return name ~= '' and name or nil
end

function M.connection(buf)
  if not (buf and vim.api.nvim_buf_is_valid(buf)) then return nil end
  local name
  if vim.api.nvim_buf_is_loaded(buf) then
    name = require('squeal.scratch').connection(buf)
  else
    name = header_on_disk(buf)
  end
  if not name then return nil end
  local c = M.conns[name] or {}
  return {
    name = name,
    production = c.production == true,
    badge = c.badge,
    connected = name == require('squeal.complete').active,
  }
end

-- Mix two #rrggbb colors: `t` of the way from `a` to `b`.
local function mix(a, b, t)
  local function ch(c, s) return tonumber(c:sub(s, s + 1), 16) end
  local out = {}
  for _, s in ipairs({ 2, 4, 6 }) do
    out[#out + 1] = math.floor(ch(a, s) + (ch(b, s) - ch(a, s)) * t + 0.5)
  end
  return ('#%02x%02x%02x'):format(unpack(out))
end

-- The connection's colors in pickers (`default`, so yours win):
-- SquealConnProd / SquealConn for the connected one, the *Idle ones faded.
function M.highlights()
  local function fg(name)
    local h = vim.api.nvim_get_hl(0, { name = name, link = false })
    return h.fg and ('#%06x'):format(h.fg)
  end
  local err, bg = fg('DiagnosticError'), vim.api.nvim_get_hl(0, { name = 'Normal' }).bg
  vim.api.nvim_set_hl(0, 'SquealConnProd', { default = true, link = 'DiagnosticError' })
  vim.api.nvim_set_hl(0, 'SquealConn', { default = true, link = 'Normal' })
  vim.api.nvim_set_hl(0, 'SquealConnIdle', { default = true, link = 'Comment' })
  if err and bg then
    vim.api.nvim_set_hl(0, 'SquealConnProdIdle', { default = true, fg = mix(err, ('#%06x'):format(bg), 0.5) })
  else
    vim.api.nvim_set_hl(0, 'SquealConnProdIdle', { default = true, link = 'DiagnosticError' })
  end
end

local function conn_hl(c)
  if c.production then return c.connected and 'SquealConnProd' or 'SquealConnProdIdle' end
  return c.connected and 'SquealConn' or 'SquealConnIdle'
end

local function under(path, dir)
  return dir and path ~= '' and vim.startswith(vim.fn.resolve(path), vim.fn.resolve(dir) .. '/')
end

--- How a picker can name squeal's own files: { text, hl } segments in
--- place of the path, or nil for any other file.
function M.label(buf)
  if not (buf and vim.api.nvim_buf_is_valid(buf)) then return nil end
  local path = vim.api.nvim_buf_get_name(buf)
  if under(path, require('squeal.scratch').dir) then
    return { { 'scratch', 'Comment' } }
  end
  local scripts = require('squeal.scripts').dir
  if under(path, scripts) then
    local rel = vim.fn.resolve(path):sub(#vim.fn.resolve(scripts) + 2):gsub('%.sql$', '')
    local folder, name = rel:match('^(.*)/([^/]+)$')
    local ret = { { name or rel } }
    if folder then
      ret[#ret + 1] = { ' ' }
      ret[#ret + 1] = { folder:gsub('/', ':') .. ' saved', 'Comment' }
    else
      ret[#ret + 1] = { ' saved', 'Comment' }
    end
    return ret
  end
end

local patched = false

function M.patch_snacks()
  if patched then return end
  M.highlights()
  vim.api.nvim_create_autocmd('ColorScheme', {
    group = vim.api.nvim_create_augroup('squeal_buffers', { clear = true }),
    callback = M.highlights,
  })
  local ok, fmt = pcall(require, 'snacks.picker.format')
  if not ok or type(fmt) ~= 'table' or type(fmt.buffer) ~= 'function' then return end
  patched = true
  local orig = fmt.buffer
  fmt.buffer = function(item, picker)
    local ret = orig(item, picker)
    local c = M.connection(item.buf)
    local n = M.edits(item.buf)
    local label = M.label(item.buf)
    if not (c or n > 0 or label) then return ret end
    -- snacks' line is "nr flags file": ours go after the flags, and our
    -- own files' names replace the (long) path.
    local head = { unpack(ret, 1, math.min(4, #ret)) }
    local tail = label or { unpack(ret, 5) }
    local mid = {}
    if c then
      mid[#mid + 1] = { c.name, conn_hl(c) }
      mid[#mid + 1] = { ' ' }
    end
    if n > 0 then
      mid[#mid + 1] = { ('● %d edit%s'):format(n, n == 1 and '' or 's'), 'DiagnosticWarn' }
      mid[#mid + 1] = { ' ' }
    end
    return vim.list_extend(vim.list_extend(head, mid), tail)
  end
end

return M
