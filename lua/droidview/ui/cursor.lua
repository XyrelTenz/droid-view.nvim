-- Hides the cursor in the device window, where a block would cover the picture.
local M = {}

local saved ---@type string?

function M.hide()
  if not saved then
    vim.api.nvim_set_hl(0, "DroidViewCursor", { blend = 100, nocombine = true })
    saved = vim.o.guicursor
    vim.o.guicursor = "a:DroidViewCursor"
  end
end

function M.show()
  if saved then
    -- An empty value is legal but does not reset the shape, so go via default.
    vim.o.guicursor = saved ~= "" and saved or "a:block"
    vim.o.guicursor = saved
    saved = nil
  end
end

return M
