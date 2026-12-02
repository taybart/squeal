-- squeal.complete's context rules, run by `cargo test` (src/live_tests/complete.rs)
-- as `nvim --headless --clean -l`. Exits non-zero on the first failure.
package.path = 'nvim/lua/?.lua;nvim/lua/?/init.lua;' .. package.path
local c = require('squeal.complete')
c.set_schema('db', 'postgres', {
  { schema = 'public', name = 'users', label = 'users', columns = { { 'id', 'int8' }, { 'email', 'text' }, { 'Name', 'text' } } },
  { schema = 'public', name = 'orders', label = 'orders', columns = { { 'id', 'int8' }, { 'user_id', 'int8' }, { 'total', 'numeric' } } },
  { schema = 'audit', name = 'log', label = 'audit.log', columns = { { 'at', 'timestamptz' } } },
})
c.set_schema('lite', 'sqlite', { { name = 'Things', label = 'Things', columns = { { 'Id', 'INTEGER' } } } })
c.set_active('db')
vim.bo.filetype = 'sql'

-- Items at `|` as "start kind:word…" (t table, c column, s schema), plus "KW"
-- when keywords are offered; "nil" when completion stays out of the way.
local function at(text)
  local row, col
  local lines = vim.split(text, '\n')
  for i, l in ipairs(lines) do
    local p = l:find('|', 1, true)
    if p then
      row, col = i, p - 1
      lines[i] = l:sub(1, p - 1) .. l:sub(p + 1)
    end
  end
  vim.api.nvim_buf_set_lines(0, 0, -1, false, lines)
  local items, start = c.items(0, row, col)
  if not items then return 'nil' end
  local out, kw = { tostring(start) }, false
  for _, it in ipairs(items) do
    if it.kind == 'keyword' then
      kw = true
    else
      out[#out + 1] = it.kind:sub(1, 1) .. ':' .. it.word
    end
  end
  if kw then out[#out + 1] = 'KW' end
  return table.concat(out, ' ')
end

local failed = 0
local function eq(got, want, what)
  if got ~= want then
    failed = failed + 1
    io.stderr:write(('%s\n  got:  %s\n  want: %s\n'):format(what, got, want))
  end
end

local users = 'c:id c:email c:"Name"'
local orders = 'c:id c:user_id c:total'
local tables = 't:users t:orders t:audit.log s:audit'
for _, case in ipairs({
  { 'select | from users', '7 ' .. users .. ' t:users KW' },
  { 'select u.| from users u join orders o on o.user_id = u.id', '9 ' .. users },
  { 'select | from users u join orders o', '7 ' .. users .. ' ' .. orders .. ' t:u t:o KW' },
  { 'select o.to| from users u join orders o on o.user_id = u.id', '9 ' .. orders },
  { 'select users.| from users', '13 ' .. users },
  { 'select * from |', '14 ' .. tables },
  { 'select * from users u join |', '27 ' .. tables },
  { 'select * from users, |', '21 ' .. tables },
  { 'select * from users |', '20 KW' },
  { 'select * from users where |', '26 ' .. users .. ' t:users KW' },
  { "select * from users where email = 'a|", 'nil' },
  { '-- select |', 'nil' },
  { '/* select | */', 'nil' },
  { 'update orders set |', '18 ' .. orders .. ' t:orders KW' },
  { 'insert into orders (|', '20 ' .. orders },
  { 'insert into orders (id, |', '24 ' .. orders },
  { 'select * from audit.|', '20 t:log' },
  { 'select l.| from audit.log l', '9 c:at' },
  { 'select count(|) from orders', '13 ' .. orders .. ' t:orders KW' },
  { 'select 1;\nselect | from orders;\nselect * from users;', '7 ' .. orders .. ' t:orders KW' },
  { '|', '0 KW' },
}) do
  eq(at(case[1]), case[2], case[1])
end

-- A buffer's `-- squeal:` header picks its connection; sqlite keeps case unquoted.
eq(at('-- squeal: lite\nselect * from |'), '14 t:Things', 'header picks the connection')
eq(at('-- squeal: lite\nselect | from Things'), '7 c:Id t:Things KW', 'sqlite names unquoted')

-- Keywords follow the case being typed.
vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'SEL' })
local items = c.items(0, 1, 3)
eq(items[1].word, 'SELECT', 'upper case keywords')

-- omnifunc: start column, then matches for what was typed.
vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'select em from users' })
vim.api.nvim_win_set_cursor(0, { 1, 9 })
eq(c.omnifunc(1, ''), 7, 'omnifunc start')
eq(table.concat(vim.tbl_map(function(x) return x.word end, c.omnifunc(0, 'em')), ','), 'email', 'omnifunc matches')

-- No schema for the connection: nothing, and the blink source is off.
c.set_active(vim.NIL)
vim.api.nvim_buf_set_lines(0, 0, -1, false, { 'select ' })
eq(c.items(0, 1, 7), nil, 'no schema')
eq(c.enabled(0), false, 'disabled without a schema')

if failed > 0 then
  io.stderr:write(failed .. ' failed\n')
  os.exit(1)
end
print('ok')
