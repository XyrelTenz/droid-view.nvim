-- The toolbar above the picture.
--
-- Clicks are matched by position rather than with `%@` regions: Neovim takes any
-- click on the first screen line for one on the tabline.
local config = require("droidview.config")
local icons = require("droidview.ui.icons")
local window = require("droidview.ui.window")

local M = {}

local api = vim.api
-- An icon and a blank on either side.
local CELLS = icons.COLS + 2

local drawn ---@type string? what the winbar currently shows
local hits = {} ---@type { from: integer, to: integer, name: string }[]

local function colour(name, typing)
  -- The colour is what tells typing from idle.
  local group = name == "close" and "Close" or typing and "ButtonTyping" or "Button"
  local fg = api.nvim_get_hl(0, { name = "DroidView" .. group, link = false }).fg
  return fg or api.nvim_get_hl(0, { name = "Normal" }).fg or (vim.o.background == "dark" and 0xDDDDDD or 0x333333)
end

local function take(names, space)
  return vim.list_slice(names, 1, math.floor(space / CELLS))
end

--- (Re)define the colours, which a new colorscheme clears.
function M.highlight()
  for name, link in pairs({ Button = "Normal", ButtonTyping = "DiagnosticOk", Close = "DiagnosticError" }) do
    api.nvim_set_hl(0, "DroidView" .. name, { link = link, default = true })
  end
  icons.highlight()
end

---@param typing boolean
---@param cell { [1]: number, [2]: number }? size of a terminal cell in pixels
function M.draw(typing, cell)
  if not (cell and window.is_open()) then
    return
  end
  local h, area = config.options.header, window.area()
  local right = take(h.right, area.cols)
  local right_width = #right * CELLS
  local center = take(h.center, area.cols - right_width)
  local center_width = #center * CELLS
  local right_from = area.cols - right_width
  -- Centred on the picture, unless that would run into the right-hand ones.
  local center_from = math.min(math.floor((area.cols - center_width) / 2), right_from - center_width)

  local parts, col = {}, 0
  hits = {}
  local function put(names, from)
    from = area.col + from
    parts[#parts + 1] = "%#Normal#" .. (" "):rep(from - col)
    col = from
    for _, name in ipairs(names) do
      icons.load(name, cell, h.scale, colour(name, typing))
      parts[#parts + 1] = "%#Normal# " .. icons.text(name) .. "%#Normal# "
      hits[#hits + 1] = { from = col, to = col + CELLS, name = name }
      col = col + CELLS
    end
  end
  put(center, center_from)
  put(right, right_from)
  local bar = table.concat(parts)
  if bar ~= drawn then
    drawn = bar
    vim.wo[window.win][0].winbar = bar
  end
end

function M.reset()
  drawn, hits = nil, {}
end

---@param col integer zero-based
function M.at(col)
  for _, hit in ipairs(hits) do
    if col >= hit.from and col < hit.to then
      return hit.name
    end
  end
end

return M
