-- Makes the global statusline and the tabline end where the emulator panel
-- begins. Neovim always draws both across the whole editor, so their contents
-- are padded by the panel's width instead.
local M = {}

local window = require("droidview.ui.window")

local WRAPPED = {
  statusline = "%!v:lua.require'droidview.ui.lines'.statusline()",
  tabline = "%!v:lua.require'droidview.ui.lines'.tabline()",
}
local original = {} ---@type table<string, string>

--- Evaluate a statusline-like option as if the editor were `columns` wide.
local function evaluate(value, columns)
  if value:sub(1, 2) ~= "%!" then
    return value
  end
  -- Lines that lay themselves out read vim.o.columns. vim.o is a proxy table,
  -- so a raw field shadows the option for the duration of this call.
  rawset(vim.o, "columns", columns)
  local ok, result = pcall(vim.api.nvim_eval, value:sub(3))
  rawset(vim.o, "columns", nil)
  return ok and tostring(result) or ""
end

local function render(name)
  local side, width = window.panel()
  if not side or (name == "statusline" and vim.o.laststatus ~= 3) then
    return evaluate(original[name], nil)
  end
  local text = evaluate(original[name], vim.o.columns - width)
  local pad = "%#Normal#" .. (" "):rep(width)
  if side == "left" then
    return pad .. "%*" .. text
  end
  -- When space runs out, cut below the panel rather than at the far left.
  return text .. (text:find("%<", 1, true) and "" or "%<") .. pad
end

function M.statusline()
  return render("statusline")
end

function M.tabline()
  return render("tabline")
end

--- Idempotent: also picks up a line that another plugin has set since.
function M.install()
  for name, wrapped in pairs(WRAPPED) do
    local current = vim.go[name]
    -- An empty value means a built-in default that cannot be padded.
    if current ~= wrapped and current ~= "" then
      original[name] = current
      vim.go[name] = wrapped
    end
  end
end

function M.restore()
  for name, wrapped in pairs(WRAPPED) do
    if vim.go[name] == wrapped then
      vim.go[name] = original[name]
    end
  end
end

return M
