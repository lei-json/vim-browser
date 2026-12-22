# Browser

Minimal Linux browser workspace built on Wayland, GTK4, WebKitGTK 6.0, SQLite, and LuaJIT (`mlua`). It separates pure logic (`browser-core`) from the GTK4 shell (`browser-app`).

## Dependencies

Install the system libraries on Arch Linux.

```bash
sudo pacman -S webkitgtk-6.0 gtk4 luajit sqlite
```

## Build and Test

Run unit tests and lints for the headless core crate without launching a window.

```bash
cargo test -p browser-core
cargo clippy -p browser-core --all-targets
```

Check and run the GTK4 desktop shell.

```bash
cargo check -p browser-app
cargo run -p browser-app
```

## XDG Layout

Config lives at `$XDG_CONFIG_HOME/browser/init.lua` (fallback `~/.config/browser/init.lua`). Copy [init.lua](examples/init.lua) there as a starting point.

Persistent state lives under `$XDG_DATA_HOME/browser` and caches live under `$XDG_CACHE_HOME/browser`.

- `history.sqlite3` stores browsing history, bookmarks, per-host shield overrides, per-host allowed permissions, and saved session tabs in WAL mode.
- Downloads save to `$XDG_DOWNLOAD_DIR` (fallback `~/Downloads`) with sanitized, collision-free filenames.
- `containers/<name>/` isolates cookies, storage, and caches per named container via `webkit6::NetworkSession`.
- Private windows and tabs use an ephemeral `NetworkSession`.
- Content blocker lists load from `$XDG_CONFIG_HOME/browser/filters/*.json` (Safari/WebKit JSON format) alongside the built-in starter list, with compiled filters cached under `$XDG_CACHE_HOME/browser/filters/`. Run `scripts/update-filters.py` to fetch EasyList, EasyPrivacy, and Peter Lowe host rules, apply `@@||domain^` allowlist subtractions, skip protected Google API/CDN hosts, and write chunked files (`<= 40,000` rules each) atomically.
- Lua modules load from `$XDG_CONFIG_HOME/browser/lua/` and `$XDG_DATA_HOME/browser/plugins/*/lua/`.

## Keybinds and Reload Model

Firefox Linux defaults load into `Normal` and `Insert` modes before `init.lua` executes. Minimal modal binds (`:`, `o`, `i`, `j`, `k`, `<Space>`, `<S-Space>`, `gg`, `G`, `/`, `'`, `f`, `F`) load only into `Normal`. Backspace as Back is omitted by default, matching modern Firefox.

Content blocking is enabled globally via `b.opt.block_enabled` (default `true`). Use `:shield`, `:shield on`, or `:shield off` to toggle and persist per-host overrides in SQLite.

Navigation URLs are sanitized when `b.opt.strip_tracking` (default `true`) and `b.opt.https_only` (default `true`) are enabled. Tracking-parameter stripping drops known tracking query keys (`utm_*`, `fbclid`, `gclid`, `gclsrc`, `dclid`, `msclkid`, `mc_cid`, `mc_eid`, `yclid`, `igshid`, `mkt_tok`, `oly_anon_id`, `oly_enc_id`, `rb_clickid`, `vero_id`, `_ga`, `_gl`) while keeping app parameters and `#fragment` values intact. HTTPS-only upgrades public `http://` URLs while skipping `localhost`, `.localhost`, `.local`, loopback, private, and link-local IP addresses. In-page policy interception skips redirects, form submissions, reloads, back/forward navigations, and targeted frames to avoid redirect loops.

Convenience actions `yank_url` (copy current URL), `paste_open` (open clipboard URL), `paste_open_new_tab` (open clipboard URL in a new tab), and `reader` (also `toggle_reader`) are unbound by default so you can map them in `init.lua`. Run `:reader` to toggle a non-destructive reader overlay that filters to safe semantic tags, adapts to `prefers-color-scheme`, and routes scroll binds to the overlay while open. Press `<C-u>` to view the active page source in a read-only text window (via `WebResource::data`, working even with JavaScript disabled). The find bar displays live match counts (`1 match`, `N matches`, or `>1000`).

The inline fuzzy picker opens via `<C-h>` / `:history`, `<C-b>` / `<C-S-o>` / `:bookmarks`, `:pick`, or `b.picker.open(source)`. Use `<Down>` / `<C-n>` and `<Up>` / `<C-p>` to move, `<Return>` to open or jump to a tab, `<C-Return>` or `<S-Return>` to open in a new tab, and `<Esc>` to close.

Press `f` in `Normal` mode to render prefix-free home-row link hints (`Mode::Hint`), or `F` to open the hinted link in a new tab. Use `<BS>` to step back and `<Esc>` to cancel.

Non-default containers display `[<container>]` badges in the tab strip, and private tabs display `[P]`. Multi-window session restore persists non-private tabs per `window_id` when `b.opt.restore_session` is `true` (default). Closing a normal window while another remains drops that window from the saved session, and quitting saves every open normal window. Legacy single-window `session_tabs` tables migrate automatically into window `1`. Use `:session clear` to wipe all stored windows.

Press `<C-j>` or run `:downloads` to view tracked downloads and the active download directory. Download progress, completion, and failure notices appear in the status bar.

Links with `target="_blank"` and `window.open` popups open in a related tab sharing the parent tab container and private flag, and `window.close()` closes the popup tab.

Site permission requests (notifications, geolocation, media, clipboard, device info, and pointer lock) are denied quietly by default with a status notice. Use `:perm allow [kind]`, `:perm deny [kind]`, and `:perm list` to manage the persisted per-host allowlist.

Use `b.keymap.del` to remove a default, `b.keymap.set` to override one, or `b.opt.firefox_defaults = false` to strip only default bindings while keeping custom mappings. Reloading evaluates `init.lua` against a fresh staged state and callback table. If execution fails, the previous live options, keymap, commands, autocmds, and Lua callbacks remain untouched.

## Current Shell Gaps

The GTK4 shell implements tabs, popup routing, container badges, multi-window session restore, closed-tab reopening, downloads tracking, quiet per-host permissions, content blocking with per-host overrides, tracking-parameter stripping, HTTPS-only upgrades, inline fuzzy picker, link hints, reader mode, history/bookmark SQLite storage, containers, ephemeral private windows, address/command/find bars with match counts, zoom, scrolling, DevTools, view source, printing, clipboard copy/open, and Lua hot reload. Bookmarks bar, standalone library windows, clear-history dialog, save page, and link-only find currently report status-bar notices instead of fake UI.
