-- Button icons, drawn as small images: a glyph can be no larger than the text.
-- They are placed like the picture, by Unicode placeholders in the toolbar.
local diacritics = require("droidview.ui.diacritics")

local M = {}

local api = vim.api
local PLACEHOLDER = "\u{10EEEE}"
M.COLS = 3
--- Half the thickness of a line, where an icon spans -1..1.
local LINE = 0.1

-- Signed distances from a point to a shape; negative is inside.

local function segment(x, y, ax, ay, bx, by)
  local dx, dy = bx - ax, by - ay
  local t = math.max(0, math.min(1, ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)))
  return math.sqrt((x - ax - t * dx) ^ 2 + (y - ay - t * dy) ^ 2) - LINE
end

local function box(x, y, half_width, half_height, radius)
  local qx, qy = math.abs(x) - half_width + radius, math.abs(y) - half_height + radius
  return math.sqrt(math.max(qx, 0) ^ 2 + math.max(qy, 0) ^ 2) + math.min(math.max(qx, qy), 0) - radius
end

local function polygon(x, y, points)
  local distance, sign = math.huge, 1
  for i = 1, #points do
    local a, b = points[i], points[i % #points + 1]
    distance = math.min(distance, segment(x, y, a[1], a[2], b[1], b[2]) + LINE)
    if (a[2] > y) ~= (b[2] > y) and x < (b[1] - a[1]) * (y - a[2]) / (b[2] - a[2]) + a[1] then
      sign = -sign
    end
  end
  return sign * distance
end

local function outline(distance)
  return math.abs(distance) - LINE
end

local function ring(x, y, radius)
  return outline(math.sqrt(x * x + y * y) - radius)
end

local function speaker(x, y)
  return polygon(x, y, { { -0.95, -0.3 }, { -0.55, -0.3 }, { -0.05, -0.75 }, { -0.05, 0.75 }, { -0.55, 0.3 }, { -0.95, 0.3 } })
end

---@type table<string, fun(x: number, y: number): number>
local SHAPES = {
  back = function(x, y)
    return outline(polygon(x, y, { { -0.75, 0 }, { 0.5, -0.72 }, { 0.5, 0.72 } }) - 0.08)
  end,
  home = function(x, y)
    return ring(x, y, 0.76)
  end,
  recents = function(x, y)
    return outline(box(x, y, 0.7, 0.7, 0.14))
  end,
  power = function(x, y)
    -- A ring, open at the top.
    local arc = (y < 0 and math.abs(x) < -y * 0.75) and math.huge or ring(x, y - 0.04, 0.74)
    return math.min(arc, segment(x, y, 0, -0.78, 0, -0.05))
  end,
  hide = function(x, y)
    return segment(x, y, -0.65, 0, 0.65, 0)
  end,
  close = function(x, y)
    return math.min(segment(x, y, -0.58, -0.58, 0.58, 0.58), segment(x, y, -0.58, 0.58, 0.58, -0.58))
  end,
  type = function(x, y)
    local distance = math.min(outline(box(x, y, 0.95, 0.65, 0.15)), segment(x, y, -0.35, 0.28, 0.35, 0.28))
    for i = -1, 1 do
      distance = math.min(distance, box(x - i * 0.42, y + 0.2, 0.11, 0.11, 0.03))
    end
    return distance
  end,
  rotate = function(x, y)
    local arc = (x > 0 and y < 0 and y > -x * 1.6) and math.huge or ring(x, y, 0.7)
    return math.min(arc, polygon(x, y, { { 0.1, -1 }, { 0.75, -0.62 }, { 0.1, -0.25 } }))
  end,
  volume_down = function(x, y)
    return math.min(speaker(x, y), segment(x, y, 0.3, 0, 0.9, 0))
  end,
  volume_up = function(x, y)
    return math.min(speaker(x, y), segment(x, y, 0.3, 0, 0.9, 0), segment(x, y, 0.6, -0.3, 0.6, 0.3))
  end,
}

M.NAMES = vim.tbl_keys(SHAPES)
table.sort(M.NAMES)

--- 24 bits, as they travel in a foreground colour. The picture's id is below
--- 0x800000.
local ids = {} ---@type table<string, integer>
for i, name in ipairs(M.NAMES) do
  ids[name] = 0x800000 + bit.band(vim.uv.os_getpid(), 0x7FFFF) * 16 + i
end

local sent = {} ---@type table<string, string> what the terminal holds, by name
local rendered = {} ---@type table<string, string> base64, by the same description

local function render(name, width, height, radius, rgb)
  local shape, pixels = SHAPES[name], {}
  for row = 0, height - 1 do
    for col = 0, width - 1 do
      local distance = shape((col + 0.5 - width / 2) / radius, (row + 0.5 - height / 2) / radius) * radius
      -- Fading over one pixel smooths the outline.
      pixels[#pixels + 1] = rgb .. string.char(math.floor(math.max(0, math.min(1, 0.5 - distance)) * 255))
    end
  end
  return table.concat(pixels)
end

--- Have the terminal hold an icon, unless it already does.
---@param name string
---@param cell { [1]: number, [2]: number } pixels
---@param scale number fraction of the line's height
---@param colour integer
function M.load(name, cell, scale, colour)
  local width, height = math.floor(M.COLS * cell[1] + 0.5), math.floor(cell[2] + 0.5)
  local radius = math.min(width, height * scale) / 2
  local key = ("%s %d %d %.2f %d"):format(name, width, height, radius, colour)
  if sent[name] == key then
    return
  end
  sent[name] = key
  if not rendered[key] then
    local rgb = string.char(bit.rshift(colour, 16), bit.band(bit.rshift(colour, 8), 255), bit.band(colour, 255))
    rendered[key] = vim.base64.encode(render(name, width, height, radius, rgb))
  end
  local data = rendered[key]
  local control = ("a=T,U=1,q=2,f=32,s=%d,v=%d,i=%d,p=1,c=%d,r=1,"):format(width, height, ids[name], M.COLS)
  local parts = {}
  -- The protocol takes at most 4096 bytes at a time.
  for from = 1, #data, 4096 do
    local more = from + 4096 <= #data and 1 or 0
    parts[#parts + 1] = ("\27_G%sm=%d;%s\27\\"):format(from == 1 and control or "q=2,", more, data:sub(from, from + 4095))
  end
  api.nvim_ui_send(table.concat(parts))
end

function M.text(name)
  local cell = PLACEHOLDER .. diacritics[1]
  return cell .. table.concat(diacritics, cell, 1, M.COLS)
end

--- Highlight group that makes text() show the icon.
function M.group(name)
  return "DroidViewIcon_" .. name
end

function M.highlight()
  for name, id in pairs(ids) do
    api.nvim_set_hl(0, M.group(name), { fg = id, nocombine = true })
  end
end

--- The terminal may have dropped its images: send them again when next needed.
function M.invalidate()
  sent = {}
end

function M.unload()
  local parts = {}
  for name in pairs(sent) do
    parts[#parts + 1] = ("\27_Ga=d,d=I,q=2,i=%d\27\\"):format(ids[name])
  end
  sent, rendered = {}, {}
  if #parts > 0 then
    api.nvim_ui_send(table.concat(parts))
  end
end

return M
