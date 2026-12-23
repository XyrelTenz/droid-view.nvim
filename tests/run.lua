-- Window, header and mouse tests; no emulator needed.
-- Run: nvim --clean --headless -c 'luafile tests/run.lua'
local root = vim.fs.normalize(vim.fs.abspath(vim.fs.dirname(debug.getinfo(1, "S").source:sub(2))) .. "/..")
vim.opt.rtp:append(root)
vim.o.columns, vim.o.lines, vim.o.laststatus, vim.o.cmdheight = 228, 32, 3, 0
vim.o.termguicolors, vim.o.mouse = true, "a"

local api = vim.api
local config = require("droidview.config")
local daemon = require("droidview.daemon")
local handlers
local real_setup = daemon.setup
daemon.setup = function(on)
  handlers = on
  real_setup(on)
end
local sent = {} ---@type { [1]: string, [2]: table }[]
daemon.start = function()
  return true
end
daemon.notify = function(method, args)
  sent[#sent + 1] = { method, args }
end
local droidview = require("droidview")
local session = require("droidview.session")
local toolbar = require("droidview.ui.toolbar")
local keyboard = require("droidview.input.keyboard")
local window = require("droidview.ui.window")

-- What a 32-line editor leaves for the picture, and the panel's width around it.
local ROWS, COLS, WIDTH = 28, 63, 66
local failures, count = 0, 0
local function eq(what, got, want)
  count = count + 1
  if not vim.deep_equal(got, want) then
    failures = failures + 1
    io.stdout:write(("FAIL %s\n  got  %s\n  want %s\n"):format(what, vim.inspect(got), vim.inspect(want)))
  end
end

--- Let the main loop run, which is what handles input and scheduled work.
local function settle()
  local co = coroutine.running()
  vim.defer_fn(function()
    local ok, err = coroutine.resume(co)
    if not ok then
      io.stdout:write(debug.traceback(co, err) .. "\n")
      vim.cmd("cquit!")
    end
  end, 15)
  coroutine.yield()
end

local function user_windows()
  local result = { cmdheight = vim.o.cmdheight }
  for _, win in ipairs(api.nvim_tabpage_list_wins(0)) do
    if api.nvim_win_get_config(win).relative == "" and vim.bo[api.nvim_win_get_buf(win)].filetype ~= "droidview-spacer" then
      result[#result + 1] = { api.nvim_win_get_width(win), api.nvim_win_get_height(win) }
    end
  end
  return result
end

local function grid(aspect, cols, rows)
  return { image_id = 5, cols = cols, rows = rows, col = 0, row = 0, aspect = aspect, cell_aspect = 0.25, cell = { 8, 32 } }
end

local function open(layout)
  config.options.window.layout = layout
  session.open("phone", false)
  handlers.connected({ avd = "phone", serial = "emulator-5554" })
  handlers.booted({ aspect = 0.5625, cell_aspect = 0.25, cell = { 8, 32 } })
  handlers.layout(grid(0.5625, COLS, ROWS))
  settle()
end

local function last(method)
  for i = #sent, 1, -1 do
    if sent[i][1] == method then
      return sent[i][2]
    end
  end
end

--- Click a cell given relative to the window, with the header as row 0.
local function click(col, row, events)
  local origin = vim.fn.screenpos(window.win, 1, 1)
  for _, event in ipairs(events or { "press", "release" }) do
    api.nvim_input_mouse("left", event, "", 0, origin.row - 2 + row, origin.col - 1 + col)
    settle()
  end
end

local SPLITS = {
  single = "",
  columns = "vsplit | vertical resize 60",
  nested = "vsplit | split | resize 8 | wincmd h | vertical resize 40 | split | resize 20",
}

local function test_layouts()
for name, cmd in pairs(SPLITS) do
  for _, layout in ipairs({ "left", "right", "float", "top", "bottom" }) do
    local what = name .. "/" .. layout
    vim.cmd("silent! only")
    if cmd ~= "" then
      vim.cmd(cmd)
    end
    local want = user_windows()
    -- An unrelated popup that closes in between must not matter.
    local popup = api.nvim_open_win(api.nvim_create_buf(false, true), false, { relative = "editor", row = 3, col = 3, width = 28, height = 12 })
    open(layout)
    eq(what .. " is open", window.is_open(), true)
    if layout == "left" or layout == "right" then
      local cfg = api.nvim_win_get_config(window.win)
      eq(what .. " covers the full height", { cfg.row, cfg.height }, { 0, 32 })
      eq(what .. " covers the separator", cfg.width, WIDTH)
      eq(what .. " sits at the edge", cfg.col, layout == "left" and 0 or 228 - WIDTH)
      eq(what .. " reports the drawable size", last("resize"), { cols = COLS, rows = ROWS })
      local windows = user_windows()
      handlers.layout(grid(1 / 0.5625, 136, 19))
      settle()
      eq(what .. " widens for landscape", api.nvim_win_get_width(window.win), 137)
      handlers.layout(grid(0.5625, COLS, ROWS))
      settle()
      eq(what .. " returns to portrait", { api.nvim_win_get_width(window.win), user_windows() }, { WIDTH, windows })
    end
    api.nvim_win_close(popup, true)
    droidview.toggle()
    eq(what .. " restores the user's windows", user_windows(), want)
    eq(what .. " stops the stream", last("visible"), { visible = false })
    droidview.toggle()
    eq(what .. " shows again", window.is_open(), true)
    droidview.close()
    eq(what .. " closes", { window.is_open(), last("poweroff") }, { false, { avd = "phone" } })
    eq(what .. " leaves the user's windows alone", user_windows(), want)
  end
end

end

local function test_input()
vim.cmd("silent! only")
vim.cmd("vsplit")
for _, layout in ipairs({ "left", "right" }) do
  open(layout)
  vim.cmd("redraw")
  local width = api.nvim_win_get_width(window.win)
  local area = window.area()
  local center, right = area.col + math.floor((area.cols - 27) / 2), area.col + area.cols - 10
  local footer = vim.o.lines - 1
  local function names(bar, cols)
    return vim.iter(cols):map(function(col)
      return toolbar.at(bar, col) or "none"
    end):totable()
  end
  local function icon_cells(row)
    local from, cells = api.nvim_win_get_config(window.win).col, {}
    for col = 0, width - 1 do
      if vim.fn.screenchar(row + 1, from + col + 1) == 0x10EEEE then
        cells[#cells + 1] = col
      end
    end
    return { #cells, cells[1], cells[#cells] }
  end
  eq(layout .. " header", names("header", { area.col + 1, area.col + 5, right - 1, right + 1, right + 6, right + 10 }), { "power", "none", "none", "hide", "close", "none" })
  eq(layout .. " footer", names("footer", { center - 1, center, center + 5, center + 11, center + 22, center + 27 }), { "none", "back", "none", "home", "recents", "none" })
  window.set_width(18)
  settle()
  local narrow = window.area()
  eq(layout .. " gap gives way", { narrow.cols, names("footer", { narrow.col, narrow.col + 5, narrow.col + 10 }) }, { 16, { "back", "home", "recents" } })
  window.set_width(width - 1)
  settle()
  vim.cmd("redraw")
  eq(layout .. " header icons are drawn", icon_cells(0), { 9, area.col + 1, right + 8 })
  eq(layout .. " footer icons are drawn", icon_cells(footer), { 9, center + 1, center + 25 })
  eq(layout .. " picture is drawn", { icon_cells(1)[1], icon_cells(2)[1], icon_cells(ROWS + 1)[1], icon_cells(ROWS + 2)[1] }, { 0, COLS, COLS, 0 })

  api.nvim_set_current_win(window.others()[1])
  click(center + 1, footer)
  eq(layout .. " back button", last("key"), { key = "GoBack", mods = {} })
  eq(layout .. " buttons leave focus alone", window.is_focused(), false)
  click(area.col + 2, 0)
  eq(layout .. " power button", last("key").key, "Power")

  local left = window.area().col
  click(left + 35, 2 + 15)
  local touch = last("touch")
  eq(layout .. " touches the middle", { touch.phase, touch.x, touch.y }, { "up", 35.5 / COLS, 15.5 / ROWS })
  local function gesture(...)
    local origin, from = vim.fn.screenpos(window.win, 1, 1), #sent
    for _, step in ipairs({ ... }) do
      api.nvim_input_mouse("left", step[1], "", 0, origin.row + 15 + step[3], origin.col - 1 + left + 35 + step[2])
      settle()
    end
    return vim.iter(vim.list_slice(sent, from + 1)):filter(function(call)
      return call[1] == "touch"
    end):map(function(call)
      return { call[2].phase, math.floor(call[2].x * COLS) - 35, math.floor(call[2].y * ROWS) - 15 }
    end):totable()
  end
  eq(layout .. " a click may slip into the next cell", gesture({ "press", 0, 0 }, { "drag", 1, 0 }, { "drag", 1, 1 }, { "release", 1, 1 }), { { "down", 0, 0 }, { "up", 0, 0 } })
  eq(layout .. " drags", gesture({ "press", 0, 0 }, { "drag", 0, 1 }, { "drag", 0, 2 }, { "drag", 0, 1 }, { "release", 0, 1 }), { { "down", 0, 0 }, { "move", 0, 2 }, { "move", 0, 1 }, { "up", 0, 1 } })
  eq(layout .. " typing follows a click", { keyboard.is_typing(), window.is_focused() }, { true, true })
  api.nvim_input("a")
  settle()
  eq(layout .. " types", last("text"), { text = "a" })
  api.nvim_input([[<C-\><C-n>]])
  settle()
  eq(layout .. " stops typing", keyboard.is_typing(), false)
  keyboard.capture(false)

  local col, dir = layout == "left" and width - 1 or 0, layout == "left" and 10 or -10
  local at = api.nvim_win_get_config(window.win).col + col
  for _, step in ipairs({ { "press", at }, { "drag", at + dir }, { "release", at + dir } }) do
    api.nvim_input_mouse("left", step[1], "", 0, 10, step[2])
    settle()
  end
  eq(layout .. " edge resizes", api.nvim_win_get_width(window.win), width + 10)

  api.nvim_set_current_win(window.others()[1])
  vim.cmd("only")
  settle()
  eq(layout .. " survives :only", { window.is_open(), #window.others() }, { true, 1 })
  vim.cmd("vsplit")
  api.nvim_set_current_win(window.win)
  vim.cmd.wincmd(layout == "left" and "l" or "h")
  eq(layout .. " focus skips the spacer", vim.bo.filetype, "")

  local pad = vim.o.statusline ~= "" and api.nvim_eval_statusline(require("droidview.ui.lines").statusline(), { maxwidth = 228 }).str or ""
  local blank = (" "):rep(api.nvim_win_get_width(window.win))
  eq(layout .. " statusline clears the panel", layout == "left" and pad:sub(1, #blank) or pad:sub(-#blank), blank)

  -- Zooming the terminal changes how many cells there are.
  for _, size in ipairs({ { 300, 42 }, { 150, 22 }, { 228, 32 } }) do
    vim.o.columns, vim.o.lines = size[1], size[2]
    api.nvim_exec_autocmds("VimResized")
    settle()
    local ideal = math.min(math.ceil((size[2] - 32 + ROWS) * 0.5625 / 0.25) + 2, math.floor(size[1] * 0.6))
    eq(("%s refits at %dx%d"):format(layout, size[1], size[2]), last("resize"), { cols = ideal - 2, rows = size[2] - 32 + ROWS })
    eq(layout .. " has padding", window.area().cols + 3, api.nvim_win_get_width(window.win))
  end
  area = window.area()
  click(area.col + area.cols - 3, 0)
  eq(layout .. " close button", { window.is_open(), last("poweroff") }, { false, { avd = "phone" } })
end

end

local function test_idle()
  vim.cmd("silent! only")
  local after = config.options.idle_after
  config.options.idle_after = 0.1
  open("left")
  local from = #sent
  local function states()
    return vim.iter(vim.list_slice(sent, from + 1)):filter(function(call)
      return call[1] == "idle"
    end):map(function(call)
      return call[2].idle
    end):totable()
  end
  local function pause()
    for _ = 1, 12 do
      settle()
    end
  end
  for _ = 1, 12 do
    api.nvim_input("l")
    settle()
  end
  eq("keys keep it awake", states(), {})
  pause()
  eq("slows down when nobody is there", states(), { true })
  api.nvim_input("l")
  settle()
  eq("a key speeds it up", states(), { true, false })
  pause()
  api.nvim_exec_autocmds("FocusGained", {})
  eq("so does focus", states(), { true, false, true, false })
  pause()
  droidview.hide()
  pause()
  eq("hiding ends it", states(), { true, false, true, false, true, false })
  droidview.close()
  config.options.idle_after = 0
  open("left")
  from = #sent
  pause()
  eq("can be turned off", states(), {})
  droidview.close()
  config.options.idle_after = after
end

local function test_provider()
  local path = vim.env.PATH
  local function provider(name)
    config.setup({ emulator = { provider = name } })
    return daemon.provider()
  end
  local bin = vim.fn.tempname()
  vim.fn.mkdir(bin)
  vim.fn.writefile({ "#!/bin/sh" }, bin .. "/flutter")
  vim.fn.setfperm(bin .. "/flutter", "rwx------")
  vim.env.PATH = bin
  eq("starts emulators through flutter", provider(nil), "flutter")
  eq("or as told", { provider("android"), provider("avd") }, { "android", "avd" })
  vim.env.PATH = "/nonexistent"
  eq("does without flutter", { provider(nil), provider("android") }, { "avd", "android" })
  vim.env.PATH = path
  eq("rejects other providers", pcall(provider, "studio"), false)
  config.setup()
end

coroutine.wrap(function()
  local ok, err = xpcall(function()
    test_layouts()
    test_input()
    test_idle()
    test_provider()
  end, debug.traceback)
  if not ok then
    failures = failures + 1
    io.stdout:write(err .. "\n")
  end
  eq("messages", vim.trim(api.nvim_exec2("messages", { output = true }).output), "")
  io.stdout:write(("%d checks, %d failed\n"):format(count, failures))
  vim.cmd(failures == 0 and "qall!" or "cquit!")
end)()
