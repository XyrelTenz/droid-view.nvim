-- The popup shown while an emulator starts. Hiding it does not stop anything.
local M = {}

local api = vim.api
local FRAMES = { "⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏" }
local WIDTH = 44
-- Attaching to a running emulator is faster than this and shows no popup.
local DELAY = 400

local win ---@type integer?
local buf ---@type integer?
local timer ---@type uv.uv_timer_t?
local text = ""
local started = 0
local shown = false
local origin ---@type integer? window that had focus before the popup
local cancel = function() end

local function centre(line)
  return (" "):rep(math.floor((WIDTH - vim.fn.strdisplaywidth(line)) / 2)) .. line
end

local function draw()
  if not (buf and api.nvim_buf_is_valid(buf)) then
    return
  end
  local elapsed = vim.uv.now() - started
  local spinner = FRAMES[math.floor(elapsed / 100) % #FRAMES + 1]
  vim.bo[buf].modifiable = true
  api.nvim_buf_set_lines(buf, 0, -1, false, {
    "",
    centre(("%s %s  %ds"):format(spinner, text, elapsed / 1000)),
    "",
    centre("q hide and keep waiting   x cancel"),
  })
  vim.bo[buf].modifiable = false
end

function M.is_shown()
  return win ~= nil and api.nvim_win_is_valid(win)
end

function M.is_focused()
  return M.is_shown() and api.nvim_get_current_win() == win
end

function M.was_shown()
  return shown
end

function M.hide()
  if M.is_shown() then
    local focused = M.is_focused()
    api.nvim_win_close(win, true)
    if focused and origin and api.nvim_win_is_valid(origin) then
      api.nvim_set_current_win(origin)
    end
  end
  win, buf = nil, nil
end

function M.show()
  if M.is_shown() or not timer then
    return
  end
  shown = true
  origin = api.nvim_get_current_win()
  buf = api.nvim_create_buf(false, true)
  vim.bo[buf].bufhidden = "wipe"
  vim.bo[buf].filetype = "droidview-loading"
  win = api.nvim_open_win(buf, true, {
    relative = "editor",
    width = WIDTH,
    height = 4,
    row = math.floor((vim.o.lines - 6) / 2),
    col = math.floor((vim.o.columns - WIDTH - 2) / 2),
    style = "minimal",
    border = "rounded",
    title = " Android emulator ",
    title_pos = "center",
  })
  local function map(lhs, fn)
    vim.keymap.set("n", lhs, fn, { buf = buf, nowait = true, silent = true })
  end
  map({ "q", "<Esc>" }, M.hide)
  map("x", function()
    cancel()
  end)
  draw()
end

---@param message string
---@param on_cancel fun()
function M.start(message, on_cancel)
  M.stop()
  text, cancel, started, shown = message, on_cancel, vim.uv.now(), false
  timer = assert(vim.uv.new_timer())
  local due = false
  timer:start(DELAY, 100, vim.schedule_wrap(function()
    if not timer then
      return
    end
    if not due then
      due = true
      M.show()
    end
    draw()
  end))
end

function M.update(message)
  text = message
  draw()
end

function M.stop()
  if timer then
    timer:stop()
    timer:close()
    timer = nil
  end
  M.hide()
end

return M
