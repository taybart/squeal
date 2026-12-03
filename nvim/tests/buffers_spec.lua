-- squeal.buffers: a buffer's connection, and the mark it adds to snacks'
-- buffer picker. Run by `cargo test` (src/live_tests/complete.rs) as
-- `nvim --headless --clean -l`, with a stand-in for snacks' format module.
package.path = 'nvim/lua/?.lua;nvim/lua/?/init.lua;' .. package.path

local function eq(got, want, what)
  if not vim.deep_equal(got, want) then
    io.stderr:write(('%s:\n  got  %s\n  want %s\n'):format(what, vim.inspect(got), vim.inspect(want)))
    os.exit(1)
  end
end

-- snacks' "buffer" format: nr, " ", flags, " ", then the file name.
local fake = {
  buffer = function(item)
    return { { tostring(item.buf), 'SnacksPickerBufNr' }, { ' ' }, { '%a', 'SnacksPickerBufFlags' }, { ' ' }, { 'file.sql' } }
  end,
}
package.preload['snacks.picker.format'] = function() return fake end

local b = require('squeal.buffers')
local prod = vim.api.nvim_create_buf(true, false)
vim.api.nvim_buf_set_lines(prod, 0, -1, false, { '-- squeal: harmony:prod', 'select 1;' })
local loc = vim.api.nvim_create_buf(true, false)
vim.api.nvim_buf_set_lines(loc, 0, -1, false, { '-- squeal: harmony:local' })
local plain = vim.api.nvim_create_buf(true, false)
vim.api.nvim_buf_set_lines(plain, 0, -1, false, { 'select 1;' })

b.set_connections({ ['harmony:prod'] = { production = true, badge = 'prod' }, ['harmony:local'] = { production = false } })
require('squeal.complete').set_active('harmony:local')
eq(b.connection(prod), { name = 'harmony:prod', production = true, badge = 'prod', connected = false }, 'production pad')
eq(b.connection(loc), { name = 'harmony:local', production = false, connected = true }, 'local pad, connected')
eq(b.connection(plain), nil, 'no header')

local function text(item) return vim.tbl_map(function(s) return s[1] end, fake.buffer(item)) end
eq(fake.buffer({ buf = prod })[5], { 'harmony:prod', 'SquealConnProdIdle' }, 'production, not connected: faded red')
eq(text({ buf = prod }), { tostring(prod), ' ', '%a', ' ', 'harmony:prod', ' ', 'file.sql' }, 'before the file name')
eq(fake.buffer({ buf = loc })[5], { 'harmony:local', 'SquealConn' }, 'the connected one')
require('squeal.complete').set_active('harmony:prod')
eq(fake.buffer({ buf = prod })[5], { 'harmony:prod', 'SquealConnProd' }, 'production, connected')
eq(fake.buffer({ buf = loc })[5], { 'harmony:local', 'SquealConnIdle' }, 'not connected: faded')
eq(vim.api.nvim_get_hl(0, { name = 'SquealConnIdle' }).link, 'Comment', 'faded is Comment')
eq(#fake.buffer({ buf = plain }), 5, 'no header: untouched')
-- Settings reloading doesn't wrap it twice.
b.set_connections({ ['harmony:prod'] = { production = true } })
eq(#fake.buffer({ buf = prod }), 7, 'wrapped once')

-- Unsaved grid edits, after the connection.
b.set_edits({ [prod] = 3, [plain] = 1 })
eq(text({ buf = prod }), { tostring(prod), ' ', '%a', ' ', 'harmony:prod', ' ', '● 3 edits', ' ', 'file.sql' }, 'edits')
eq(fake.buffer({ buf = plain })[5], { '● 1 edit', 'DiagnosticWarn' }, 'edits without a connection')
eq(b.edits(loc), 0, 'none')
b.set_edits({})
eq(#fake.buffer({ buf = plain }), 5, 'edits saved: untouched again')

-- squeal's own files by name instead of path.
local root = vim.fn.tempname()
require('squeal.scratch').dir = root .. '/scratch'
require('squeal.scripts').dir = root .. '/scripts'
vim.fn.mkdir(root .. '/scratch', 'p')
vim.fn.mkdir(root .. '/scripts/harmony', 'p')
vim.api.nvim_buf_set_name(prod, root .. '/scratch/harmony_prod-1.sql')
eq(text({ buf = prod }), { tostring(prod), ' ', '%a', ' ', 'harmony:prod', ' ', 'scratch' }, 'a scratch pad')
local saved = vim.api.nvim_create_buf(true, false)
vim.api.nvim_buf_set_name(saved, root .. '/scripts/harmony/give gold.sql')
eq(text({ buf = saved }), { tostring(saved), ' ', '%a', ' ', 'give gold', ' ', 'harmony saved' }, 'a saved query')
local top = vim.api.nvim_create_buf(true, false)
vim.api.nvim_buf_set_name(top, root .. '/scripts/counts.sql')
eq(text({ buf = top }), { tostring(top), ' ', '%a', ' ', 'counts', ' saved' }, 'a top-level one')

-- A buffer restored but never visited isn't loaded: its header's read from the file.
local path = root .. '/scratch/harmony_local-2.sql'
vim.fn.writefile({ '-- squeal: harmony:local', 'select 1;' }, path)
local unloaded = vim.fn.bufadd(path)
vim.bo[unloaded].buflisted = true
eq(vim.api.nvim_buf_is_loaded(unloaded), false, 'not loaded')
eq(b.connection(unloaded).name, 'harmony:local', 'header from disk')
eq(text({ buf = unloaded }), { tostring(unloaded), ' ', '%a', ' ', 'harmony:local', ' ', 'scratch' }, 'named in the picker')
