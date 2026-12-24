# Changelog

All notable changes to `vim-browser` are documented in this file.

## [0.1.5] - 2026-12-24

### Fixed

- Reload non-builtin Lua modules under `lua/` cleanly on `:source` / `:reload-config`, snapshotting and restoring `package.loaded` atomically on error.
- Fix deterministic `RefCell` `BorrowMutError` panic when pressing `<Esc>` with text in the sidebar search box.
- Fix broken HTTPS-downgrade redirect loop guard in `connect_decide_policy` and remove the duplicate unsafe-scheme check.
- Fix popup counter leaks and stale tab chrome on `connect_create`, and prune `redirect_rewrites` on tab close.
- Isolate private-tab JavaScript permissions in `js_enabled_for_url` using `private_permissions` instead of regular SQLite `site_permissions`, and re-evaluate JS settings across navigations when global `js_enabled = true`.
- Fix dead cross-origin `Referer` stripping on top-level document navigations in `adblock-ext`, guard `g_signal_connect_data` against returning `0`, wrap `destroy_closure` in `catch_unwind`, and stop re-reading malformed runtime config JSON on every request.
- Cap regular file reads in `adblock-ext` (rejecting symlinks/FIFOs), check `symlink_metadata` before directory `chmod`, and remove leaked temp files on `write_bytes_atomic` write/sync errors.
- Apply `is_safe_threat_host` in `build_threat_ws_specs` and reject IPv6 ULA, link-local, and IPv4-mapped local/private addresses.
- Add `--` separators and host/`db_path` guards in CLI password lookups, check `formaction` on submit buttons/inputs, and fix `fill_generated_password_js` breaking on index instead of filled count.
- Canonicalize non-standard IPv4 literals in `filters::parse_origin`, fix download filename capping to 180 UTF-8 bytes, fix SQLite `LIMIT -1` wrap, unify highlight link depth, preserve user keymaps on `firefox_defaults`/`quit_shortcut` toggles, clear pending chords on `b.mode.set` and `del`, validate `b.tab.focus(0)`, and avoid collapsing non-contiguous Alt tab digits in `which-key`.
- Move `adblock-ext` cross-origin permission guards onto `Geolocation.prototype`, `MediaDevices.prototype`, and `Clipboard.prototype`, and pin `adblock = "=0.13.11"`.

### Changed

- Remove dead code (`Action::OpenUrl`, `Key::Named`, `PickerItem.container`, `BindingId`, `BrowserRuntime::eval_for_test`, `CommandEntry._desc`, `HistoryStore::recent_history`, `HistoryStore::clear_history`, legacy TSV `parse_user_data`, `FilterManager.manifest_seq`, `RESOURCES_COMMIT`, unreachable permission arms, and redundant post-rename `chmod` calls).
- Collapse repeated helpers in `window.rs`, `sidebar.rs`, `hints.rs`, `link_find.rs`, `passwords.rs`, and `adblock-ext`.

## [0.1.4] - 2026-12-24

### Added

- Neovim-style highlight groups via `b.set_hl(group, opts)` and `b.get_hl(group)` in `init.lua`, staged atomically on `:source` / `:reload-config` with strict hex color, range, font-name, and link-cycle validation.
- Covers 20 highlight groups across base chrome (`Normal`, `ModeNormal`, `ModeInsert`, `ModeCommand`, `ModeFind`, `ModeHint`, `ModePassthrough`, `StatusLine`, `TabLine`, `TabLineSel`, `ContainerPill`, `ShieldOff`, `CommandPrefix`, `FindPrefix`), hint badges (`HintClick`, `HintNewTab`, `HintYankText`, `HintYankLink`), and link-find (`LinkFindMatch`, `LinkFindActive`).
- Hot-reloads chrome overrides through a dedicated GTK `CssProvider` (`STYLE_PROVIDER_PRIORITY_APPLICATION + 1`) and updates hint / link-find colors live on next use.

## [0.1.3] - 2026-12-24

### Changed

- Restyled click and new-tab hint badges to flat square monochrome (`#000000` background, `#f2f2f2` text and border, `JetBrainsMono` font, `0.04em` letter spacing, subtle drop shadow, `0.4` typed-prefix opacity) matching the application icon and Neovim chrome.

### Fixed

- Set `gtk-interface-color-scheme` dynamically on GTK 4.20+ instead of calling deprecated `gtk-application-prefer-dark-theme`, eliminating the startup GTK deprecation warning while keeping Cargo feature floor `v4_10`.

## [0.1.2] - 2026-12-23

### Changed

- Renamed XDG config, data, and cache directories from `browser` to `vim-browser` (`~/.config/vim-browser`, `~/.local/share/vim-browser`, `~/.cache/vim-browser`).
- Made `examples/init.lua` a fully commented starter template so defaults stay intact out of the box.

### Added

- Automatically seed `$XDG_CONFIG_HOME/vim-browser/init.lua` (mode `0600`, `create_new(true)`) on first launch without ever overwriting an existing file or symlink.

## [0.1.1] - 2026-12-23

### Added

- Monochrome `#000000`/`#f2f2f2` scalable application icon (`packaging/io.github.lei_json.vim_browser.svg`), `Icon=io.github.lei_json.vim_browser` in the desktop entry, and `/usr/share/icons/hicolor/scalable/apps/io.github.lei_json.vim_browser.svg` installation in Arch `PKGBUILD`s.
- Tagged `vim-browser` Arch `PKGBUILD` and `.SRCINFO` under `packaging/aur/vim-browser/`.

## [0.1.0] - 2026-12-23

Initial public Linux release (Wayland, GTK4, WebKitGTK 6.0, SQLite, LuaJIT).

### Added

- Core runtime (`browser-core`) with Firefox Linux default keybinds, Neovim-style modal bindings (`Normal`, `Insert`, `Command`, `Find`, `Hint`, `Passthrough`), atomic LuaJIT (`mlua`) hot reload, container isolation, SQLite WAL history/bookmarks/permissions/multi-window session storage, and external CLI password manager adapters (`rbw`, `bw`, `pass`, `keepassxc`, `secret-tool`, `custom`) with CSPRNG password generation.
- GTK4 / WebKitGTK 6.0 shell (`vim-browser`) with flat square Neovim-style chrome, workspace tab strip, left sidebar (bookmarks, history, passwords, downloads), horizontal `which-key` overlay, inline fuzzy picker, link hints (click and yank), link-only quick find, reader mode overlay, fullscreen origin/exit banner with `<Esc>` exit, view source (2 MiB cap), and safe page saving (`0o600`, `create_new`).
- Web-process adblock extension (`libbrowser_adblock.so`) powered by `adblock-rust` with Tier-1 WebKit Content Blocker JSON rules, Tier-2 ABP/uBlock filter lists (`easylist`, `easyprivacy`, `peterlowe`, 5 uBlock lists, `phishing-filter`, `urlhaus-domains`), commit-pinned SHA-256-verified `resources.json`, dedicated threat engine including `ublock-badware.txt`, unconditional WebSocket threat rules (including IPv4-mapped IPv6), `Sec-GPC`/`DNT` headers, cross-origin `Referer` stripping, and `<a ping>` blocking.
- Privacy defaults including `webrtc_enabled = false`, `media_stream_enabled = false`, `strip_tracking = true`, `https_only = true`, ITP, strict TLS errors, third-party cookie blocking, per-origin `site_permissions` (including `javascript`), `clear_data_on_exit` across all container sessions, private tab non-persistence, and `0700`/`0600` local file permissions.
- Security regression suites: 68 Rust unit tests, `scripts/test_update_filters.py` (5 checks), and `scripts/test-webkit-security.py` (16 headless WebKitGTK 2.54.5 checks).
- Packaging: MIT `LICENSE`, `io.github.lei_json.vim_browser.desktop`, `/usr/lib/vim-browser` extension lookup, and Arch `PKGBUILD`/`.SRCINFO` (`vim-browser-git`).

### Security

- Strict `http://`, `https://`, and `about:blank` navigation allowlist checked before every `load_uri` and popup creation.
- Forced FlatBuffer verification on cached `engine.dat` and `threat-engine.dat` (header version-byte flip before `Engine::deserialize`), 64 MiB cache read cap, and `catch_unwind` across all `extern "C"` entry points.
- Canonical IPv6 and liberal IPv4 (`0x`, octal, decimal, shorthand, IPv4-mapped IPv6) origin normalization and threat matching; fail-closed parsing on malformed URLs and control characters.
- Cross-origin iframe `source_url` derived from `Referer`/`Sec-Fetch-Site` to prevent `Referer` leaks and parent `:shield off` bleed, plus non-configurable permission API guards in cross-origin frames.
- Password autofill origin+port keying, visibility checks (`checkVisibility`, `opacity >= 0.1`, `>= 10x10`, `clip-path`), cross-origin `<form action>` blocking, and metadata-key credential parsing.
- Filter updater hardening (`curl -q`, `SKIP_HOSTS`/TLD/private-IP guards, stricter rule validation, expanded PSL allowlist protection, HTTPS-only redirects, `ws`/`wss` rule generation).
