# vim-browser

Minimal Linux-only browser built on Wayland, GTK4, WebKitGTK 6.0, SQLite, and LuaJIT (`mlua`). Combines Firefox Linux default keybinds and Neovim-style modal Lua customization with native `adblock-rust` filtering and strict privacy defaults.

See [BROWSER.md](BROWSER.md) for architecture, XDG paths, keybinds, commands, and Lua configuration. See [CHANGELOG.md](CHANGELOG.md) for release notes.

## Dependencies (Arch Linux)

```bash
sudo pacman -S webkitgtk-6.0 gtk4 luajit sqlite curl
```

Optional password manager CLI adapters: `rbw`, `bitwarden-cli`, `pass`, `keepassxc`, or `libsecret` (`secret-tool`). Optional filter converter runtime: `python`.

## Build and Run

```bash
cargo build --release --workspace
./target/release/vim-browser
```

On first launch, `vim-browser` creates `~/.config/vim-browser/init.lua` (mode `0600`) from the commented starter template in [examples/init.lua](examples/init.lua) without overwriting an existing file. Edit it to customize options, keybinds, commands, and autocmds, then run `:source` or `:reload-config`.

## Tests

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python3 -m unittest scripts/test_update_filters.py -v
python3 scripts/test-webkit-security.py
```

## Arch Linux / AUR

Packaging files live under [packaging/](packaging/):

- `packaging/aur/PKGBUILD` and `packaging/aur/.SRCINFO` for `vim-browser-git`
- `packaging/aur/vim-browser/PKGBUILD` and `packaging/aur/vim-browser/.SRCINFO` for tagged `vim-browser` releases
- `packaging/io.github.lei_json.vim_browser.desktop` and `packaging/io.github.lei_json.vim_browser.svg`

On startup, `vim-browser` checks its executable directory, then `/usr/lib/vim-browser/libbrowser_adblock.so`, and falls back to `$XDG_DATA_HOME/vim-browser/extensions/libbrowser_adblock.so`.

## License

MIT. See [LICENSE](LICENSE).
