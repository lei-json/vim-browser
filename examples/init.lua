-- Starter configuration for browser (~/.config/browser/init.lua)
-- Firefox Linux default keybinds are already loaded before this file runs.

b.opt.home_url = "https://duckduckgo.com"
b.opt.leader = " "
b.opt.autoplay = false
-- b.opt.block_enabled = true
-- b.opt.restore_session = true

-- Open the inline fuzzy picker (tabs, bookmarks, history).
-- b.keymap.set("n", "<Leader>p", function()
--     b.picker.open("all")
-- end, { desc = "Open fuzzy picker" })

-- Optional convenience actions (unbound by default; map to any keys you like).
-- b.keymap.set("n", "yy", "yank_url", { desc = "Copy current URL" })
-- b.keymap.set("n", "p", "paste_open", { desc = "Open clipboard URL" })
-- b.keymap.set("n", "P", "paste_open_new_tab", { desc = "Open clipboard URL in new tab" })

-- Remove the default Ctrl+Q quit shortcut.
b.keymap.del("ni", "<C-q>")

-- Remap Ctrl+K to focus the address bar instead of search.
b.keymap.set("ni", "<C-k>", "focus_address_bar", { desc = "Focus address bar" })

-- Switch new tabs to the "work" container with <leader>w.
b.keymap.set("n", "<Leader>w", function()
    b.container.switch("work")
end, { desc = "Switch to work container" })

-- Note: use b.tab.focus(n), not b.tab.goto(n), because goto is reserved in LuaJIT 2.1.
b.keymap.set("n", "<Leader>1", function()
    b.tab.focus(1)
end, { desc = "Focus tab 1" })

-- Custom :work command opening a tab in the work container.
b.cmd.create("work", function(ctx)
    local url = ctx.raw ~= "" and ctx.raw or "https://example.com"
    b.tab.new(url, { container = "work" })
end, { desc = "Open URL in work container" })

-- Disable JavaScript on a single domain when pages finish loading.
b.autocmd.on("page_load", {
    pattern = "*example.com*",
    callback = function(ctx)
        b.tab.set_js(false, ctx.tab_id)
    end,
})
