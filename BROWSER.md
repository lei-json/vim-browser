# Browser

Minimal Linux browser workspace built on Wayland, GTK4, WebKitGTK 6.0, SQLite, and LuaJIT (`mlua`). It separates pure logic (`browser-core`), the GTK4 shell (`browser-app`), and the optional WebKitGTK web-process adblock extension (`browser-adblock`).

## Dependencies

Install the system libraries on Arch Linux.

```bash
sudo pacman -S webkitgtk-6.0 gtk4 luajit sqlite
```

## Build and Test

Run unit tests and lints for the headless core and adblock engine crates without launching a window.

```bash
cargo test -p browser-core -p browser-adblock
cargo clippy --workspace --all-targets -- -D warnings
```

Build the full workspace (including `target/debug/libbrowser_adblock.so`) and run the GTK4 desktop shell.

```bash
cargo build --workspace
cargo run -p browser-app
```

Benchmark startup time, process-tree RSS/PSS, `:hibernate` savings, and lazy session restore against disposable local profiles (and headless Firefox if installed):

```bash
cargo build --release --workspace
python3 scripts/benchmark.py
```

## XDG Layout

Config lives at `$XDG_CONFIG_HOME/vim-browser/init.lua` (fallback `~/.config/vim-browser/init.lua`). On first launch, `vim-browser` writes the commented starter template from [init.lua](examples/init.lua) there (mode `0600`) without ever overwriting an existing file.

Persistent state lives under `$XDG_DATA_HOME/vim-browser` and caches live under `$XDG_CACHE_HOME/vim-browser`.

- `history.sqlite3` stores browsing history, bookmarks, per-host shield overrides, per-host allowed permissions, per-host zoom levels, and saved session tabs in WAL mode.
- `shield/shield_disabled.txt` mirrors the persisted per-host shield overrides atomically (one lowercase host per line) inside its own sandboxed read-only directory so the web-process adblock extension picks up `:shield` changes on reload without exposing `history.sqlite3` or container cookies.
- `extensions/` holds optional web-process extensions such as `libbrowser_adblock.so`. On startup, `browser-app` checks the directory containing the `vim-browser` executable first, then `/usr/lib/vim-browser/libbrowser_adblock.so`, and falls back to `$XDG_DATA_HOME/vim-browser/extensions/libbrowser_adblock.so` (printing a warning on stderr if falling back to the user-writable directory or if the extension is missing).
- Downloads save to `$XDG_DOWNLOAD_DIR` (fallback `~/Downloads`) with sanitized, collision-free filenames.
- `containers/<name>/` isolates cookies, storage, and caches per named container via `webkit6::NetworkSession`.
- Private windows and tabs use an ephemeral `NetworkSession`.
- Content blocker lists load from `$XDG_CONFIG_HOME/vim-browser/filters/*.json` (Safari/WebKit JSON format) alongside the built-in starter list, with compiled filters cached under `$XDG_CACHE_HOME/vim-browser/filters/`. An atomic `manifest.tsv` records each filter's size and stamp (FNV-1a hash for `starter`, mtime for user JSON) so warm launches call `store.load(...)` without reading unchanged rule files. When `libbrowser_adblock.so` is present and `block_enabled` is true, `crates/adblock-ext` also loads all `*.txt` ABP/uBlock filter lists from `$XDG_CONFIG_HOME/vim-browser/filters/` inside the WebKit web process for request blocking, `$removeparam` URL parameter stripping (subresources and top-level `GET`/`HEAD` navigations), `$redirect` data-URI stubs, cosmetic element hiding (including sanitized pure-CSS `:style(...)` rules and main-frame one-shot isolated-world generic class/ID matching capped at 5,000 unique names each), and scriptlet injection wrapped in `try/catch`. Tier-1 JSON rules keep working cleanly even if `libbrowser_adblock.so` is absent. Set `BROWSER_PROFILE=1` to print per-filter and extension load timings to stderr. Run `scripts/update-filters.py --save-raw` to fetch EasyList, EasyPrivacy, and Peter Lowe host rules, apply `@@||domain^` allowlist subtractions, skip protected Google API/CDN hosts, write chunked JSON files (`<= 40,000` rules each) atomically, and save raw ABP lists (`easylist-raw.txt`, `easyprivacy-raw.txt`) atomically for `browser-adblock`.
- Lua modules load from `$XDG_CONFIG_HOME/vim-browser/lua/` and `$XDG_DATA_HOME/vim-browser/plugins/*/lua/`.

## Keybinds and Reload Model

Firefox Linux defaults load into `Normal` and `Insert` modes before `init.lua` executes. Minimal modal binds (`:`, `o`, `i`, `j`, `k`, `<Space>`, `<S-Space>`, `gg`, `G`, `/`, `'`, `f`, `F`) load only into `Normal`. Backspace as Back is omitted by default, matching modern Firefox.

Content blocking is enabled globally via `b.opt.block_enabled` (default `true`). Use `:shield`, `:shield on`, or `:shield off` to toggle and persist per-host overrides in SQLite.

Navigation URLs are sanitized when `b.opt.strip_tracking` (default `true`) and `b.opt.https_only` (default `true`) are enabled. Tracking-parameter stripping drops known tracking query keys (`utm_*`, `mtm_*`, `_ga_*`, `pk_campaign`, `pk_kwd`, `pk_source`, `pk_medium`, `pk_content`, `pk_cid`, `pk_cpn`, `pk_vid`, `pk_abe`, `pk_abv`, `fbclid`, `gclid`, `gclsrc`, `dclid`, `msclkid`, `mc_cid`, `mc_eid`, `yclid`, `ysclid`, `igshid`, `igsh`, `ttclid`, `twclid`, `li_fat_id`, `wbraid`, `gbraid`, `srsltid`, `rdt_cid`, `epik`, `ScCid`, `_hsenc`, `_hsmi`, `mkt_tok`, `oly_anon_id`, `oly_enc_id`, `rb_clickid`, `vero_id`, `_ga`, `_gl`) while keeping app parameters and `#fragment` values intact. HTTPS-only upgrades public `http://` URLs while skipping `localhost`, `.localhost`, `.local`, loopback, private, and link-local IP addresses. In-page policy interception checks unsafe schemes, blocks plaintext HTTP `POST` (`FormSubmitted`/`FormResubmitted`, including `NewWindowAction`) when `https_only` upgrades the trimmed URL to HTTPS, rewrites non-looping `NewWindowAction`, `LinkClicked`, `Other`, and `GET` `FormSubmitted` navigations (skipping named-frame targets), and blocks downgrade loops.

Search bangs (`!ddg`, `!g`, `!gh`, `!w`, `!yt`, `!crates`, `!mdn`, case-insensitive) expand queries against curated templates; a bare bang (e.g. `!gh`) opens the template's origin root, and unknown bangs fall back to `b.opt.search_url_template`. Reading `b.opt.search_bangs` returns a table copy; assigning a table replaces the active map (up to 256 entries) after validating ASCII keys (`[a-z0-9_-]{1,32}`, lowercased, rejecting duplicate case-folded keys) and trimmed `http://`/`https://` templates (up to 2048 bytes, no userinfo `@`, no whitespace or ASCII control characters, with a `/`, `?`, or `#` after the authority).

Convenience actions `yank_url` (copy current URL), `paste_open` (open clipboard URL), `paste_open_new_tab` (open clipboard URL in a new tab), `reader` (also `toggle_reader`), `pw_fill`, `pw_user`, `pw_copy`, and `pw_generate` are unbound by default so you can map them in `init.lua`. Run `:reader` to toggle a non-destructive reader overlay that filters to safe semantic tags, adapts to `prefers-color-scheme`, and routes scroll binds to the overlay while open. Press `<C-u>` to view the active page source in a read-only text window (via `WebResource::data`, working even with JavaScript disabled), and press `<C-s>` to save the active page source into `$XDG_DOWNLOAD_DIR` (fallback `~/Downloads`) with a sanitized, collision-free filename.

The find bar (`/` or `<C-f>`) displays live match counts (`1 match`, `N matches`, or `>1000`). Press `'` in `Normal` mode for link-only quick find (`a[href]` text): matches are highlighted with live counts, `<C-g>`/`<F3>` and `<C-S-g>`/`<S-F3>` cycle matches, `<Return>` clicks the active link, and `<Esc>` clears highlights.

## Command-line completion

Press `:` in Normal mode and type a command prefix. For example, `:bo` offers `bookmark` and `bookmarks`. Built-in commands, aliases and commands registered with `b.cmd.create` share the menu. Type a space to see arguments, such as the choices for `:clear ` or `:perm allow `.

| Key | Action |
| --- | --- |
| Tab, Ctrl-N or ↓ | Preview the next match |
| Shift-Tab, Ctrl-P or ↑ | Preview the previous match |
| Ctrl-Y | Accept the preview or first match and keep editing |
| Ctrl-E | Restore what you typed and dismiss the menu |
| Enter | Run the line as displayed |
| Escape | Cancel the command |

No match is selected initially. Pressing Enter on `:clear ` leaves browsing data intact. To open the bookmarks sidebar, type `:sidebar bo`, press Tab, then Enter.

Use `o`, `:open` or `:tabnew` to match bookmark titles, URLs and recent history. Press Enter without choosing a match to open or search for your original text. Type `!` to complete a configured search shortcut. Suggestions stay local. Private tabs and windows skip saved pages and container names.

In `:` command mode, `Up` and `Down` cycle command history (matching the typed prefix when non-empty and restoring your draft past the newest entry), and `Ctrl-R` opens reverse substring search across prior commands (`Ctrl-R`/`Down`/`Tab`/`Ctrl-N` cycle older matches, `Ctrl-Y` accepts into the command line, `Enter` executes the highlighted match, `Ctrl-E` restores your input). Normal command history persists in `history.sqlite3` (up to 500 entries) and is cleared by `:history clear` and `:clear all`. Private tabs and windows keep command history in memory only and clear it when the last private tab closes or on `:clear all` in a private window.

## Passwords and one-time codes

Autofill skips fields marked `new-password` or `one-time-code`. It checks the main page first, then up to 32 direct, visible same-origin login frames. It skips sandboxed and srcdoc frames. Open an external login provider in its own tab.

Focusing a field marked `new-password` suggests `:pw gen` in the status bar. Generation skips fields marked `current-password` and checks HTML length and pattern constraints before filling. The site may enforce other rules at submission.

On a non-private HTTPS or loopback page, fill the username and password, then run `:pw save` before submitting. Confirm the host and account in the dialog. This creates a single-line `pass` entry at `host/username`. Use `:pw update` to replace one. Edit entries containing notes or OTP settings in pass itself. Both commands send the password on stdin and are available as `pw_save` and `pw_update`.

Use `:pw otp` to fill a visible `autocomplete="one-time-code"` field on the main page or `:pw otp copy` to copy a code for 30 seconds. Both require HTTPS or loopback. Bind `pw_otp` and `pw_otp_copy` in Lua. The browser asks rbw, bw or pass-otp for a six to eight digit code. It never requests the seed.

With `pass`, use `host/account.gpg` in the password store for multiple logins. Include the port for a non-default port. Type `:pw`, filter by account, then use Ctrl-N, Ctrl-P and Return. Escape cancels. Only the chosen file is decrypted. One account opens directly. A host directory takes precedence over a flat `host.gpg` entry. The first line of a `pass` entry is the literal password. A later `username:`, `user:` or `login:` field overrides the filename. OTP-only URIs cannot be filled as passwords. Other providers use their existing single-login lookup.

Password management delegates strictly to external CLI tools and never reads `~/.mozilla/firefox/` or writes passwords to SQLite or logs. Passwords pass through memory during lookup and fill. Configure `b.opt.password_provider` (`"auto"`, `"rbw"`, `"bw"`, `"pass"`, `"keepassxc"`, `"secret-tool"`, or `"custom"`), `b.opt.password_db` (`.kdbx` path for `keepassxc-cli`), and `b.opt.password_command` (shell command receiving `BROWSER_HOST` for `custom`). For libsecret, store entries with `secret-tool store --label=example.com host example.com`. Run `:pw` / `:pw fill`, `:pw user`, or `:pw copy` (auto-clears the clipboard after 30 seconds only if unchanged), or `:pw gen [len]` (CSPRNG `/dev/urandom`, default 16, clamped `8..=128`) to fill visible password inputs and copy to clipboard with the same 30-second auto-clear. To migrate saved Firefox logins safely, export them manually as CSV from `about:logins` and import into `rbw`, `keepassxc-cli`, `pass`, or `secret-tool`, then delete the temporary CSV.

## History, sessions and downloads

Use Ctrl-B or `:bookmarks` for bookmarks, Ctrl-H or `:history` for history, Ctrl-J or `:downloads` for downloads and `:pw list` for passwords. Ctrl-Shift-B and Ctrl-Shift-O also toggle the bookmarks sidebar.

In the sidebar, use `j` and `k` to move, `/` to filter and Return to finish filtering. Press `l` or Return on a group to expand or collapse it, or on a page to open it. Press `q` to close the sidebar.

With the bookmarks or history list focused, select a page and use these keys.

| Key | Action |
| --- | --- |
| `o` | Open in the current tab |
| `t` | Open and switch to a new tab |
| `v` | Open a background tab and keep focus in the list |
| `yy` | Copy the URL |
| `dd` | Delete the bookmark or remove all history visits to this exact URL |
| `r` | Rename a bookmark inline. Return saves and Escape cancels |
| `u` | Undo the most recent bookmark deletion in this window |

Press Escape to cancel a pending `d` or `y`. Moving to another row also cancels it. Group headings cannot be deleted. Search and rename fields accept these keys as text.

Each window remembers its last 50 deleted bookmarks until it closes. Undo preserves the original title and position and leaves any newer save of that URL intact. History deletion is permanent and leaves tab navigation intact. Private tabs can open and copy pages but cannot change saved bookmarks or history. New tabs inherit the active tab’s container and privacy setting.

Open the combined inline picker with `:pick` or `b.picker.open("all")`. Use `<Down>` / `<C-n>` and `<Up>` / `<C-p>` to move, `<Return>` to open or jump to a tab, `<C-Return>` or `<S-Return>` to open in a new tab, and `<Esc>` to close.

Press `f` in `Normal` mode to render prefix-free home-row link hints (`Mode::Hint`), or `F` to open the hinted link in a new tab. Use `<BS>` to step back and `<Esc>` to cancel.

In `Normal` mode, Vim marks save and jump to exact vertical scroll positions while preserving `'` for link-only quick find:

| Key / Command | Action |
| --- | --- |
| `ma`–`mz` | Save a tab-local mark for the current URL and scroll position |
| `` `a ``–`` `z `` | Jump to a local mark on the same tab and URL |
| `mA`–`mZ` | Save a global mark with URL, container, and scroll position (SQLite for normal tabs, in-memory for private tabs) |
| `` `A ``–`` `Z `` | Jump to a global mark (switching and waking a matching tab, or opening a new tab) |
| ``` `` ``` | Return to the previous position before the last mark jump |
| `:marks` / `:sidebar marks` | Toggle the left Marks sidebar (`local` and `global` groups, `o`/`Return` jump, `yy` copy URL, `dd` delete, `/` filter, `q`/`Esc` close; bind `toggle_marks_sidebar` in Lua) |
| `:delmarks <letters>` | Delete matching local (`a-z`) and global (`A-Z`) marks |

Global marks require `http://` or `https://` URLs without userinfo or control characters. Private global marks and private previous-mark state stay strictly in memory and clear when the last private tab closes or on `:clear all` in a private window. Normal `:clear all` clears persisted global marks and normal tabs' local marks.

In `Normal` mode, `<C-o>` jumps backward and `<C-i>` jumps forward through the session jumplist (recorded on forward navigations and mark jumps, reusing open tabs or restoring scroll position in the originating tab). Run `:jumps` to inspect and pick entries via the inline fuzzy picker. Private tabs keep a separate in-memory jumplist cleared when the last private tab closes or on `:clear all` in a private window; normal `:history clear` and `:clear all` clear the normal jumplist.

Non-default containers display `[<container>]` badges in the tab strip, and private tabs display `[P]`. Multi-window session restore persists non-private tabs per `window_id` when `b.opt.restore_session` is `true` (default). On startup, only the active restored tab creates a live `WebView`; restored background tabs stay unloaded (`[zzz]`) with their saved URL, title, container, pin, back/forward URLs, and scroll position until selected. Run `:import firefox [path]` (from a non-private tab) to copy `places.sqlite` (and optional `-wal`/`-shm` sidecars) to a private temp snapshot and idempotently import `http(s)` bookmarks and history without touching credentials, cookies, or Firefox's live database. Closing a normal window while another remains drops that window from the saved session, and quitting saves every open normal window. Legacy single-window `session_tabs` tables migrate automatically into window `1`. Explicit privacy clearing commands are `:history clear`, `:cookies clear`, `:cache clear`, `:session clear` (alias `:session-clear`), and `:clear <history|cookies|cache|session|all>` (bare `:clear` is rejected to avoid accidental wipes). Named sessions reuse lazy restore: `:session save <name>`, `:session load <name>`, `:session list`, and `:session delete <name>` (disabled in private windows; private tabs are excluded on save and preserved untouched on load; `:session clear` leaves named sessions intact while `:clear all` deletes them). In private windows, history and session clears refuse to touch the persistent SQLite database, while cookie/cache/all clears apply only to the private ephemeral session (and private in-memory permissions and zoom levels for `all`). In normal windows, `:cookies clear` targets opened normal container sessions without deleting unopened container `data_dir` directories (so IndexedDB/localStorage remain intact) and reports any unopened containers or open private tabs left untouched; `:cache clear` removes unopened container `cache_dir` directories and clears disk/memory cache on opened normal sessions; `:clear all` clears persistent history, saved session, site permissions, shield overrides, site zoom levels, unopened container data/cache directories, and all website data on opened normal sessions. Zoom levels persist per host in SQLite (in-memory only for private tabs, cleared when the last private tab closes or by `:clear all` in a private window).

Press `<C-j>` or run `:downloads` to view tracked downloads and the active download directory. Download progress, completion, cancellation, and failure notices appear in the status bar. With focus in the Downloads sidebar list (not the `/` filter input), use `o`/`<Return>` to open a finished file, open the `dir` row folder, or retry a failed/cancelled `http(s)` download; `O` to open the containing folder; `c`/`x` to cancel an active download; `r` to retry a failed/cancelled download; and `y` to copy the destination path. Opening executable/script filenames, symlinks, or non-regular files is refused with a status warning pointing to `O`. Private and normal download views are strictly isolated (private windows and private tabs only show, cancel, and retry private downloads). Retries apply `sanitize_navigation_url` to the initial URL but run via `NetworkSession::download_uri`, which bypasses per-tab content blockers and redirect policy checks. WebKitGTK 6.0 exposes `cancel` only (no native pause/resume API), so vim-browser supports cancel and retry rather than pause/resume.

Links with `target="_blank"` and `window.open` popups open in a related tab sharing the parent tab container and private flag, and `window.close()` closes the popup tab.

Site permission requests (notifications, geolocation, media, clipboard, device info, and pointer lock) are denied quietly by default with a status notice, and `query-permission-state` answers fail-closed (`granted` or `denied`, never `prompt`) using private in-memory permissions for private tabs (note `set_javascript_can_access_clipboard(false)` remains unconditionally set). Use `:perm allow [kind]`, `:perm deny [kind]`, and `:perm list` to manage the persisted per-host allowlist. `b.opt.cookie_policy` selects `"itp"` (default; WebKitGTK ITP overrides `NoThirdParty`), `"block_third_party"` (disables ITP so `CookieAcceptPolicy::NoThirdParty` takes effect), or `"block_all"` (`CookieAcceptPolicy::Never`). Persistent credential storage is disabled, and WebKitGTK privacy flags enable `GlobalPrivacyControl` while disabling `SpeculationRulesPrefetch`, `PrivateClickMeasurement`, and `SKAttribution`.

Use `b.keymap.del` to remove a default, `b.keymap.set` to override one, or `b.opt.firefox_defaults = false` to strip only default bindings while keeping custom mappings. Reloading evaluates `init.lua` against a fresh staged state and callback table. If execution fails, the previous live options, keymap, commands, autocmds, and Lua callbacks remain untouched.

## Privacy, reading and navigation

Set `b.opt.auto_update_filters = true` to check for daily filter updates. The browser checks once a minute while a normal window has a normal tab and blocking is enabled. A failed download can retry after an hour. The default is off. Use `:shield update` for an immediate refresh.

Set `b.opt.cookie_block_hosts = { "tracker.example" }` and restart to suppress outgoing HTTP cookies for exact destination hosts. List subdomains separately. This rule remains active with shields off. It does not erase cookies or stop page scripts from accessing them. Use the global `cookie_policy` for storage restrictions.

`:spell` toggles WebKit spellchecking across all windows. Bind `toggle_spellcheck`, or set `b.opt.spellcheck = true` to enable it at startup and on `:source`. Install an Enchant dictionary matching the system locale. The C locale uses `en_US`. If there is no matching dictionary, `:spell` explains what to install.

`:mute` toggles sound for the active tab. The tab label shows `[muted]` or `[audio]`. Use `:play` to pause playing audio and video on the main page or request playback of the first available source. Bind `toggle_mute` and `toggle_playback` in Lua.

Inline PDFs use WebKit's PDF.js viewer when available. Use the browser's zoom keys or the viewer's page controls. Responses marked as attachments follow the download path.

`:pin` or the `toggle_pin` action moves the current tab into the pinned group on the left. Pinned tabs resist closing and stay in their group when reordered. Use `:pin` again to unpin. Only normal tabs persist with session restore.

Session restore saves up to 50 HTTP(S) navigation URLs in each direction and the current page's vertical scroll position. After restart, `H` and `L` can reload these URLs. The browser does not save POST bodies, field values, or WebKit's serialized session. Same-document app state and scroll positions inside nested panels are outside this restore format. `:history clear` also removes saved navigation.

## Tab hibernation

Run `:hibernate` to unload eligible background pages in this window. Sleeping tabs stay in place with a `[zzz]` label. Select one with `gt`, `gT`, the tab picker or a click to reload it. Closing the active tab also wakes a sleeping neighbor if it becomes the selected tab.

Automatic hibernation is off by default. For a 30-minute idle timeout and an optional Normal-mode shortcut, add these lines to `init.lua` and run `:source`.

```lua
b.opt.hibernate_after_secs = 1800
b.keymap.set("n", "<Leader>zh", "hibernate")
```

Set the timeout to `0` to disable the timer across windows. The manual command still works. The timer checks background tabs at intervals of up to 30 seconds.

The browser skips active, pinned and private tabs. It also skips pages that are loading, playing media, capturing audio or video, downloading, using the inspector or associated with popups. Only ordinary HTTP(S) pages with a successful safety check qualify. Frames, edited fields, editable content, reader mode and non-GET navigations can keep a page awake.

Wake restores the URL in the original container, mute setting, navigation history and vertical scroll position. The page may need a network connection. JavaScript memory, app-specific drafts and nested scroll positions can be lost. Pin tabs that hold work you cannot reload. Hibernation releases the WebKit view. The operating system may keep shared processes and caches in memory.

## Platform limits

The tested WebKitGTK 2.54.5 build exposes neither `PublicKeyCredential` nor `navigator.credentials` on a secure loopback page. Passkeys are unavailable in this build. DNS follows the system resolver. The browser has no separate DNS-over-HTTPS setting.
