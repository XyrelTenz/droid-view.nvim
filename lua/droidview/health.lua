local M = {}

function M.check()
  local h = vim.health
  local config = require("droidview.config").options
  h.start("droidview")

  if vim.fn.has("nvim-0.13") == 1 then
    h.ok("Neovim " .. tostring(vim.version()))
  else
    h.error("Neovim 0.13 or newer is required")
  end

  local bin = require("droidview.daemon").binary()
  if vim.fn.executable(bin) == 1 then
    h.ok(vim.trim(vim.fn.system({ bin, "--version" })))
  else
    h.error(bin .. " is missing", "Run ./build.sh in the plugin directory (needs cargo)")
  end

  if vim.o.termguicolors then
    h.ok("'termguicolors' is on")
  else
    h.error("'termguicolors' is off", "Image ids travel in 24-bit colours: set termguicolors")
  end

  local term = (vim.env.TERM_PROGRAM or "") .. " " .. (vim.env.TERM or "")
  if vim.env.TMUX or vim.env.ZELLIJ then
    h.error("Running inside a terminal multiplexer, which blocks shared-memory images")
  elseif vim.env.SSH_CONNECTION then
    h.error("Running over SSH; shared memory needs a local terminal")
  elseif term:lower():find("ghostty") or term:lower():find("kitty") then
    h.ok("Terminal: " .. vim.trim(term))
  else
    h.warn("Unknown terminal: " .. vim.trim(term), "Use one with Kitty graphics and Unicode placeholders")
  end

  local sdk = config.emulator.sdk or vim.env.ANDROID_HOME or vim.env.ANDROID_SDK_ROOT or "~/Android/Sdk"
  local emulator = vim.fs.normalize(sdk) .. "/emulator/emulator"
  if vim.fn.executable(emulator) == 1 then
    h.ok("Emulator: " .. emulator)
  else
    h.error("No emulator at " .. emulator, "Set $ANDROID_HOME or `emulator.sdk`")
  end
  local wanted, provider = config.emulator.provider, require("droidview.daemon").provider()
  local commands = { flutter = "flutter emulators", android = "android emulator", avd = "emulator -avd" }
  if provider ~= wanted then
    h.info(("%s not in PATH; starting emulators with `%s`"):format(wanted, commands[provider]))
  elseif provider ~= "avd" and vim.fn.executable(provider) == 0 then
    h.error(provider .. " not in PATH", "Install it, or choose another `emulator.provider`")
  else
    h.ok(("Starting emulators with `%s`"):format(commands[provider]))
  end
  if vim.uv.fs_access("/dev/kvm", "RW") then
    h.ok("KVM is available")
  else
    h.warn("No access to /dev/kvm; the emulator will be very slow")
  end
end

return M
