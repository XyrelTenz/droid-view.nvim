local M = {}

---@class droidview.Config
M.defaults = {
  -- AVD to open, by its id. nil: use the running one, or ask.
  avd = nil, ---@type string?
  max_fps = 60,
  -- After this many seconds without a key, click or focus the picture slows down to
  -- `idle_fps`, until the next one. 0: never.
  idle_after = 60,
  idle_fps = 5,

  window = {
    -- "right" and "left" are panels over the full height of the editor.
    layout = "right", ---@type "right"|"left"|"top"|"bottom"|"float"
    size = 0.35, -- fraction of the editor taken, unless `fit` decides
    fit = true, -- match the width of panels and floats to the device
    -- In a panel, columns on either side of the picture and rows above and below.
    padding = 1,
    padding_y = 1,
    float = { width = 0.8, height = 0.85, border = "rounded" },
  },

  -- The buttons above and below the picture. When there is little room, those at
  -- the end of `center` are dropped first.
  -- Also available: "type", "rotate", "volume_down", "volume_up".
  header = {
    left = { "power" },
    center = {},
    right = { "hide", "close" },
    gap = 6, -- extra columns between the buttons in `center`
    scale = 0.7, -- size of all icons, as a fraction of the line's height
  },
  footer = {
    left = {},
    center = { "back", "home", "recents" },
    right = {},
    gap = 6,
  },

  emulator = {
    -- What lists and starts emulators: `flutter emulators`, Google's Android CLI
    -- (`android emulator`), or the SDK's own `emulator -avd`.
    provider = "flutter", ---@type "flutter"|"android"|"avd"
    sdk = nil, ---@type string? default: $ANDROID_HOME
    gpu = "host", -- passed to `emulator -gpu`; try "swiftshader_indirect" if boot fails
    cold_boot = "ask", ---@type boolean|"ask" whether to skip the saved state
    on_exit = "shutdown", ---@type "shutdown"|"keep" what to do with it when Neovim exits
    args = {}, ---@type string[] extra `emulator` arguments
  },

  input = {
    type_on_click = true, -- clicking the screen also starts sending keys
    release = [[<C-\><C-n>]], -- stop sending keys
  },

  -- Active in the device window while keys are not being sent. A key, a list of
  -- them, or false.
  keymaps = {
    type = "i",
    hide = "q",
    close = "Q",
    reload = "r",
    rotate = "R",
    back = "<BS>",
    home = "gh",
    recents = "gr",
  },

  -- Only needed when detection fails.
  tty = nil, ---@type string? e.g. "/dev/pts/3"
  cell_size = nil, ---@type { [1]: number, [2]: number }? pixels per cell
  bin = nil, ---@type string? path to droidviewd
}

M.options = vim.deepcopy(M.defaults)

local function one_of(...)
  local allowed = { ... }
  return function(v)
    return vim.tbl_contains(allowed, v)
  end, "one of " .. table.concat(vim.tbl_map(tostring, allowed), ", ")
end

function M.setup(opts)
  local o = vim.tbl_deep_extend("force", vim.deepcopy(M.defaults), opts or {})
  vim.validate("window.layout", o.window.layout, one_of("right", "left", "top", "bottom", "float"))
  vim.validate("emulator.provider", o.emulator.provider, one_of("flutter", "android", "avd"))
  vim.validate("emulator.on_exit", o.emulator.on_exit, one_of("shutdown", "keep"))
  vim.validate("emulator.cold_boot", o.emulator.cold_boot, one_of(true, false, "ask"))
  vim.validate("window.size", o.window.size, function(v)
    return type(v) == "number" and v > 0 and v < 1
  end, "a fraction between 0 and 1")
  local function whole(v)
    return type(v) == "number" and v >= 0 and v % 1 == 0
  end
  for _, name in ipairs({ "padding", "padding_y" }) do
    vim.validate("window." .. name, o.window[name], whole, "a whole number")
  end
  for _, bar in ipairs({ "header", "footer" }) do
    vim.validate(bar .. ".gap", o[bar].gap, whole, "a whole number")
  end
  vim.validate("max_fps", o.max_fps, "number")
  vim.validate("idle_after", o.idle_after, function(v)
    return type(v) == "number" and v >= 0
  end, "a number of seconds")
  vim.validate("idle_fps", o.idle_fps, function(v)
    return type(v) == "number" and v > 0
  end, "a number above 0")
  vim.validate("header.scale", o.header.scale, function(v)
    return type(v) == "number" and v > 0 and v <= 1
  end, "a fraction up to 1")
  local names = require("droidview.ui.icons").NAMES
  for _, bar in ipairs({ "header", "footer" }) do
    for _, part in ipairs({ "left", "center", "right" }) do
      vim.validate(bar .. "." .. part, o[bar][part], function(list)
        return vim.iter(list):all(function(name)
          return vim.list_contains(names, name)
        end)
      end, "a list of: " .. table.concat(names, ", "))
    end
  end
  vim.validate("keymaps", o.keymaps, function(maps)
    return vim.iter(maps):all(function(name)
      return vim.list_contains(names, name) or name == "reload" or name == "enter"
    end)
  end, "names of buttons")
  M.options = o
end

return M
