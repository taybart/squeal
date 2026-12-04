-- squeal.ask's prompt building and reply cleanup, run by `cargo test`
-- (src/live_tests/complete.rs) as `nvim --headless --clean -l`.
package.path = 'nvim/lua/?.lua;nvim/lua/?/init.lua;' .. package.path
local c = require('squeal.complete')
local ask = require('squeal.ask')
c.set_schema('db', 'postgres', {
  { schema = 'public', name = 'users', label = 'users', columns = { { 'id', 'int8' }, { 'email', 'text' } } },
  { schema = 'audit', name = 'log', label = 'audit.log', columns = { { 'at', 'timestamptz' } } },
})
local s = c.schemas.db

local function eq(got, want, what)
  if got ~= want then
    io.stderr:write(('%s:\n  got  %s\n  want %s\n'):format(what, vim.inspect(got), vim.inspect(want)))
    os.exit(1)
  end
end

eq(ask.schema_text(s), 'users(id int8, email text)\naudit.log(at timestamptz)', 'full schema')
eq(ask.schema_text(s, 'count the users', 10),
  'users(id int8, email text)\n-- other tables (columns not shown): audit.log', 'trimmed to named tables')
eq(ask.schema_text(nil), nil, 'no schema')

local m = ask.messages('count users', s)
eq(#m, 2, 'two messages')
eq(m[1].content:find('PostgreSQL', 1, true) ~= nil, true, 'dialect in system prompt')
eq(m[1].content:find('audit.log(at timestamptz)', 1, true) ~= nil, true, 'schema in system prompt')
eq(m[2].content, 'count users', 'plain request')
eq(m[1].content:find('{name:type}', 1, true) ~= nil, true, 'variable syntax in system prompt')
eq(m[1].content:find("not '{user}'", 1, true) ~= nil, true, 'variables go in unquoted')
eq(m[1].content:find('[[AND c.name = {channel}]]', 1, true) ~= nil, true, 'optional blocks in system prompt')
eq(m[1].content:find('{@name}', 1, true) ~= nil, true, 'connection values in system prompt')
eq(m[1].content:find('{else}', 1, true) ~= nil, true, 'else blocks in system prompt')
m = ask.messages('only gmail', s, 'select * from users')
eq(m[2].content:find('Change this query:\nselect * from users', 1, true) ~= nil, true, 'selection sent')
m = ask.messages('x', nil)
eq(m[1].content:find('No schema is loaded', 1, true) ~= nil, true, 'no schema note')

eq(ask.clean('  select 1;\n'), 'select 1;', 'trim')
eq(ask.clean('<think>hmm</think>\nselect 1;'), 'select 1;', 'think block')
eq(ask.clean('Here:\n```sql\nselect 1\nfrom t;\n```\nok'), 'select 1\nfrom t;', 'fenced')
eq(ask.clean('```\nselect 1;```'), 'select 1;', 'bare fence')
