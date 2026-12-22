-- The device window and its place among the user's windows.
--
-- On the left or right it is a panel over the full height of the editor, next
-- to the tabline and statusline too. No split can reach there, so the panel is
-- a float, and an empty split below it (the spacer) keeps other windows clear.
-- The panel also covers the separator beside the spacer, which would otherwise
-- end abruptly at both lines. That column is the panel's edge: drag to resize.
local config = require("droidview.config")

local M = {}

local api = vim.api
-- Below the default of 50, so that every popup shows above the panel.
local PANEL_ZINDEX = 20
local MIN_WIDTH = 20
local EDGE = 1

---@class droidview.Shape
---@field aspect number width / height of the picture
---@field cell_aspect number width / height of a terminal cell
---@field cell { [1]: number, [2]: number } its size in pixels

M.buf = nil ---@type integer?
M.win = nil ---@type integer?
local spacer ---@type integer? window
local spacer_buf ---@type integer?
local spacer_width = MIN_WIDTH
local fitted ---@type integer? width the device last asked for
--- The user's window sizes: as they were, and what we turned them into.
local before ---@type { sizes: table<integer, integer[]>, after: table<integer, integer[]> }?

local function valid(win)
  return win ~= nil and api.nvim_win_is_valid(win)
end

local function side()
  local layout = config.options.window.layout
  return (layout == "left" or layout == "right") and layout or nil
end

function M.is_open()
  return valid(M.win) and (not side() or valid(spacer))
end

function M.is_visible()
  return M.is_open() and api.nvim_win_get_tabpage(M.win) == api.nvim_get_current_tabpage()
end

function M.is_focused()
  return M.buf ~= nil and api.nvim_get_current_buf() == M.buf
end

function M.focus()
  if M.is_open() then
    api.nvim_set_current_win(M.win)
  end
end

---@return integer columns, integer rows
local function padding()
  local w = config.options.window
  if side() then
    return w.padding, w.padding_y
  end
  return 0, 0
end

--- Side and width of the full-height panel, if the current tab shows one.
---@return "left"|"right"|nil, integer?
function M.panel()
  if side() and M.is_visible() then
    return side(), spacer_width + EDGE
  end
end

--- Rows taken by the header, which is the winbar, and the footer.
local function bar_rows()
  local footer = config.options.footer
  return 1, #footer.center + #footer.right > 0 and 1 or 0
end

--- Buffer line of the footer, zero-based, if there is one.
---@return integer?
function M.footer_line()
  local _, footer = bar_rows()
  return footer > 0 and vim.fn.getwininfo(M.win)[1].height - 1 or nil
end

--- The part of the window for the picture. `col` counts from the window's left,
--- `row` from the first buffer line.
---@return { col: integer, row: integer, cols: integer, rows: integer }
function M.area()
  local _, footer = bar_rows()
  local pad, pad_y = padding()
  local edge = side() and EDGE or 0
  return {
    col = pad + (side() == "right" and edge or 0),
    row = pad_y,
    cols = math.max(1, api.nvim_win_get_width(M.win) - 2 * pad - edge),
    rows = math.max(1, vim.fn.getwininfo(M.win)[1].height - footer - 2 * pad_y),
  }
end

--- What the mouse points at, with zero-based cell coordinates within it.
---@return "header"|"footer"|"edge"|"padding"|"screen"|nil, integer col, integer row
function M.hit()
  local pos = vim.fn.getmousepos()
  if pos.winid ~= M.win or not M.is_visible() then
    return nil, 0, 0
  end
  local col, row = pos.wincol - 1, pos.winrow - 1
  -- wincol and winrow count the border, if there is one.
  local border = config.options.window.layout == "float" and vim.fn.screenpos(M.win, 1, 1) or nil
  if border and border.row > 0 then
    col, row = pos.screencol - border.col, pos.screenrow - border.row + 1
  end
  local width = api.nvim_win_get_width(M.win)
  if col < 0 or col >= width or row < 0 then
    return nil, 0, 0
  end
  local area = M.area()
  local before_area, after_area = col < area.col, col >= area.col + area.cols
  if row == 0 and col >= (side() == "right" and EDGE or 0) and col < width - (side() == "left" and EDGE or 0) then
    return "header", col, 0
  end
  if (side() == "right" and before_area) or (side() == "left" and after_area) then
    return "edge", 0, 0
  elseif row - 1 == M.footer_line() then
    return "footer", col, 0
  elseif before_area or after_area or row <= area.row or row > area.row + area.rows then
    return "padding", 0, 0
  end
  return "screen", col - area.col, row - 1 - area.row
end

local function float_config(width, height)
  return {
    relative = "editor",
    width = width,
    height = height,
    col = math.floor((vim.o.columns - width) / 2),
    row = math.max(0, math.floor((vim.o.lines - height) / 2) - 1),
  }
end

local function float_size()
  local f = config.options.window.float
  return math.max(10, math.floor(vim.o.columns * f.width)), math.max(5, math.floor(vim.o.lines * f.height))
end

local function panel_height()
  return vim.o.lines - vim.o.cmdheight
end

local function panel_config()
  local width = spacer_width + EDGE
  return {
    relative = "editor",
    row = 0,
    col = side() == "left" and 0 or vim.o.columns - width,
    width = width,
    height = panel_height(),
  }
end

--- Rows of a window that are not for the picture.
local function extra_rows()
  local header, footer = bar_rows()
  local _, pad_y = padding()
  return header + footer + 2 * pad_y
end

--- Spacer width at which the picture fills the panel's height.
---@param shape droidview.Shape?
local function ideal_width(shape)
  local w = config.options.window
  if not (w.fit and shape) then
    return math.max(MIN_WIDTH, math.floor(vim.o.columns * w.size))
  end
  local width = math.ceil((panel_height() - extra_rows()) * shape.aspect / shape.cell_aspect) + 2 * (padding())
  return math.max(MIN_WIDTH, math.min(width, math.floor(vim.o.columns * 0.6)))
end

--- The spacer grows and shrinks on the side of the user's windows.
local function resize_spacer(width)
  if api.nvim_win_get_width(spacer) ~= width then
    api.nvim_win_resize(spacer, width, -1, { anchor = side() })
  end
end

--- Run `fn` without Neovim evening out the user's other windows.
local function keep_layout(fn)
  -- Not 'equalalways': switching that back on evens them out right then.
  local saved = vim.o.eadirection
  vim.o.eadirection = "ver"
  local ok, result = pcall(fn)
  vim.o.eadirection = saved
  return ok, result
end

function M.others()
  return vim.tbl_filter(function(win)
    return win ~= spacer and win ~= M.win and api.nvim_win_get_config(win).relative == ""
  end, api.nvim_tabpage_list_wins(api.nvim_win_get_tabpage(M.win)))
end

local function sizes()
  local result = {}
  for _, win in ipairs(api.nvim_tabpage_list_wins(0)) do
    if win ~= spacer and win ~= M.win and api.nvim_win_get_config(win).relative == "" then
      result[win] = { api.nvim_win_get_width(win), api.nvim_win_get_height(win) }
    end
  end
  return result
end

--- Not winrestcmd(): it goes by window number and includes popups, so once a
--- popup has closed it resizes the wrong window.
local function restore_sizes(saved)
  local cmdheight = vim.o.cmdheight
  -- One window's size moves its neighbours; a second pass settles them.
  for _ = 1, 2 do
    for win, size in pairs(saved) do
      local width = api.nvim_win_get_width(win) ~= size[1] and size[1] or -1
      local height = api.nvim_win_get_height(win) ~= size[2] and size[2] or -1
      if width ~= -1 or height ~= -1 then
        pcall(api.nvim_win_resize, win, width, height)
      end
    end
  end
  if vim.o.cmdheight ~= cmdheight then
    vim.o.cmdheight = cmdheight
  end
end

local function set_options(win, options)
  -- The [0] scopes these to our buffer, should another one land in this window.
  local wo = vim.wo[win][0]
  for name, value in pairs(vim.tbl_extend("force", {
    number = false,
    relativenumber = false,
    signcolumn = "no",
    foldcolumn = "0",
    statuscolumn = "",
    colorcolumn = "",
    cursorline = false,
    cursorcolumn = false,
    wrap = false,
    list = false,
    spell = false,
    scrolloff = 0,
    sidescrolloff = 0,
    winfixwidth = true,
    winfixbuf = true,
    winpinned = true, -- survives :only
    winbar = "",
    fillchars = "eob: ",
  }, options)) do
    wo[name] = value
  end
end

local function scratch(filetype)
  local buf = api.nvim_create_buf(false, true)
  vim.bo[buf].bufhidden = "hide"
  vim.bo[buf].filetype = filetype
  vim.bo[buf].modifiable = false
  return buf
end

--- The spacer is only there for its width: pass focus on to the panel, or, when
--- coming from the panel, to the window beyond.
local function skip_spacer()
  if valid(M.win) and vim.fn.win_getid(vim.fn.winnr("#")) ~= M.win then
    return M.focus()
  end
  vim.cmd.wincmd(side() == "left" and "l" or "h")
  if api.nvim_get_current_win() == spacer then
    M.focus()
  end
end

local function open_panel(focus)
  spacer_buf = scratch("droidview-spacer")
  local ok, err = keep_layout(function()
    spacer = api.nvim_open_win(spacer_buf, false, { split = side(), win = -1, width = spacer_width })
  end)
  if not ok then
    error(err, 0)
  end
  set_options(spacer, {})
  api.nvim_create_autocmd("WinEnter", { buf = spacer_buf, nested = true, callback = skip_spacer })
  local cfg = panel_config()
  cfg.style, cfg.zindex = "minimal", PANEL_ZINDEX
  return api.nvim_open_win(M.buf, focus, cfg)
end

---@param focus boolean
---@param shape droidview.Shape? of the device, when known
function M.open(focus, shape)
  local w = config.options.window
  M.buf = scratch("droidview")
  local original = sizes()
  fitted = nil
  if side() then
    spacer_width = ideal_width(shape)
    fitted = shape and spacer_width
    M.win = open_panel(focus)
  elseif w.layout == "float" then
    local cfg = float_config(float_size())
    cfg.border, cfg.style = w.float.border, "minimal"
    M.win = api.nvim_open_win(M.buf, focus, cfg)
  else
    M.win = api.nvim_open_win(M.buf, focus, {
      split = w.layout == "top" and "above" or "below",
      win = -1,
      height = math.max(10, math.floor(vim.o.lines * w.size)),
    })
  end
  before = { sizes = original, after = sizes() }
  -- A panel stands beside normal windows, so it takes their background.
  set_options(M.win, { winblend = 0, winbar = " ", winhighlight = side() and "NormalFloat:Normal" or "" })
end

function M.close()
  -- Undo our effect on the other windows, unless the user rearranged them.
  local restore = before and M.is_visible() and vim.deep_equal(before.after, sizes()) and before.sizes
  before = nil
  local wins, bufs = { M.win, spacer }, { M.buf, spacer_buf }
  M.win, spacer, M.buf, spacer_buf = nil, nil, nil, nil
  keep_layout(function()
    for _, win in pairs(wins) do
      if valid(win) and not pcall(api.nvim_win_close, win, true) then
        -- The last window cannot be closed; give it back as an empty one.
        vim.wo[win].winfixbuf = false
        api.nvim_win_call(win, vim.cmd.enew)
      end
    end
  end)
  if restore then
    restore_sizes(restore)
  end
  for _, buf in pairs(bufs) do
    if api.nvim_buf_is_valid(buf) then
      api.nvim_buf_delete(buf, { force = true })
    end
  end
end

--- Keep panel and spacer together after either was resized or displaced.
function M.arrange()
  if not (side() and M.is_visible()) then
    return
  end
  local tree = vim.fn.winlayout()
  local edge = tree[1] == "row" and tree[2][side() == "left" and 1 or #tree[2]] or tree
  if not (edge[1] == "leaf" and edge[2] == spacer) then
    -- Some full-width split was opened below or above it.
    keep_layout(function()
      api.nvim_win_call(spacer, function()
        vim.cmd.wincmd(side() == "left" and "H" or "L")
      end)
      resize_spacer(spacer_width)
    end)
  end
  -- Whichever of the two the user resized leads.
  local width = api.nvim_win_get_width(M.win) - EDGE
  if width == spacer_width then
    width = api.nvim_win_get_width(spacer)
  end
  M.set_width(width)
end

---@param width integer
function M.set_width(width)
  spacer_width = math.max(10, math.min(width, vim.o.columns - 10))
  resize_spacer(spacer_width)
  local new, old = panel_config(), api.nvim_win_get_config(M.win)
  if new.width ~= old.width or new.height ~= old.height or new.col ~= old.col or old.row ~= 0 then
    api.nvim_win_set_config(M.win, new)
  end
end

function M.drag_edge()
  local col = vim.fn.getmousepos().screencol
  if side() and M.is_visible() then
    M.set_width(side() == "left" and col - EDGE or vim.o.columns - col)
  end
end

--- Match the size to the device. A manual resize sticks until the device or the
--- scale of the editor changes.
---@param shape droidview.Shape?
---@param force boolean?
function M.fit(shape, force)
  local w = config.options.window
  if not (w.fit and shape and M.is_visible()) then
    return
  end
  if w.layout == "float" then
    local max_width, max_height = float_size()
    local width = math.min(max_width, math.ceil((max_height - extra_rows()) * shape.aspect / shape.cell_aspect))
    if force or not fitted or math.abs(width - fitted) > 1 then
      fitted = width
      local height = math.min(max_height, math.ceil(width * shape.cell_aspect / shape.aspect) + extra_rows())
      api.nvim_win_set_config(M.win, float_config(width, height))
    end
  elseif side() then
    local width = ideal_width(shape)
    -- Scaling rounds the picture to whole pixels, which can shift this by one.
    if force or not fitted or math.abs(width - fitted) > 1 then
      fitted = width
      local untouched = before and vim.deep_equal(before.after, sizes())
      keep_layout(function()
        M.set_width(width)
      end)
      if untouched then
        before.after = sizes()
      end
    end
  end
end

return M
