if vim.g.loaded_droidview then
  return
end
vim.g.loaded_droidview = true

if vim.fn.has("nvim-0.13") == 0 then
  vim.notify("droidview needs Neovim 0.13 or newer", vim.log.levels.ERROR)
  return
end

local command = vim.api.nvim_create_user_command

local function matching(items, lead)
  table.sort(items)
  return vim.tbl_filter(function(item)
    return vim.startswith(item, lead)
  end, items)
end

local function avds(lead)
  local home = vim.env.ANDROID_AVD_HOME or "~/.android/avd"
  local files = vim.fn.glob(vim.fs.normalize(home) .. "/*.ini", true, true)
  return matching(
    vim.tbl_map(function(f)
      return vim.fn.fnamemodify(f, ":t:r")
    end, files),
    lead
  )
end

command("DroidOpen", function(args)
  require("droidview").open(args.args ~= "" and args.args or nil, args.bang or nil)
end, { nargs = "?", bang = true, complete = avds, desc = "Open an Android emulator (!: cold boot)" })
command("DroidToggle", function()
  require("droidview").toggle()
end, { desc = "Show or hide the emulator" })
command("DroidClose", function()
  require("droidview").close()
end, { desc = "Close the emulator and shut it down" })
command("DroidRotate", function()
  require("droidview").rotate()
end, { desc = "Rotate the device" })
command("DroidKey", function(args)
  require("droidview").press(args.args)
end, {
  nargs = 1,
  complete = function(lead)
    return matching(vim.tbl_keys(require("droidview.device").BUTTONS), lead)
  end,
  desc = "Press a phone button",
})
