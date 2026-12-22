local daemon = require("droidview.daemon")

local M = {}

--- Phone buttons, with the W3C key names the emulator expects.
M.BUTTONS = {
  back = "GoBack",
  home = "GoHome",
  recents = "AppSwitch",
  power = "Power",
  volume_up = "AudioVolumeUp",
  volume_down = "AudioVolumeDown",
  enter = "Enter",
}

---@param name string one of BUTTONS
function M.press(name)
  M.key(M.BUTTONS[name])
end

---@param key string W3C key name
---@param mods string[]? "Control", "Shift", "Alt"
function M.key(key, mods)
  daemon.notify("key", { key = key, mods = mods or {} })
end

---@param text string
function M.text(text)
  if text ~= "" then
    daemon.notify("text", { text = text })
  end
end

--- Coordinates are fractions of the drawable area.
---@param phase "down"|"move"|"up"
function M.touch(phase, x, y)
  daemon.notify("touch", { phase = phase, x = x, y = y })
end

function M.scroll(x, y, dx, dy)
  daemon.notify("scroll", { x = x, y = y, dx = dx, dy = dy })
end

function M.rotate()
  daemon.notify("rotate")
end

return M
