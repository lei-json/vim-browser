-- Starter configuration for vim-browser (~/.config/vim-browser/init.lua)
-- Firefox Linux and Vim default keybinds (incl. j/k/d/u/gg/G, H/L, gt/gT,
-- t/x/X, r/R, n/N, f/F, yy/yf/yl, p/P) load before this file runs.
-- Edit this file and run :source or :reload-config to hot-reload without restarting.
-- Extra Lua modules load from ~/.config/vim-browser/lua/.

-- b.opt.home_url = "https://duckduckgo.com"
-- b.opt.leader = " "
-- b.opt.auto_update_filters = false
-- b.opt.spellcheck = false
-- b.opt.autoplay = false
-- b.opt.block_enabled = true
-- b.opt.cookie_policy = "itp"       -- "itp", "block_third_party", or "block_all"
-- b.opt.cookie_block_hosts = { "tracker.example" }  -- HTTP requests, restart to apply
-- b.opt.restore_session = true
-- b.opt.hibernate_after_secs = 1800  -- 30 minutes in the background. Default 0 disables the timer.
-- b.keymap.set("n", "<Leader>zh", "hibernate")
-- b.opt.firefox_defaults = false  -- disable built-in Firefox defaults and define only your own

-- Extend or trim search bangs (!ddg, !g, !gh, !w, !yt, !crates, !mdn by default).
-- b.opt.search_bangs returns a copy; assign it back to apply changes atomically.
-- local bangs = b.opt.search_bangs
-- bangs.r = "https://www.reddit.com/search/?q={query}"
-- bangs.g = nil
-- b.opt.search_bangs = bangs

-- External CLI password manager integration (never touches ~/.mozilla/firefox/).
-- Supported providers: "auto", "rbw", "bw", "pass", "keepassxc", "secret-tool", "custom".
-- b.opt.password_provider = "auto"
-- b.opt.password_db = "/path/to/vault.kdbx"       -- required for keepassxc
-- b.opt.password_command = "my-pw-tool \"$BROWSER_HOST\"" -- required for custom

-- Neovim-style highlight groups (hot-reloaded on :source; hints update live).
-- Fields: fg, bg, border (#rgb/#rrggbb/#rrggbbaa), bold (bool), radius (0..24),
--         font_size (8..32), font_family (string), link (another group name).
-- Groups: Normal, ModeNormal, ModeInsert, ModeCommand, ModeFind, ModeHint,
--         ModePassthrough, StatusLine, TabLine, TabLineSel, ContainerPill,
--         ShieldOff, CommandPrefix, FindPrefix, HintClick, HintNewTab,
--         HintYankText, HintYankLink, LinkFindMatch, LinkFindActive.
-- b.set_hl("HintClick", { fg = "#f2f2f2", bg = "#000000", border = "#f2f2f2", radius = 0, bold = true, font_size = 11 })
-- b.set_hl("HintNewTab", { link = "HintClick" })
-- b.set_hl("HintYankText", { fg = "#000000", bg = "#67d9f0", border = "#000000" })
-- b.set_hl("HintYankLink", { fg = "#000000", bg = "#a6e32d", border = "#000000" })
-- b.set_hl("LinkFindMatch", { fg = "#f2f2f2", bg = "#000000", border = "#67d9f0" })
-- b.set_hl("TabLineSel", { fg = "#f2f2f2", bg = "#1a1a1a", border = "#67d9f0" })
-- b.set_hl("ModeNormal", { fg = "#000000", bg = "#67d9f0" })
-- b.set_hl("Normal", { font_size = 14 })

-- Open the inline fuzzy picker (tabs, bookmarks, history).
-- b.keymap.set("n", "<Leader>p", function()
--     b.picker.open("all")
-- end, { desc = "Open fuzzy picker" })

-- Optional convenience actions (unbound by default; map to any keys you like).
-- Note: <C-b>/<C-S-o>/<C-S-b> toggle bookmarks, <C-h> toggles history, and
-- <C-j> toggles downloads (all in the searchable left sidebar).
-- Binding <Leader>... chords switches <Space> into which-key prefix mode.
-- b.keymap.set("n", "<Leader>eb", "toggle_bookmarks_sidebar", { desc = "Toggle bookmarks sidebar" })
-- b.keymap.set("n", "<Leader>eh", "toggle_history_sidebar", { desc = "Toggle history sidebar" })
-- b.keymap.set("n", "<Leader>ep", "toggle_passwords_sidebar", { desc = "Toggle passwords sidebar" })
-- b.keymap.set("n", "<Leader>ed", "toggle_downloads_sidebar", { desc = "Toggle downloads sidebar" })
-- b.keymap.set("n", "<Leader>pf", "pw_fill", { desc = "Autofill login" })
-- b.keymap.set("n", "<Leader>pu", "pw_user", { desc = "Autofill username" })
-- b.keymap.set("n", "<Leader>pc", "pw_copy", { desc = "Copy password (30s auto-clear)" })
-- b.keymap.set("n", "<Leader>g", "pw_generate", { desc = "Generate secure password" })

-- Remove the default Ctrl+Q quit shortcut.
-- b.keymap.del("ni", "<C-q>")

-- Remap Ctrl+K to focus the address bar instead of search.
-- b.keymap.set("ni", "<C-k>", "focus_address_bar", { desc = "Focus address bar" })

-- Switch new tabs to the "work" container with <leader>w.
-- b.keymap.set("n", "<Leader>w", function()
--     b.container.switch("work")
-- end, { desc = "Switch to work container" })

-- Note: use b.tab.focus(n), not b.tab.goto(n), because goto is reserved in LuaJIT 2.1.
-- b.keymap.set("n", "<Leader>1", function()
--     b.tab.focus(1)
-- end, { desc = "Focus tab 1" })

-- Custom :work command opening a tab in the work container.
-- b.cmd.create("work", function(ctx)
--     local url = ctx.raw ~= "" and ctx.raw or "https://example.com"
--     b.tab.new(url, { container = "work" })
-- end, { desc = "Open URL in work container" })

-- Disable JavaScript on a single domain when pages finish loading.
-- b.autocmd.on("page_load", {
--     pattern = "*example.com*",
--     callback = function(ctx)
--         b.tab.set_js(false, ctx.tab_id)
--     end,
-- })
