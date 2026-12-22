-- Public API. Everything else loads on first use.
local M = setmetatable({}, {
  __index = function(_, key)
    if key == "serial" then -- Of the connected emulator, e.g. for `flutter run -d`.
      return require("droidview.session").serial
    end
  end,
})

--- Optional: the defaults work without calling this.
---@param opts droidview.Config?
function M.setup(opts)
  require("droidview.config").setup(opts)
end

--- Show an emulator, starting it first if needed.
---@param name string? AVD id; default: the current or configured one, or ask
---@param cold boolean? cold boot or not; default: `emulator.cold_boot`
function M.open(name, cold)
  require("droidview.session").open(name, cold)
end

--- Show or hide the emulator, or the loading popup while it starts.
function M.toggle()
  require("droidview.session").toggle()
end

--- Hide the window and keep the emulator running.
function M.hide()
  require("droidview.session").hide()
end

--- Close the window and shut the emulator down, or cancel its launch. One that
--- was not started from here is left running.
function M.close()
  require("droidview.session").close()
end

--- Repaint, should the terminal have lost the picture.
function M.reload()
  require("droidview.session").reload()
end

--- Switch between portrait and landscape.
function M.rotate()
  require("droidview.device").rotate()
end

--- Press a phone button; see `require("droidview.device").BUTTONS`.
---@param name string
function M.press(name)
  local device = require("droidview.device")
  if device.BUTTONS[name] then
    device.press(name)
  else
    require("droidview.session").notify("unknown button: " .. tostring(name), vim.log.levels.ERROR)
  end
end

--- Counters of the current stream (blocking).
---@return table?
function M.stats()
  return require("droidview.daemon").request("stats")
end

return M
