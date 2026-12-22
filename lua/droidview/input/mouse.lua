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

local function touch(phase, clamp)
  local x, y = screen.locate(clamp)
  if x then
    device.touch(phase, x, y)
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
  held = target
  if target == "screen" then
    touch("down")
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
    touch("move", true)
  elseif held == "edge" then
    vim.schedule(window.drag_edge)
  end
  return held ~= nil
end

local function release()
  local was = held
  held = nil
  if was == "screen" then
    touch("up", true)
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
  held = nil
  vim.on_key(on_key, ns)
end

function M.detach()
  held = nil
  vim.on_key(nil, ns)
end

return M
