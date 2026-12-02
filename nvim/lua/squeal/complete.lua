-- SQL completion from the connection's own tables and columns, the way
-- vim-dadbod-completion does it: no language server. The app sends each
-- connection's schema (`set_schema`) whenever it lists its tables, and this
-- reads the statement around the cursor to pick what fits there:
--
--   select |, where |, on |, set |  columns of the statement's tables
--   alias.| / table.|               that table's columns
--   from |, join |, update |, into | tables
--   schema.|                        that schema's tables
--   insert into t (|                t's columns
--   after a name or value           keywords
--
-- It's the `omnifunc` of sql buffers (<C-x><C-o>), and a blink.cmp source
-- (squeal.complete_blink, registered by squeal.compat.blink).

local M = { schemas = {}, active = nil }

-- Keywords offered on their own, and words that are never a table alias.
local KEYWORDS = {
  'select', 'from', 'where', 'and', 'or', 'not', 'null', 'is', 'in', 'like', 'ilike', 'between', 'exists',
  'join', 'left', 'right', 'inner', 'outer', 'full', 'cross', 'natural', 'lateral', 'on', 'using', 'as',
  'distinct', 'group', 'order', 'by', 'having', 'limit', 'offset', 'union', 'all', 'except', 'intersect',
  'insert', 'into', 'values', 'update', 'set', 'delete', 'returning', 'with', 'case', 'when', 'then', 'else',
  'end', 'create', 'table', 'alter', 'drop', 'add', 'column', 'index', 'view', 'primary', 'key', 'references',
  'default', 'begin', 'commit', 'rollback', 'asc', 'desc', 'true', 'false', 'window', 'filter', 'over',
  'truncate', 'explain', 'analyze', 'conflict', 'do', 'nothing', 'cascade', 'unique', 'check', 'constraint',
}
local reserved = {}
for _, k in ipairs(KEYWORDS) do reserved[k] = true end

-- After these a table name goes; after any other keyword, a column.
local TABLE_AFTER = { from = true, join = true, update = true, into = true, table = true, truncate = true }

--- The app's schema for `conn`: { { schema, name, label, columns = { {name, type}… } }… }.
--- `kind`: 'postgres' or 'sqlite' (postgres folds unquoted names to lower case).
function M.set_schema(conn, kind, tables)
  local s = { kind = kind, tables = tables, by = {}, schemas = {} }
  for _, t in ipairs(tables) do
    s.by[t.name:lower()] = s.by[t.name:lower()] or t
    s.by[t.label:lower()] = t
    if t.schema then
      s.by[(t.schema .. '.' .. t.name):lower()] = t
      s.schemas[t.schema:lower()] = t.schema
    end
  end
  M.schemas[conn] = s
end

--- The active connection: buffers without a `-- squeal:` header complete from it.
function M.set_active(name) M.active = name ~= vim.NIL and name or nil end

--- The schema completion uses in `buf`, if it's been loaded.
function M.schema_for(buf)
  local name = require('squeal.scratch').connection(buf) or M.active
  return name and M.schemas[name]
end

--- Whether `buf` completes from a schema (sql buffers with one loaded).
function M.enabled(buf)
  return vim.bo[buf].filetype == 'sql' and M.schema_for(buf) ~= nil
end

-- Tokens with 1-based inclusive byte spans. Strings and comments are kept
-- (t = 'str' / 'comment') so the cursor can be found inside one; an
-- unterminated one runs to the end (e = #s + 1).
local function lex(s)
  local toks, i, n = {}, 1, #s
  local function add(t, a, e, v, q) toks[#toks + 1] = { t = t, s = a, e = e, v = v, q = q } end
  while i <= n do
    local c = s:sub(i, i)
    local two = s:sub(i, i + 1)
    if c:match('%s') then
      i = i + 1
    elseif two == '--' then
      local e = s:find('\n', i, true) or n + 1
      add('comment', i, e)
      i = e + 1
    elseif two == '/*' then
      local e = s:find('*/', i + 2, true)
      e = e and e + 1 or n + 1
      add('comment', i, e)
      i = e + 1
    elseif c == "'" then
      local j, e = i + 1, nil
      while true do
        local q = s:find("'", j, true)
        if not q then break end
        if s:sub(q + 1, q + 1) == "'" then
          j = q + 2
        else
          e = q
          break
        end
      end
      add('str', i, e or n + 1)
      i = (e or n) + 1
    elseif c == '"' then
      local e = s:find('"', i + 1, true)
      add('word', i, e or n + 1, s:sub(i + 1, (e or n + 1) - 1), true)
      i = (e or n) + 1
    elseif c:match('[%a_]') or c:byte() > 127 then
      local e = (s:find('[^%w_$\128-\255]', i) or n + 1) - 1
      add('word', i, e, s:sub(i, e))
      i = e + 1
    elseif c:match('%d') or c == '$' or c == '?' then
      local e = (s:find('[^%w_.]', i + 1) or n + 1) - 1
      add('lit', i, e)
      i = e + 1
    else
      add('sym', i, i, c)
      i = i + 1
    end
  end
  return toks
end

local function is_kw(tok, set)
  if not tok or tok.t ~= 'word' or tok.q then return false end
  local w = tok.v:lower()
  if set then return set[w] ~= nil end
  return reserved[w] ~= nil
end

-- `[schema.]name` starting at toks[i]: the name as typed and the index after it.
local function qualified(toks, i)
  local a = toks[i]
  if not a or a.t ~= 'word' or is_kw(a) then return end
  if toks[i + 1] and toks[i + 1].v == '.' and toks[i + 2] and toks[i + 2].t == 'word' then
    return a.v .. '.' .. toks[i + 2].v, i + 3
  end
  return a.v, i + 1
end

-- Tables the statement reads or writes, and their aliases:
-- { refs = { table… }, alias = { [lower alias or name] = table },
--   names = { { word = alias as typed or the table's name, t = table }… } }.
local function references(toks, schema)
  local refs, alias, names = {}, {}, {}
  local i = 1
  while i <= #toks do
    if is_kw(toks[i], TABLE_AFTER) then
      local j = i + 1
      repeat
        local name, k = qualified(toks, j)
        if not name then break end
        local t = schema.by[name:lower()]
        -- `as x`, or a bare word that isn't a keyword.
        if is_kw(toks[k], { as = true }) then k = k + 1 end
        local a = toks[k]
        if a and a.t == 'word' and not is_kw(a) then
          k = k + 1
        else
          a = nil
        end
        if t then
          refs[#refs + 1] = t
          alias[name:lower()] = t
          alias[t.name:lower()] = t
          if a then alias[a.v:lower()] = t end
          names[#names + 1] = { word = a and a.v or t.name, t = t, alias = a ~= nil }
        end
        -- `from a, b`: the next one after a comma.
        local more = toks[k] and toks[k].v == ','
        j = more and k + 1 or k
      until not more
      i = math.max(j, i + 1)
    else
      i = i + 1
    end
  end
  return { refs = refs, alias = alias, names = names }
end

-- A name as SQL: quoted when it isn't a plain identifier (or, in postgres,
-- has upper case letters, which unquoted names lose).
local function ident(name, kind)
  local plain = name:match('^[%a_][%w_$]*$') and not reserved[name:lower()]
  if plain and (kind ~= 'postgres' or name == name:lower()) then return name end
  return '"' .. name:gsub('"', '""') .. '"'
end

local function table_item(t, kind, bare)
  local word = ident(t.name, kind)
  if not bare and t.label ~= t.name then word = ident(t.schema, kind) .. '.' .. word end
  return { word = word, abbr = bare and t.name or t.label, kind = 'table', menu = #t.columns .. ' columns' }
end

local function column_items(out, t, kind, seen)
  for _, c in ipairs(t.columns) do
    local key = c[1] .. '\0' .. t.label
    if not (seen and seen[key]) then
      if seen then seen[key] = true end
      out[#out + 1] = { word = ident(c[1], kind), abbr = c[1], kind = 'column', menu = c[2], info = t.label }
    end
  end
end

local function keyword_items(out, upper)
  for _, k in ipairs(KEYWORDS) do
    out[#out + 1] = { word = upper and k:upper() or k, kind = 'keyword' }
  end
end

--- What fits at (`row`, `col`) of `buf` (1-based row, 0-based byte col, as
--- nvim_win_get_cursor): a list of { word, abbr, kind, menu, info } (kind
--- 'table', 'column', 'schema' or 'keyword'), unfiltered, and the 0-based
--- col where the word being typed starts. Nil inside a string or comment,
--- or with no schema.
function M.items(buf, row, col)
  local schema = M.schema_for(buf)
  if not schema then return end
  -- The statement can't be far: a window of lines is plenty.
  local first = math.max(0, row - 1 - 200)
  local lines = vim.api.nvim_buf_get_lines(buf, first, row - 1 + 200, false)
  local off = 0
  for i = 1, row - 1 - first do off = off + #lines[i] + 1 end
  local line = lines[row - first] or ''
  local typed = line:sub(1, col):match('[%w_$\128-\255]*$')
  local start = off + col - #typed + 1 -- 1-based position of the word being typed
  local toks = lex(table.concat(lines, '\n'))

  -- This statement's tokens, minus the word being typed; stop if the
  -- cursor is in a string or comment.
  local stmt, before = {}, {}
  for _, t in ipairs(toks) do
    if (t.t == 'str' or t.t == 'comment' or t.q) and t.s < start and t.e >= start then return end
    if t.v == ';' and t.t == 'sym' then
      if t.e < start then
        stmt, before = {}, {}
      else
        break
      end
    elseif t.t ~= 'comment' and t.s ~= start then
      stmt[#stmt + 1] = t
      if t.e < start then before[#before + 1] = t end
    end
  end

  local kind = schema.kind
  local refs = references(stmt, schema)
  local out = {}
  local upper = typed ~= '' and typed == typed:upper() and typed:match('%a') ~= nil
  local last = before[#before]

  -- `x.|`: x's columns, or a schema's tables.
  if last and last.v == '.' and last.t == 'sym' and last.e == start - 1 then
    local q = before[#before - 1]
    if not q or q.t ~= 'word' then return out, col - #typed end
    -- `schema.table.|`
    local qq = before[#before - 2]
    local name = q.v
    if qq and qq.v == '.' and before[#before - 3] and before[#before - 3].t == 'word' then
      name = before[#before - 3].v .. '.' .. name
    end
    local t = refs.alias[name:lower()] or schema.by[name:lower()]
    if t then
      column_items(out, t, kind)
    elseif schema.schemas[name:lower()] then
      local s = schema.schemas[name:lower()]
      for _, t in ipairs(schema.tables) do
        if t.schema == s then out[#out + 1] = table_item(t, kind, true) end
      end
    end
    return out, col - #typed
  end

  -- After a name, a value or `)`: what comes next is a keyword.
  if last and (last.t == 'lit' or last.t == 'str' or last.v == ')' or (last.t == 'word' and not is_kw(last))) then
    keyword_items(out, upper)
    return out, col - #typed
  end

  -- Walk back to the keyword that decides it.
  local what
  for i = #before, 1, -1 do
    local t = before[i]
    if t.v == '(' and t.t == 'sym' then
      -- `insert into [schema.]t (|`
      local n = before[i - 1]
      local name = n and n.t == 'word' and n.v
      local k = i - 2
      if name and before[k] and before[k].v == '.' and before[k - 1] and before[k - 1].t == 'word' then
        name, k = before[k - 1].v .. '.' .. name, k - 2
      end
      if name and is_kw(before[k], { into = true }) then
        local tbl = schema.by[name:lower()]
        if tbl then column_items(out, tbl, kind) end
        return out, col - #typed
      end
    elseif is_kw(t) then
      what = TABLE_AFTER[t.v:lower()] and 'tables' or 'columns'
      break
    end
  end

  if what == 'tables' then
    for _, t in ipairs(schema.tables) do out[#out + 1] = table_item(t, kind) end
    for _, s in pairs(schema.schemas) do
      if s ~= 'public' then out[#out + 1] = { word = ident(s, kind), abbr = s, kind = 'schema' } end
    end
  elseif what == 'columns' then
    -- The statement's tables' columns, or every table's when it names none yet.
    local seen = {}
    local from = #refs.refs > 0 and refs.refs or schema.tables
    for _, t in ipairs(from) do column_items(out, t, kind, seen) end
    -- Its tables and aliases too, to qualify a column with.
    for _, n in ipairs(refs.names) do
      local word = n.alias and n.word or ident(n.word, kind)
      out[#out + 1] = { word = word, abbr = n.word, kind = 'table', menu = n.t.label }
    end
    keyword_items(out, upper)
  else
    keyword_items(out, upper)
  end
  return out, col - #typed
end

-- omnifunc: the first call works out the items (the cursor and text are
-- as typed then), the second filters them by what was typed.
local pending
function M.omnifunc(findstart, base)
  if findstart == 1 then
    local cur = vim.api.nvim_win_get_cursor(0)
    local items, start = M.items(0, cur[1], cur[2])
    pending = items
    if not items then return -3 end
    return start
  end
  local out, b = {}, base:lower()
  for _, it in ipairs(pending or {}) do
    if vim.startswith((it.abbr or it.word):lower(), b) or vim.startswith(it.word:lower(), b) then
      out[#out + 1] = { word = it.word, abbr = it.abbr, kind = it.kind:sub(1, 1), menu = it.menu, info = it.info }
    end
  end
  pending = nil
  return out
end

local OMNI = "v:lua.require'squeal.complete'.omnifunc"

-- Take over sql's omnifunc unless something else (an LSP, your config) set one.
local function attach(buf)
  local cur = vim.bo[buf].omnifunc
  if cur == '' or cur == 'sqlcomplete#Complete' or cur == 'syntaxcomplete#Complete' then
    vim.bo[buf].omnifunc = OMNI
  end
end

function M.setup()
  vim.api.nvim_create_autocmd('FileType', {
    group = vim.api.nvim_create_augroup('squeal_complete', { clear = true }),
    pattern = 'sql',
    callback = function(ev) attach(ev.buf) end,
  })
  for _, b in ipairs(vim.api.nvim_list_bufs()) do
    if vim.api.nvim_buf_is_loaded(b) and vim.bo[b].filetype == 'sql' then attach(b) end
  end
end

return M
