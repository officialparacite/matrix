-- Auto-managed by Matrix for embedded chromeless Neovim editing.
-- Loads your real Neovim config (LazyVim, Tree-sitter, LSP, keybinds) while letting
-- Matrix's floating window chrome act as the tabbar & live micro-output bar.
-- Explicit save only (`:w` saves and hot-reloads Matrix; no background auto-save).
local user_init = vim.fn.stdpath("config") .. "/init.lua"
if vim.fn.filereadable(user_init) == 1 then
  pcall(dofile, user_init)
end

local function apply_matrix_chrome()
  vim.opt.laststatus = 0
  vim.opt.showtabline = 0
  vim.opt.cmdheight = 0
  vim.opt.statusline = ""
  vim.opt.tabline = ""
  vim.opt.ruler = false
  vim.opt.showcmd = false
  vim.opt.number = true
  vim.opt.relativenumber = false
  vim.opt.signcolumn = "yes:1"
  vim.opt.mouse = "a"
  vim.opt.wrap = false
  vim.opt.hidden = true
  vim.opt.swapfile = false
  vim.opt.autoread = true
  vim.opt.winbar = ""
  vim.opt.equalalways = true
  vim.opt.splitright = true
  vim.opt.fillchars:append({ vert = "│" })
  pcall(function()
    require("lualine").hide({ unhide = false })
  end)
end

apply_matrix_chrome()
local grp = vim.api.nvim_create_augroup("MatrixEmbedChrome", { clear = true })
vim.api.nvim_create_autocmd({ "VimEnter", "UIEnter", "BufEnter" }, {
  group = grp,
  callback = function()
    vim.schedule(apply_matrix_chrome)
  end,
})
vim.api.nvim_create_autocmd("User", {
  group = grp,
  pattern = { "VeryLazy", "LazyLoad", "LazyDone" },
  callback = function()
    vim.schedule(apply_matrix_chrome)
    vim.defer_fn(apply_matrix_chrome, 80)
  end,
})

local state_file = vim.env.MATRIX_NVIM_STATE_FILE
local function write_matrix_state(did_save) end
if state_file and state_file ~= "" then
  local save_seq = 0
  write_matrix_state = function(did_save)
    if did_save then
      save_seq = save_seq + 1
    end
    local dirty = 0
    for _, b in ipairs(vim.fn.getbufinfo({ buflisted = 1 })) do
      if b.changed == 1 then
        dirty = 1
        break
      end
    end
    local tmp = state_file .. ".tmp"
    local uv = vim.uv or vim.loop
    local fd = uv and uv.fs_open and uv.fs_open(tmp, "w", 384) -- 0600 private mode
    if fd then
      local ok_w, w_res = pcall(uv.fs_write, fd, tostring(dirty) .. " " .. tostring(save_seq) .. "\n", 0)
      pcall(uv.fs_close, fd)
      if ok_w and w_res then
        pcall(os.rename, tmp, state_file)
      else
        pcall(os.remove, tmp)
      end
    else
      local f = io.open(tmp, "w")
      if f then
        local ok_w = pcall(f.write, f, tostring(dirty) .. " " .. tostring(save_seq) .. "\n")
        f:close()
        if ok_w then
          pcall(os.rename, tmp, state_file)
        else
          pcall(os.remove, tmp)
        end
      end
    end
  end
  vim.api.nvim_create_autocmd(
    { "VimEnter", "BufEnter", "BufModifiedSet", "BufDelete", "BufWipeout" },
    {
      group = grp,
      callback = function()
        write_matrix_state(false)
      end,
    }
  )
  vim.api.nvim_create_autocmd("BufWritePost", {
    group = grp,
    callback = function()
      write_matrix_state(true)
    end,
  })
end

local function focus_normal_win()
  local cfg = vim.api.nvim_win_get_config(0)
  if cfg and cfg.relative and cfg.relative ~= "" then
    for _, win in ipairs(vim.api.nvim_tabpage_list_wins(0)) do
      local wc = vim.api.nvim_win_get_config(win)
      if not wc or not wc.relative or wc.relative == "" then
        pcall(vim.api.nvim_set_current_win, win)
        return
      end
    end
  end
end

function _G.MatrixSwitchTab(path)
  vim.opt.hidden = true
  focus_normal_win()
  pcall(vim.cmd, "silent! only")
  local cur = vim.fn.fnamemodify(vim.api.nvim_buf_get_name(0), ":p")
  local tgt = vim.fn.fnamemodify(path, ":p")
  if cur ~= tgt then
    pcall(vim.cmd.edit, { args = { vim.fn.fnameescape(tgt) }, mods = { silent = true, hide = true } })
  end
  write_matrix_state(false)
end

function _G.MatrixOpenSplit(sh_path, kdl_path)
  vim.opt.hidden = true
  focus_normal_win()
  pcall(vim.cmd, "silent! only")
  local sh = vim.fn.fnamemodify(sh_path, ":p")
  local kdl = vim.fn.fnamemodify(kdl_path, ":p")
  local cur = vim.fn.fnamemodify(vim.api.nvim_buf_get_name(0), ":p")
  if cur ~= sh then
    pcall(vim.cmd.edit, { args = { vim.fn.fnameescape(sh) }, mods = { silent = true, hide = true } })
  end
  pcall(vim.cmd.vsplit, { args = { vim.fn.fnameescape(kdl) }, mods = { silent = true, split = "botright" } })
  pcall(vim.cmd, "wincmd =")
  pcall(vim.cmd, "wincmd h")
  write_matrix_state(false)
end
