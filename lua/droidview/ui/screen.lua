-- The picture: cells holding Kitty Unicode placeholders. The terminal paints the
-- image over them, so Neovim's own drawing decides what is visible, including
-- below floats.
local diacritics = require("droidview.ui.diacritics")
local window = require("droidview.ui.window")

local M = {}

local api = vim.api
local ns = api.nvim_create_namespace("droidview")
local PLACEHOLDER = "\u{10EEEE}"

---@class droidview.Grid: droidview.Shape
---@field image_id integer
---@field cols integer
---@field rows integer
---@field col integer offset within the drawable area
---@field row integer

local grid ---@type droidview.Grid?

function M.shape()
  return grid
end

function M.image_id()
  return grid and grid.image_id
end

function M.is_live()
  return grid ~= nil and window.is_visible()
end

--- The image id travels in the foreground colour, hence `termguicolors`.
function M.highlight()
  if grid then
    api.nvim_set_hl(0, "DroidViewImage", { fg = grid.image_id, nocombine = true })
  end
end

--- Fill the buffer with the picture's cells, and blanks for the rest.
function M.draw()
  if not window.is_open() then
    return
  end
  local lines = {}
  for row = 1, vim.fn.getwininfo(window.win)[1].height do
    lines[row] = ""
  end
  local area, first = window.area(), 0
  if grid then
    first = area.row + grid.row
    local pad = (" "):rep(area.col + grid.col)
    for row = 1, grid.rows do
      -- Naming row and column in every cell, not just the first of a line, keeps
      -- the picture intact when a float covers part of it.
      local cell = PLACEHOLDER .. diacritics[row]
      lines[first + row] = pad .. cell .. table.concat(diacritics, cell, 1, grid.cols)
    end
  end
  local buf = window.buf
  vim.bo[buf].modifiable = true
  api.nvim_buf_clear_namespace(buf, ns, 0, -1)
  api.nvim_buf_set_lines(buf, 0, -1, false, lines)
  vim.bo[buf].modifiable = false
  if grid then
    local last = first + grid.rows
    api.nvim_buf_set_extmark(buf, ns, first, 0, {
      end_row = last - 1,
      end_col = #lines[last],
      hl_group = "DroidViewImage",
    })
  end
  api.nvim_win_call(window.win, function()
    vim.fn.winrestview({ topline = 1, leftcol = 0, lnum = 1, col = 0 })
  end)
end

---@param new droidview.Grid
function M.set(new)
  local recolour = not grid or grid.image_id ~= new.image_id
  grid = new
  if recolour then
    M.highlight()
  end
  M.draw()
end

function M.reset()
  grid = nil
end

--- Mouse position as fractions of the drawable area. Outside it: nil, unless
--- `clamp` is set.
---@param clamp boolean?
---@return number? x, number? y
function M.locate(clamp)
  if not M.is_live() then
    return
  end
  local origin = vim.fn.screenpos(window.win, 1, 1)
  if origin.row == 0 or not (clamp or window.hit() == "screen") then
    return
  end
  local pos, area = vim.fn.getmousepos(), window.area()
  -- The centre of the cell is the best guess at where the pointer is.
  local x = (pos.screencol - origin.col - area.col + 0.5) / area.cols
  local y = (pos.screenrow - origin.row - area.row + 0.5) / area.rows
  if clamp then
    return math.max(0, math.min(1, x)), math.max(0, math.min(1, y))
  end
  if x > 0 and x < 1 and y > 0 and y < 1 then
    return x, y
  end
end

return M
