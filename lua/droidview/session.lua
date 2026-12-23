-- The life of one emulator on screen: launch, show, hide, close.
local config = require("droidview.config")
local cursor = require("droidview.ui.cursor")
local daemon = require("droidview.daemon")
local icons = require("droidview.ui.icons")
local idle = require("droidview.idle")
local keyboard = require("droidview.input.keyboard")
local lines = require("droidview.ui.lines")
local loader = require("droidview.ui.loader")
local mouse = require("droidview.input.mouse")
local screen = require("droidview.ui.screen")
local toolbar = require("droidview.ui.toolbar")
local window = require("droidview.ui.window")

local M = {}

local api = vim.api
local group = api.nvim_create_augroup("droidview", {})
local exit_group = api.nvim_create_augroup("droidview_exit", {})

--- launching: waiting for the emulator, behind the loading popup.
--- ready: connected and booted; the window may be shown or hidden.
local phase = "idle" ---@type "idle"|"launching"|"ready"
local avd ---@type string?
local shape ---@type droidview.Shape?
local sent = {} ---@type { cols: integer?, rows: integer?, visible: boolean? }
local sync_queued, sync_forced = false, false

M.serial = nil ---@type string?

function M.notify(message, level)
  vim.notify(message, level or vim.log.levels.INFO, { title = "Android emulator" })
end

local function draw_toolbar()
  local known = screen.shape() or shape
  toolbar.draw(keyboard.is_typing(), known and known.cell)
end

--- Bring window, lines and daemon in step with the editor.
---@param force boolean? the editor was rescaled, or the picture may be lost
local function sync(force)
  -- Never keep the panel as the only thing in a tab.
  if not window.is_open() or #window.others() == 0 then
    return M.hide()
  end
  window.arrange()
  if force then
    icons.invalidate()
    window.fit(screen.shape() or shape, true)
  end
  lines.install()
  local visible = window.is_visible()
  if visible then
    local area = window.area()
    if force or area.cols ~= sent.cols or area.rows ~= sent.rows then
      sent.cols, sent.rows = area.cols, area.rows
      daemon.notify("resize", { cols = area.cols, rows = area.rows })
      screen.draw()
    end
    draw_toolbar()
  end
  if visible ~= sent.visible then
    sent.visible = visible
    daemon.notify("visible", { visible = visible })
  end
end

--- Several events fire for one change, some before it has taken effect.
local function queue_sync(force)
  sync_forced = sync_forced or force == true
  if sync_queued then
    return
  end
  sync_queued = true
  vim.schedule(function()
    local forced = sync_forced
    sync_queued, sync_forced = false, false
    if window.buf then
      sync(forced)
    end
  end)
end

local function highlight()
  screen.highlight()
  toolbar.highlight()
  draw_toolbar()
end

local function watch()
  api.nvim_clear_autocmds({ group = group })
  local function on(events, callback, opts)
    api.nvim_create_autocmd(events, vim.tbl_extend("force", { group = group, callback = callback }, opts or {}))
  end
  on({ "WinResized", "WinClosed", "WinNew", "TabEnter", "BufWinEnter" }, function()
    queue_sync()
  end)
  on("OptionSet", function()
    queue_sync()
  end, { pattern = { "cmdheight", "statusline", "tabline" } })
  -- The cell size may have changed too, or the terminal dropped its images.
  on({ "VimResized", "VimResume" }, function()
    queue_sync(true)
  end)
  on("VimSuspend", function()
    sent.visible = false
    daemon.notify("visible", { visible = false })
  end)
  on("ColorScheme", highlight)
  on("FocusGained", idle.touch)
  on({ "WinEnter", "BufEnter" }, cursor.hide, { buf = window.buf })
  on({ "WinLeave", "BufLeave" }, function()
    cursor.show()
    keyboard.capture(false)
  end, { buf = window.buf })
  -- Let `:q` in the last real window quit Neovim, as it would without us.
  on("QuitPre", function()
    if window.is_visible() and not vim.bo.modified then
      local others = window.others()
      if #others == 1 and others[1] == api.nvim_get_current_win() then
        M.hide()
      end
    end
  end)
end

---@param focus boolean
local function show(focus)
  if window.is_open() then
    return focus and window.focus()
  end
  window.open(focus, screen.shape() or shape)
  toolbar.reset()
  screen.draw()
  highlight()
  watch()
  mouse.attach()
  keyboard.attach(draw_toolbar)
  idle.attach()
  if focus then
    cursor.hide()
  end
  sent = {}
  sync()
end

function M.hide()
  if not window.buf then
    return
  end
  api.nvim_clear_autocmds({ group = group })
  daemon.notify("visible", { visible = false })
  mouse.detach()
  keyboard.detach()
  idle.detach()
  cursor.show()
  lines.restore()
  window.close()
end

local function forget()
  phase, avd, shape, M.serial = "idle", nil, nil, nil
  loader.stop()
  M.hide()
  screen.reset()
  icons.unload()
end

---@param name string?
---@param cold boolean?
local function launch(name, cold)
  forget()
  phase, avd = "launching", name
  if cold == nil and config.options.emulator.cold_boot ~= "ask" then
    cold = config.options.emulator.cold_boot
  end
  loader.start("Looking for emulators", M.close)
  local ok, err = daemon.start(name, cold)
  if not ok then
    forget()
    return M.notify(err, vim.log.levels.ERROR)
  end
  api.nvim_clear_autocmds({ group = exit_group })
  api.nvim_create_autocmd("VimLeavePre", {
    group = exit_group,
    callback = function()
      icons.unload()
      daemon.shutdown(screen.image_id())
    end,
  })
end

local function ended(data)
  if phase ~= "idle" then
    forget()
    M.notify(vim.trim(data.message), vim.log.levels.ERROR)
  end
end

--- Ignore what a cancelled launch still sends.
local function while_launching(fn)
  return function(data)
    if phase == "launching" then
      fn(data)
    end
  end
end

daemon.setup({
  pick = while_launching(function(data)
    forget()
    vim.ui.select(data.avds, {
      prompt = "Android emulator",
      format_item = function(item)
        return item.running and item.name .. " (running)" or item.name
      end,
    }, function(choice)
      if choice then
        M.open(choice.id)
      end
    end)
  end),
  choose_boot = while_launching(function(data)
    forget()
    vim.ui.select({ false, true }, {
      prompt = "Start " .. data.avd,
      format_item = function(cold)
        return cold and "Cold boot (full restart)" or "Quick boot (resume saved state)"
      end,
    }, function(cold)
      if cold ~= nil then
        launch(data.avd, cold)
      end
    end)
  end),
  starting = while_launching(function(data)
    avd = data.avd
    loader.update("Starting " .. avd)
  end),
  connected = while_launching(function(data)
    avd, M.serial = data.avd, data.serial
    loader.update("Booting " .. avd)
  end),
  booted = while_launching(function(data)
    -- Take focus only from someone still waiting, not from someone typing.
    local focus = loader.is_focused() or not loader.was_shown()
    if not focus then
      M.notify(avd .. " is ready")
    end
    loader.stop()
    phase, shape = "ready", data
    show(focus)
  end),
  layout = function(data)
    screen.set(data)
    window.fit(data)
    draw_toolbar()
    queue_sync() -- Fitting may have resized the window.
  end,
  closed = ended,
  exit = ended,
  warn = function(data)
    M.notify(data.message, vim.log.levels.WARN)
  end,
  error = function(data)
    M.notify(data.message, vim.log.levels.ERROR)
  end,
})

function M.open(name, cold)
  if not vim.o.termguicolors then
    return M.notify("'termguicolors' must be on", vim.log.levels.ERROR)
  end
  local same = name == nil or name == avd
  if phase == "ready" and same then
    show(true)
  elseif phase == "launching" and same then
    loader.show()
  else
    launch(name or config.options.avd, cold)
  end
end

function M.toggle()
  if window.is_open() then
    M.hide()
  elseif loader.is_shown() then
    loader.hide()
  else
    M.open()
  end
end

function M.close()
  local name = avd
  forget()
  if name then
    daemon.notify("poweroff", { avd = name })
  else
    daemon.notify("stop")
  end
end

function M.reload()
  queue_sync(true)
end

return M
