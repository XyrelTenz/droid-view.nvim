-- Everything a header button or key mapping can do, by name.
local device = require("droidview.device")

local M = {
  hide = function()
    require("droidview.session").hide()
  end,
  close = function()
    require("droidview.session").close()
  end,
  reload = function()
    require("droidview.session").reload()
  end,
  rotate = device.rotate,
  type = function()
    require("droidview.input.keyboard").toggle()
  end,
}

for name in pairs(device.BUTTONS) do
  M[name] = function()
    device.press(name)
  end
end

return M
