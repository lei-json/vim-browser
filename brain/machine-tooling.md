# Machine tooling

Tools persisted globally on this machine across all projects.

- `ast-grep` / `sg`: installed in `~/.local/bin` via `uv tool install ast-grep-cli`; backs `.agents/skills/ast-grep`.
- `noodle`: installed at `~/.local/bin/noodle` (`v0.1.5`), idle until [[noodle-cursor-runtime-blocked]] resolves.
- `gh`, `claude`, `cursor-agent`, `uv`, `cargo`, `node`, `pnpm`: on `PATH`.
- `tmux`: installed (`3.7c` at `/usr/bin/tmux`); used for `control-cli` harnesses, Noodle session inspection (`debugging`, `oops`), and persistent shells.
- `playwright`: install per project in `devDependencies` (not globally); use `/usr/bin/google-chrome-stable` via `channel: "chrome"`.
- `bombadil` (`0.8.0`): installed at `~/.local/bin/bombadil` (`npm install -g --prefix ~/.local @antithesishq/bombadil`) for LTL property-based UI fuzzing; add `@antithesishq/bombadil` to project `devDependencies` only when authoring custom TypeScript specs.
