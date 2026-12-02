-- blink.cmp source for squeal.complete: tables, columns and keywords from
-- the connection's schema. squeal.compat.blink registers it for sql
-- buffers inside squeal; blink does the filtering.

local source = {}

function source.new() return setmetatable({}, { __index = source }) end

function source:enabled() return require('squeal.complete').enabled(vim.api.nvim_get_current_buf()) end

function source:get_trigger_characters() return { '.' } end

-- Columns first, then tables and schemas, then keywords.
local ORDER = { column = 1, table = 2, schema = 3, keyword = 4 }

function source:get_completions(ctx, callback)
  local K = require('blink.cmp.types').CompletionItemKind
  local kinds = { column = K.Field, table = K.Class, schema = K.Module, keyword = K.Keyword }
  local items = require('squeal.complete').items(ctx.bufnr, ctx.cursor[1], ctx.cursor[2]) or {}
  local out = {}
  for i, it in ipairs(items) do
    local label = it.abbr or it.word
    out[i] = {
      label = label,
      filterText = label,
      insertText = it.word,
      kind = kinds[it.kind],
      labelDetails = it.menu and { description = it.menu } or nil,
      detail = it.info and (it.info .. (it.menu and (' · ' .. it.menu) or '')) or it.menu,
      sortText = string.format('%d%05d', ORDER[it.kind] or 9, i),
    }
  end
  callback({ items = out, is_incomplete_backward = false, is_incomplete_forward = false })
  return function() end
end

return source
