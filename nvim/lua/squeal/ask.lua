-- ⌘I: describe a query in words, get the SQL. A float takes the request;
-- it goes to an OpenAI-compatible chat endpoint (LocalAI, Ollama, OpenAI…)
-- with the buffer's connection schema (squeal.complete) in the system
-- prompt, and the answer lands in the buffer:
--
--   normal / insert mode  below the cursor line (or on it, if it's blank)
--   a visual selection    sent along as the query to change, and replaced
--
-- While it runs a spinner sits where the answer will go; `:lua require("squeal.ask").cancel()` stops it.
-- In the float: <CR> asks, <S-CR> is a new line, <Esc> (normal mode),
-- `q` or <C-c> cancel. Configured by `ai` in config.lua:
--
--   ai = {
--     url = 'https://localai.example/v1',  -- base url, /chat/completions is added
--     model = 'qwen3.8-27b',
--     api_key = function() return os.getenv('OPENAI_API_KEY') end, -- optional
--     timeout = 120,          -- seconds
--     max_schema = 60000,     -- chars of schema before it's trimmed
--   }

local M = { config = {} }

local DEFAULTS = { timeout = 120, max_schema = 60000 }

-- The request in flight (a vim.system handle), so a new one replaces it.
local job

--- From settings.lua whenever config.lua loads.
function M.configure(cfg)
  M.config = type(cfg) == 'table' and cfg or {}
end

local function opt(k)
  local v = M.config[k]
  if v == nil then return DEFAULTS[k] end
  return v
end

local function col_list(t)
  local cols = {}
  for _, c in ipairs(t.columns or {}) do
    table.insert(cols, c[1] .. ' ' .. c[2])
  end
  return table.concat(cols, ', ')
end

--- The schema as one `table(col type, …)` line per table. Over `max` chars,
--- only tables named in `hint` (the request and selection) keep their
--- columns; the rest are listed by name.
function M.schema_text(schema, hint, max)
  if not schema then return nil end
  local full = {}
  for _, t in ipairs(schema.tables) do
    table.insert(full, ('%s(%s)'):format(t.label, col_list(t)))
  end
  local text = table.concat(full, '\n')
  if #text <= (max or math.huge) then return text end
  hint = (hint or ''):lower()
  local named, rest = {}, {}
  for _, t in ipairs(schema.tables) do
    local hit = hint:find(t.name:lower(), 1, true)
    if hit then
      table.insert(named, ('%s(%s)'):format(t.label, col_list(t)))
    else
      table.insert(rest, t.label)
    end
  end
  return table.concat(named, '\n')
    .. (#rest > 0 and ('\n-- other tables (columns not shown): ' .. table.concat(rest, ', ')) or '')
end

local DIALECT = { postgres = 'PostgreSQL', sqlite = 'SQLite' }

-- squeal's run-time variables (src/vars.rs), so answers keep the ones in
-- a query and write new ones the same way.
local VARIABLES = table.concat({
  'Values filled in when the query runs are squeal variables, written {name:type} where the value goes,',
  'e.g. WHERE id = {id:int} AND created_at > {since:date}. Types: text, int, number, date, timestamp, bool, uuid.',
  '{name} alone is text; {name:type=default} gives a default; a later {name} reuses the first one.',
  'Wrap a condition in [[ ]] to make its variables optional: left blank, the whole [[ ]] is dropped,',
  'e.g. WHERE c.server_id = {server} [[AND c.name = {channel}]].',
  '{else} in a block picks one of two conditions: [[s.name = {server_name} {else} s.id = {server_id}]].',
  '{@name} is filled from the connection\'s configured values without asking; keep any already in the query.',
  'A variable is one whole value and goes in already quoted, so never put quotes around it (name = {user}, not \'{user}\').',
  'Keep variables already in the query exactly as written. When asked for parameters, placeholders or',
  'values to fill in, use this form, never $1, ? or :name.',
}, ' ')

--- The chat messages for `request`, given the schema and an optional query
--- to change.
function M.messages(request, schema, selection)
  local kind = schema and schema.kind
  local dialect = DIALECT[kind] or 'SQL'
  local sys = {
    ('You write %s queries.'):format(dialect),
    'Reply with only the SQL: no explanation, no markdown code fences.',
    'Use only the tables and columns in the schema. Quote identifiers only when they need it.',
    VARIABLES,
  }
  local stext = M.schema_text(schema, request .. '\n' .. (selection or ''), opt('max_schema'))
  if stext then
    table.insert(sys, '\nSchema, one table per line as name(column type, ...):\n' .. stext)
  else
    table.insert(sys, '\nNo schema is loaded; say what you assumed in a -- comment.')
  end
  local user = request
  if selection and selection:match('%S') then
    user = ('Change this query:\n%s\n\nRequest: %s\n\nReply with the whole new query.'):format(selection, request)
  end
  return {
    { role = 'system', content = table.concat(sys, '\n') },
    { role = 'user', content = user },
  }
end

--- The SQL out of a reply: drops <think> blocks and, if there's a fenced
--- block, keeps only what's inside it.
function M.clean(text)
  text = text:gsub('<think>.-</think>', '')
  local fenced = text:match('```%w*\n(.-)\n?```')
  if fenced then text = fenced end
  return vim.trim(text)
end

local function key()
  local k = M.config.api_key
  if type(k) == 'function' then k = k() end
  return type(k) == 'string' and k ~= '' and k or nil
end

--- Ask the endpoint; `cb(err, sql)` on the main loop.
function M.request(messages, cb)
  local url = M.config.url
  if not url or url == '' then
    return cb('set ai.url in config.lua (an OpenAI-compatible endpoint)')
  end
  local body = vim.json.encode({
    model = M.config.model or 'default',
    messages = messages,
    temperature = 0,
    stream = false,
  })
  local cmd = {
    'curl', '-sS', '--fail-with-body',
    '--max-time', tostring(opt('timeout')),
    '-H', 'content-type: application/json',
    '--data-binary', '@-',
    url:gsub('/+$', '') .. '/chat/completions',
  }
  local k = key()
  if k then
    -- In a config file read from stdin would keep it out of `ps`; a header
    -- on argv is the simple version.
    table.insert(cmd, 2, '-H')
    table.insert(cmd, 3, 'authorization: Bearer ' .. k)
  end
  if job then pcall(job.kill, job, 15) end
  local this
  this = vim.system(cmd, { stdin = body, text = true }, function(res)
    vim.schedule(function()
      if job ~= this then return end -- replaced or cancelled
      job = nil
      local ok, dec = pcall(vim.json.decode, res.stdout or '')
      if res.code ~= 0 then
        local msg = ok and type(dec) == 'table' and type(dec.error) == 'table' and dec.error.message
        return cb(msg or vim.trim((res.stderr ~= '' and res.stderr) or res.stdout or ('curl exited ' .. res.code)))
      end
      local content = ok and type(dec) == 'table' and dec.choices and dec.choices[1]
        and dec.choices[1].message and dec.choices[1].message.content
      if type(content) ~= 'string' then return cb('unexpected reply: ' .. (res.stdout or ''):sub(1, 200)) end
      cb(nil, M.clean(content))
    end)
  end)
  job = this
end

-- While a request runs: a virtual line where the answer will go, with a
-- spinner, the model and the seconds so far. Its extmark also follows
-- edits made meanwhile, so the answer still lands in the right place.
local NS = vim.api.nvim_create_namespace('squeal_ask')
local FRAMES = { '⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏' }
local spinner -- { buf, mark, timer, anchor }

local function stop_spinner()
  local sp = spinner
  if not sp then return end
  spinner = nil
  sp.timer:stop()
  sp.timer:close()
  if vim.api.nvim_buf_is_valid(sp.buf) then pcall(vim.api.nvim_buf_del_extmark, sp.buf, NS, sp.mark) end
end

-- How far the target's lines moved since the spinner went up (0 without one).
local function shift()
  local sp = spinner
  if not sp or not vim.api.nvim_buf_is_valid(sp.buf) then return 0 end
  local pos = vim.api.nvim_buf_get_extmark_by_id(sp.buf, NS, sp.mark, {})
  return pos[1] and (pos[1] - sp.anchor) or 0
end

local function start_spinner(t)
  stop_spinner()
  local n = vim.api.nvim_buf_line_count(t.buf)
  -- Above the line the answer starts at; past the end, below the last line.
  local above = t.first < n
  local anchor = above and t.first or n - 1
  local label = ' asking ' .. (M.config.model or 'default')
  local buf = t.buf
  local t0, i = vim.uv.now(), 0
  local function opts()
    i = i % #FRAMES + 1
    local secs = math.floor((vim.uv.now() - t0) / 1000)
    return {
      id = spinner and spinner.mark,
      virt_lines = { { { FRAMES[i], 'DiagnosticInfo' }, { label .. ('… %ds'):format(secs), 'Comment' } } },
      virt_lines_above = above,
      right_gravity = false,
    }
  end
  local mark = vim.api.nvim_buf_set_extmark(t.buf, NS, anchor, 0, opts())
  -- nvim draws virtual lines above line 1 only when scrolled to them (what
  -- <C-y> does): a selection from the top of the file would hide it.
  if above and anchor == 0 then
    for _, win in ipairs(vim.fn.win_findbuf(buf)) do
      vim.api.nvim_win_call(win, function()
        local v = vim.fn.winsaveview()
        if v.topline == 1 then
          v.topfill = 1
          vim.fn.winrestview(v)
        end
      end)
    end
  end
  local timer = vim.uv.new_timer()
  spinner = { buf = t.buf, mark = mark, timer = timer, anchor = anchor }
  local this = spinner
  timer:start(100, 100, vim.schedule_wrap(function()
    if spinner ~= this then return end
    local row = vim.api.nvim_buf_is_valid(this.buf) and vim.api.nvim_buf_get_extmark_by_id(this.buf, NS, this.mark, {})[1]
    if not row then return stop_spinner() end
    pcall(vim.api.nvim_buf_set_extmark, this.buf, NS, row, 0, opts())
  end))
end

function M.cancel()
  stop_spinner()
  if job then
    pcall(job.kill, job, 15)
    job = nil
    vim.notify('squeal: ask cancelled')
  end
end

-- Where the answer goes: { buf, first, last (0-based, end-exclusive), selection }.
local function target()
  local buf = vim.api.nvim_get_current_buf()
  local mode = vim.fn.mode()
  if mode:match('^[vV\22]') then
    local a, b = vim.fn.line('v'), vim.fn.line('.')
    if a > b then a, b = b, a end
    vim.cmd('normal! \27') -- leave visual mode
    local lines = vim.api.nvim_buf_get_lines(buf, a - 1, b, false)
    return { buf = buf, first = a - 1, last = b, selection = table.concat(lines, '\n') }
  end
  local row = vim.api.nvim_win_get_cursor(0)[1]
  local line = vim.api.nvim_buf_get_lines(buf, row - 1, row, false)[1] or ''
  if line:match('^%s*$') then
    return { buf = buf, first = row - 1, last = row }
  end
  return { buf = buf, first = row, last = row }
end

local function put(t, sql)
  if not vim.api.nvim_buf_is_valid(t.buf) then return end
  local lines = vim.split(sql, '\n', { plain = true })
  local d = shift()
  local n = vim.api.nvim_buf_line_count(t.buf)
  local first, last = math.min(t.first + d, n), math.min(t.last + d, n)
  vim.api.nvim_buf_set_lines(t.buf, first, last, false, lines)
  for _, win in ipairs(vim.fn.win_findbuf(t.buf)) do
    vim.api.nvim_win_set_cursor(win, { first + #lines, 0 })
  end
end

local function send(t, request)
  local schema = require('squeal.complete').schema_for(t.buf)
  local msgs = M.messages(request, schema, t.selection)
  start_spinner(t)
  M.request(msgs, function(err, sql)
    -- put() first: it reads the spinner's mark to see if lines moved.
    if err then
      vim.notify('squeal: ask failed: ' .. err, vim.log.levels.ERROR)
    elseif sql == '' then
      vim.notify('squeal: ask: empty reply', vim.log.levels.WARN)
    else
      put(t, sql)
    end
    stop_spinner()
  end)
end

--- Open the request float for the current buffer (or selection).
function M.open()
  local t = target()
  local schema = require('squeal.complete').schema_for(t.buf)
  local conn = require('squeal.scratch').connection(t.buf) or require('squeal.complete').active
  local title = (' ask%s%s '):format(
    conn and (' · ' .. conn) or '',
    schema and '' or ' (no schema)'
  )
  local buf = vim.api.nvim_create_buf(false, true)
  vim.bo[buf].bufhidden = 'wipe'
  vim.b[buf].completion = false
  local width = math.min(80, vim.o.columns - 8)
  local win = vim.api.nvim_open_win(buf, true, {
    relative = 'editor',
    row = math.floor(vim.o.lines * 0.25),
    col = math.floor((vim.o.columns - width) / 2),
    width = width,
    height = 3,
    style = 'minimal',
    border = 'rounded',
    title = title,
    title_pos = 'left',
    footer = t.selection and ' ↵ rewrite selection ' or ' ↵ ask ',
    footer_pos = 'right',
  })
  vim.wo[win].wrap = true
  vim.wo[win].linebreak = true

  local function close()
    vim.cmd('stopinsert')
    if vim.api.nvim_win_is_valid(win) then pcall(vim.api.nvim_win_close, win, true) end
  end
  local function submit()
    local text = vim.trim(table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false), '\n'))
    close()
    if text ~= '' then send(t, text) end
  end
  local function map(modes, lhs, fn)
    vim.keymap.set(modes, lhs, fn, { buffer = buf, nowait = true, desc = 'squeal ask' })
  end
  map({ 'n', 'i' }, '<CR>', submit)
  map('i', '<S-CR>', '<CR>')
  map('n', '<Esc>', close)
  map('n', 'q', close)
  map({ 'n', 'i' }, '<C-c>', close)
  vim.api.nvim_create_autocmd('WinLeave', { buffer = buf, once = true, callback = close })
  vim.cmd('startinsert')
end

return M
