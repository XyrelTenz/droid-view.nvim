-- Mouse input for the device window. It sees every key before Neovim acts on it,
-- so the mouse works from any window and mode without global mappings.
local actions = require("droidview.actions")
local config = require("droidview.config")
local device = require("droidview.device")
local keyboard = require("droidview.input.keyboard")
local screen = require("droidview.ui.screen")
local toolbar = require("droidview.ui.toolbar")
local window = require("droidview.ui.window")

local M = {}

local ns = vim.api.nvim_create_namespace("droidview.mouse")
--- What the left button went down on, until it is released.
local held ---@type "header"|"footer"|"edge"|"padding"|"screen"|nil

--- Where the finger went down, until it moves away from there.
local tap ---@type { x: number, y: number, col: integer, row: integer }?

--- Neovim reports the mouse in whole cells, and one cell can be further than
--- Android lets a finger move in a tap. A click that slips over the edge of its
--- cell would thus become a swipe, so the next cell still counts as the same spot.
local function is_tap()
  local pos = vim.fn.getmousepos()
  if tap and (math.abs(pos.screencol - tap.col) > 1 or math.abs(pos.screenrow - tap.row) > 1) then
    tap = nil
  end
  return tap ~= nil
end

local function finger_down()
  local x, y = screen.locate()
  if x then
    local pos = vim.fn.getmousepos()
    tap = { x = x, y = y, col = pos.screencol, row = pos.screenrow }
    device.touch("down", x, y)
  end
end

local function finger_move()
  if not is_tap() then
    local x, y = screen.locate(true)
    if x then
      device.touch("move", x, y)
    end
  end
end

local function finger_up()
  local x, y = screen.locate(true)
  if is_tap() then
    x, y = tap.x, tap.y
  end
  tap = nil
  if x then
    device.touch("up", x, y)
  end
end

local function focus()
  if vim.api.nvim_get_mode().mode:find("^[iR]") then
    vim.cmd.stopinsert()
  end
  window.focus()
end

local function press()
  local target, col = window.hit()
  held, tap = target, nil
  if target == "screen" then
    finger_down()
    vim.schedule(function()
      focus()
      if config.options.input.type_on_click then
        keyboard.capture(true)
      end
    end)
  elseif target == "header" or target == "footer" then
    vim.schedule(actions[toolbar.at(target, col)] or focus)
  end
  return target ~= nil
end

local function drag()
  if held == "screen" then
    finger_move()
  elseif held == "edge" then
    vim.schedule(window.drag_edge)
  end
  return held ~= nil
end

local function release()
  local was = held
  held = nil
  if was == "screen" then
    finger_up()
  end
  return was ~= nil
end

local function over_window()
  return window.hit() ~= nil
end

local function button(name)
  return function()
    local target = window.hit()
    if target == "screen" then
      device.press(name)
    end
    return target ~= nil
  end
end

local function scroll(dx, dy)
  return function()
    local x, y = screen.locate()
    if x then
      device.scroll(x, y, dx, dy)
    end
    return over_window()
  end
end

--- Handlers return true to swallow the event.
local HANDLERS = {
  LeftMouse = press,
  LeftDrag = drag,
  LeftRelease = release,
  ScrollWheelUp = scroll(0, 1),
  ScrollWheelDown = scroll(0, -1),
  ScrollWheelLeft = scroll(1, 0),
  ScrollWheelRight = scroll(-1, 0),
  -- As in scrcpy and the emulator: right is back, middle is home.
  RightMouse = button("back"),
  RightDrag = over_window,
  RightRelease = over_window,
  MiddleMouse = button("home"),
  MiddleDrag = over_window,
  MiddleRelease = over_window,
}

--- The same by raw key code, so that typing costs one table lookup per key.
--- "2-" to "4-" are the later clicks of a double click and so on.
local by_code = {}
for name, handler in pairs(HANDLERS) do
  for _, count in ipairs({ "", "2-", "3-", "4-" }) do
    by_code[vim.keycode("<" .. count .. name .. ">")] = handler
  end
end

local function on_key(key)
  local handler = by_code[key]
  if handler and (held or window.is_visible()) and handler() then
    return ""
  end
end

function M.attach()
  held, tap = nil, nil
  vim.on_key(on_key, ns)
end

function M.detach()
  held, tap = nil, nil
  vim.on_key(nil, ns)
end

return M
