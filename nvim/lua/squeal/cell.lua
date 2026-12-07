-- A grid cell's value in a floating buffer (`E` in the results grid, or a
-- multi-line value). `:w` sends it back to the grid; an empty id opens it
-- read-only. It closes like squeal's fields, keeping a changed value:
-- `<Esc>` in normal mode, leaving its window (a click elsewhere in the
-- editor), or squeal's `close()` on a click in a pane. `:q!` discards.

local M = {}

-- { win, buf, id } of the open one.
local cur

local function finish(keep)
  local c = cur
  if not c then return end
  cur = nil
  if keep and c.id ~= '' and vim.api.nvim_buf_is_valid(c.buf) and vim.bo[c.buf].modified then
    require('squeal').notify({ sub = 'cell', args = { c.id }, lines = vim.api.nvim_buf_get_lines(c.buf, 0, -1, false) })
  end
  if vim.api.nvim_get_current_win() == c.win then vim.cmd('stopinsert') end
  if vim.api.nvim_win_is_valid(c.win) then pcall(vim.api.nvim_win_close, c.win, true) end
end

--- Close it, keeping a changed value (squeal calls this on a pane click).
function M.close() finish(true) end

function M.is_open() return cur ~= nil end

function M.open(id, text, ft, title)
  finish(true)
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
  local win = vim.api.nvim_open_win(buf, true, {
    relative = 'editor', width = width, height = height,
    row = math.floor((vim.o.lines - height) / 2) - 1, col = math.floor((vim.o.columns - width) / 2),
    border = 'rounded', title = ' ' .. title .. ' ', title_pos = 'center',
    footer = id == '' and ' esc close ' or ' esc done · :q! discard ', footer_pos = 'right',
  })
  -- JSON (squeal pretty-prints it) folds by structure: `zc`/`zo`, `zM`/`zR`.
  -- A long value starts folded one level down, one line per element.
  if ft == 'json' and pcall(vim.treesitter.start, buf, 'json') then
    vim.wo[win].foldmethod = 'expr'
    vim.wo[win].foldexpr = 'v:lua.vim.treesitter.foldexpr()'
    vim.wo[win].foldenable = true
    vim.wo[win].foldlevel = #lines > height and 1 or 99
  end
  local c = { win = win, buf = buf, id = id }
  cur = c
  vim.keymap.set('n', '<Esc>', M.close, { buffer = buf, nowait = true, desc = 'squeal: done with the value' })
  -- Left for another window (a click in the editor): done, keeping it. If
  -- the window's gone by then it was closed on purpose (`:q!`, or `:wq`
  -- after writing it): nothing to keep.
  vim.api.nvim_create_autocmd('WinLeave', {
    buffer = buf,
    once = true,
    callback = function()
      vim.schedule(function()
        if cur ~= c then return end
        if vim.api.nvim_win_is_valid(c.win) then
          finish(true)
        else
          cur = nil
        end
      end)
    end,
  })
end

return M
