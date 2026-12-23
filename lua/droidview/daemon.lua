-- The droidviewd process. Everything sent is an async notification, so Neovim
-- never waits for the emulator.
local config = require("droidview.config")

local M = {}

local job ---@type integer?
local handlers = {} ---@type table<string, fun(data: table)>

local root = vim.fs.normalize(vim.fs.abspath(vim.fs.dirname(debug.getinfo(1, "S").source:sub(2))) .. "/../..")

function M.binary()
  return config.options.bin and vim.fs.normalize(config.options.bin) or root .. "/bin/droidviewd"
end

---@param on table<string, fun(data: table)> event handlers; `exit` fires if the daemon dies
function M.setup(on)
  handlers = on
end

--- Called by the daemon through nvim_exec_lua.
function M.on_event(name, data)
  local handler = handlers[name]
  if handler then
    handler(data)
  end
end

---@return boolean ok, string? error
local function ensure()
  if job then
    return true
  end
  local bin = M.binary()
  if vim.fn.executable(bin) == 0 then
    return false, ("%s is missing; run %s/build.sh"):format(bin, root)
  end
  local stderr = {}
  local id
  id = vim.fn.jobstart({ bin }, {
    rpc = true,
    on_stderr = function(_, lines)
      vim.list_extend(stderr, lines)
    end,
    on_exit = function(_, code)
      if job == id then
        job = nil
        local detail = vim.trim(table.concat(stderr, "\n"))
        M.on_event("exit", { message = ("droidviewd exited (%d) %s"):format(code, detail) })
      end
    end,
  })
  if id <= 0 then
    return false, "could not start " .. bin
  end
  job = id
  return true
end

--- Process id of the terminal UI, whose tty tells the daemon the cell size.
local function ui_pid()
  for _, ui in ipairs(vim.api.nvim_list_uis()) do
    local info = vim.api.nvim_get_chan_info(ui.chan)
    if ui.stdout_tty then
      return tonumber(vim.tbl_get(info, "client", "attributes", "pid"))
    end
  end
end

--- What starts emulators. Flutter is the default but not a requirement.
---@return "flutter"|"android"|"avd"
function M.provider()
  local provider = config.options.emulator.provider
  if provider == "flutter" and vim.fn.executable("flutter") == 0 then
    return "avd"
  end
  return provider
end

--- Connect to an emulator, booting it if needed. Frames flow once a `resize`
--- and `visible` follow.
---@param avd string? nil: the running one, or ask
---@param cold_boot boolean? nil: ask if it has to be booted
function M.start(avd, cold_boot)
  local ok, err = ensure()
  if not ok then
    return false, err
  end
  local o = config.options
  M.notify("start", {
    avd = avd,
    cols = 0,
    rows = 0,
    visible = false,
    max_fps = math.floor(o.max_fps),
    idle_fps = o.idle_fps,
    tty = o.tty,
    ui_pid = ui_pid(),
    cell = o.cell_size,
    launch = {
      provider = M.provider(),
      sdk = o.emulator.sdk and vim.fs.normalize(o.emulator.sdk),
      gpu = o.emulator.gpu,
      args = o.emulator.args,
      cold_boot = cold_boot,
      keep = o.emulator.on_exit == "keep",
      log_dir = vim.fn.stdpath("log"),
    },
  })
  return true
end

function M.notify(method, args)
  if job then
    -- Errors only if the channel just closed; on_exit reports that.
    pcall(vim.rpcnotify, job, method, args or vim.empty_dict())
  end
end

--- Blocking; for diagnostics. nil when there is nothing to answer.
function M.request(method, args)
  if job then
    return vim.npcall(vim.rpcrequest, job, { timeout = 1000 }, method, args or vim.empty_dict())
  end
end

---@param image_id integer? picture to remove from the terminal
function M.shutdown(image_id)
  if job then
    local id = job
    M.notify("shutdown")
    job = nil
    if vim.fn.jobwait({ id }, 2000)[1] == -1 then
      vim.fn.jobstop(id)
    end
    -- Whatever the daemon relayed last is no longer processed at this point.
    if image_id then
      vim.api.nvim_ui_send(("\27_Ga=d,d=I,q=2,i=%d\27\\"):format(image_id))
    end
  end
end

return M
