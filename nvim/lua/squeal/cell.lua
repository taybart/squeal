-- A grid cell's value in a floating buffer (`E` in the results grid). `:w`
-- sends it back to the grid; an empty id opens it read-only.

local M = {}

function M.open(id, text, ft, title)
  local lines = vim.split(text, '\n', { plain = true })
  local name = 'squeal://cell/' .. (id ~= '' and id or 'view')
  local old = vim.fn.bufnr(name)
  if old ~= -1 then vim.api.nvim_buf_delete(old, { force = true }) end
  local buf = vim.api.nvim_create_buf(false, true)
  vim.api.nvim_buf_set_name(buf, name)
  vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines)
  vim.bo[buf].bufhidden = 'wipe'
  if ft ~= '' then vim.bo[buf].filetype = ft end
  if id == '' then
    vim.bo[buf].modifiable = false
  else
    vim.bo[buf].buftype = 'acwrite'
    vim.bo[buf].modified = false
    vim.api.nvim_create_autocmd('BufWriteCmd', {
      buffer = buf,
      callback = function()
        require('squeal').notify({ sub = 'cell', args = { id }, lines = vim.api.nvim_buf_get_lines(buf, 0, -1, false) })
        vim.bo[buf].modified = false
      end,
    })
  end
  local width = 40
  for _, l in ipairs(lines) do width = math.max(width, vim.fn.strdisplaywidth(l) + 2) end
  width = math.min(width, math.floor(vim.o.columns * 0.8))
  local height = math.min(math.max(3, #lines), math.floor(vim.o.lines * 0.6))
  vim.api.nvim_open_win(buf, true, {
    relative = 'editor', width = width, height = height,
    row = math.floor((vim.o.lines - height) / 2) - 1, col = math.floor((vim.o.columns - width) / 2),
    border = 'rounded', title = ' ' .. title .. ' ', title_pos = 'center',
  })
end

return M
