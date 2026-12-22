-- The buttons: a header above the picture and a footer below it.
--
-- Clicks are matched by position rather than with `%@` regions: Neovim takes any
-- click on the first screen line for one on the tabline.
local config = require("droidview.config")
local icons = require("droidview.ui.icons")
local window = require("droidview.ui.window")

local M = {}

local api = vim.api
local ns = api.nvim_create_namespace("droidview.toolbar")
-- An icon and a blank on either side.
local CELLS = icons.COLS + 2

local drawn ---@type string? what the winbar currently shows
local hits = { header = {}, footer = {} } ---@type table<"header"|"footer", { col: integer, name: string }[]>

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

---@param bar { left: string[], center: string[], right: string[], gap: integer }
local function place(bar)
  local area = window.area()
  local right = take(bar.right, area.cols)
  local right_from = area.cols - #right * CELLS
  local left = take(bar.left, right_from)
  local left_width = #left * CELLS
  local center = take(bar.center, right_from - left_width)
  -- The gap gives way before any button does.
  local spare = right_from - left_width - #center * CELLS
  local gap = math.min(bar.gap, math.floor(spare / math.max(1, #center - 1)))
  local center_width = #center * CELLS + math.max(0, #center - 1) * gap
  -- Centred on the picture, unless that would run into the buttons at the sides.
  local center_from = math.floor((area.cols - center_width) / 2)
  center_from = math.max(left_width, math.min(center_from, right_from - center_width))
  local placed = {}
  local function put(names, from, step)
    for i, name in ipairs(names) do
      placed[#placed + 1] = { col = area.col + from + (i - 1) * step, name = name }
    end
  end
  put(left, 0, CELLS)
  put(center, center_from, CELLS + gap)
  put(right, right_from, CELLS)
  return placed
end

---@return { [1]: string, [2]: string }[]
local function chunks(placed)
  local result, col = {}, 0
  for _, button in ipairs(placed) do
    result[#result + 1] = { (" "):rep(button.col + 1 - col), "Normal" }
    result[#result + 1] = { icons.text(button.name), icons.group(button.name) }
    col = button.col + 1 + icons.COLS
  end
  return result
end

---@param typing boolean
---@param cell { [1]: number, [2]: number }? size of a terminal cell in pixels
function M.draw(typing, cell)
  if not (cell and window.is_open()) then
    return
  end
  local o = config.options
  hits = { header = place(o.header), footer = place(o.footer) }
  for _, placed in pairs(hits) do
    for _, button in ipairs(placed) do
      icons.load(button.name, cell, o.header.scale, colour(button.name, typing))
    end
  end

  local parts = {}
  for _, chunk in ipairs(chunks(hits.header)) do
    parts[#parts + 1] = ("%%#%s#%s"):format(chunk[2], chunk[1])
  end
  local bar = table.concat(parts) .. "%#Normal#"
  if bar ~= drawn then
    drawn = bar
    vim.wo[window.win][0].winbar = bar
  end

  local line = window.footer_line()
  if line and line < api.nvim_buf_line_count(window.buf) then
    api.nvim_buf_set_extmark(window.buf, ns, line, 0, {
      id = 1,
      virt_text = chunks(hits.footer),
      virt_text_pos = "overlay",
    })
  end
end

function M.reset()
  drawn, hits = nil, { header = {}, footer = {} }
end

---@param bar "header"|"footer"
---@param col integer zero-based
function M.at(bar, col)
  for _, button in ipairs(hits[bar]) do
    if col >= button.col and col < button.col + CELLS then
      return button.name
    end
  end
end

return M
