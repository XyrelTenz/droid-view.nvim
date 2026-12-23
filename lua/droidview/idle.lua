-- Notices when nobody has used Neovim for a while, so that whatever moves on the
-- phone is not drawn at full rate, by daemon and terminal, for hours on end.
local config = require("droidview.config")
local daemon = require("droidview.daemon")

local M = {}

local ns = vim.api.nvim_create_namespace("droidview.idle")
local timer ---@type uv.uv_timer_t?
local last = 0
local idle = false

local function set(on)
  if on ~= idle then
    idle = on
    daemon.notify("idle", { idle = on })
  end
end

--- One timer that catches up with `last`, rather than one restarted by every key.
local function check()
  if not timer then
    return
  end
  local left = last + config.options.idle_after * 1000 - vim.uv.now()
  if left > 0 then
    timer:start(math.ceil(left), 0, vim.schedule_wrap(check))
  else
    set(true)
  end
end

--- Someone is there.
function M.touch()
  last = vim.uv.now()
  if idle then
    set(false)
    check()
  end
end

function M.attach()
  M.detach()
  if config.options.idle_after > 0 then
    timer = assert(vim.uv.new_timer())
    vim.on_key(M.touch, ns)
    last = vim.uv.now()
    check()
  end
end

function M.detach()
  vim.on_key(nil, ns)
  if timer then
    timer:stop()
    timer:close()
    timer = nil
  end
  set(false)
end

return M
