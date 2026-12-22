-- Keyboard input for the device window. Like a terminal buffer it has two modes:
-- typing, where keys go to the phone, and idle, where they control the panel.
local config = require("droidview.config")
local device = require("droidview.device")
local screen = require("droidview.ui.screen")
local window = require("droidview.ui.window")

local M = {}

local ns = vim.api.nvim_create_namespace("droidview.keyboard")
local typing = false
local mapped = {} ---@type string[]
local original_paste ---@type function?
local our_paste ---@type function?
local on_change = function() end

local SPECIAL = {
  ["<CR>"] = "Enter",
  ["<BS>"] = "Backspace",
  ["<Tab>"] = "Tab",
  ["<Esc>"] = "GoBack",
  ["<Del>"] = "Delete",
  ["<Up>"] = "ArrowUp",
  ["<Down>"] = "ArrowDown",
  ["<Left>"] = "ArrowLeft",
  ["<Right>"] = "ArrowRight",
  ["<Home>"] = "Home",
  ["<End>"] = "End",
  ["<PageUp>"] = "PageUp",
  ["<PageDown>"] = "PageDown",
}
for n = 1, 12 do
  SPECIAL[("<F%d>"):format(n)] = "F" .. n
end
local MODIFIERS = { S = "Shift", C = "Control", M = "Alt" }
local ESCAPED = { [" "] = "<Space>", ["<"] = "<lt>", ["|"] = "<Bar>", ["\\"] = "<Bslash>" }

---@param lhs string|string[]
local function map(lhs, fn)
  vim.keymap.set("n", lhs, fn, { buf = window.buf, nowait = true, silent = true })
  vim.list_extend(mapped, type(lhs) == "table" and lhs or { lhs })
end

--- Buffer-local and nowait, so the user's leader and other mappings stay out of
--- the way.
local function map_typing()
  for byte = 32, 126 do
    local char = string.char(byte)
    map(ESCAPED[char] or char, function()
      device.text(char)
    end)
  end
  for byte = ("a"):byte(), ("z"):byte() do
    local char = string.char(byte)
    map("<C-" .. char .. ">", function()
      device.key(char, { "Control" })
    end)
  end
  for lhs, key in pairs(SPECIAL) do
    map(lhs, function()
      device.key(key)
    end)
    for prefix, mod in pairs(MODIFIERS) do
      map("<" .. prefix .. "-" .. lhs:sub(2), function()
        device.key(key == "GoBack" and "Escape" or key, { mod })
      end)
    end
  end
  map(config.options.input.release, function()
    M.capture(false)
  end)
end

local function map_idle()
  local actions = require("droidview.actions")
  for name, lhs in pairs(config.options.keymaps) do
    if lhs then
      map(lhs, actions[name])
    end
  end
end

--- Characters beyond ASCII, which have no mapping.
local function on_key(key)
  if key ~= "" and key:byte() >= 0xC2 and window.is_focused() then
    device.text(key)
    return ""
  end
end

local function set_mode(on)
  if #mapped > 0 then
    vim.keymap.del("n", mapped, { buf = window.buf })
  end
  mapped, typing = {}, on
  if on then
    map_typing()
  else
    map_idle()
  end
  vim.on_key(on and on_key or nil, ns)
  on_change()
end

---@param on boolean
function M.capture(on)
  if window.buf and on ~= typing and (not on or screen.is_live()) then
    set_mode(on)
  end
end

function M.toggle()
  if not typing then
    window.focus()
  end
  M.capture(not typing)
end

function M.is_typing()
  return typing
end

local function paste_hook()
  local chunks = {}
  return function(lines, phase)
    if not (window.is_focused() and screen.is_live()) then
      return original_paste(lines, phase)
    end
    -- Phases: -1 all at once, 1 first, 2 middle, 3 last. Chunks may split lines.
    if phase == -1 or phase == 1 then
      chunks = {}
    end
    chunks[#chunks + 1] = table.concat(lines, "\n")
    if phase == -1 or phase == 3 then
      device.text(table.concat(chunks))
    end
    return true
  end
end

---@param changed fun() called when typing starts or stops
function M.attach(changed)
  on_change, mapped = changed, {}
  set_mode(false)
  if not original_paste then
    original_paste, our_paste = vim.paste, paste_hook()
    vim.paste = our_paste
  end
end

function M.detach()
  vim.on_key(nil, ns)
  mapped, typing, on_change = {}, false, function() end
  -- Leave the hook alone if someone wrapped it since; it passes through.
  if original_paste and vim.paste == our_paste then
    vim.paste, original_paste = original_paste, nil
  end
end

return M
