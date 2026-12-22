# Unpack poteto-agent-workflow

## 1. Copy into a project

```bash
cp -a ~/Templates/poteto-agent-workflow/. /path/to/project/
cd /path/to/project
```

Skip overwriting an existing `.git`. Merge `AGENTS.md` / `CLAUDE.md` if the project already has them.

## 2. Machine prerequisites (once)

| Tool | Status / action |
|------|-----------------|
| `cursor-agent` | Interactive pstack host |
| `noodle` ≥ 0.1.5 | `~/.local/bin/noodle` |
| `ast-grep` / `sg` | `uv tool install ast-grep-cli` -> `~/.local/bin` |
| `tmux` | `/usr/bin/tmux` (`control-cli`, Noodle debug, SSH) |
| `bombadil` | `~/.local/bin/bombadil` (`npm install -g --prefix ~/.local @antithesishq/bombadil`) |
| Plugins & MCP | See step 3 and 3b |
| `CURSOR_API_KEY` | Only when overnight works — Cloud Agents key |

## 3. Install plugins (once per machine; enable per project)

Marketplace already added as `cursor-plugins` when set up on this box.

**Cursor / cursor-agent**

- Cached under `~/.cursor/plugins/cache/cursor-public/{pstack,thermos,cursor-team-kit}/`
- `how` lives in `~/.cursor/plugins/local/how/`
- Enable in the project via `.cursor/settings.json` (this template includes pstack, thermos, how, cursor-team-kit)
- Or in a session: `/add-plugin pstack` (and thermos / cursor-team-kit)
- Model routing: `~/.cursor/rules/pstack-models.mdc` (budget `large`) — re-run `/setup-pstack` to change

**Claude Code (optional parallel harness)**

```bash
claude plugin marketplace add cursor/plugins
claude plugin install pstack@cursor-plugins
# thermos is Cursor-marketplace only in the Claude harness list; use Cursor for Thermos
```

## 3b. Antigravity CLI (`agy`) sync

```bash
# Sync plugins, global MCP (~/.cursor/mcp.json), and global skills (~/.gemini/config/skills.json):
sync-cursor-agy
# Or from any unpacked project root:
./scripts/install-agy-plugins.sh
```

- **MCPs:** `~/.gemini/config/mcp_config.json` symlinks to `~/.cursor/mcp.json`. If a project has its own distinct `.cursor/mcp.json`, running the script mirrors it into `.agents/plugins/cursor-mcp-sync/`.
- **Skills:** Template `.agents/skills.json` registers `.cursor/skills` alongside `.agents/skills` for `agy` (Cursor scans both natively). Global personal skills use `~/.gemini/config/skills.json`.
- **Plugins:** Cursor-format plugins need a root `plugin.json`; the script resolves each plugin's newest hash directory, copies `.cursor-plugin/plugin.json`, and runs `agy plugin install`.

**Limits:** multi-model arena/interrogate panels and `poteto-agent`'s Cursor model tiers are not first-class on agy (Gemini model list). Skills still load; run `/poteto-mode` in an `agy` session. `~/.cursor/rules/pstack-models.mdc` is **not** read by agy.

## 4. Overnight loop — blocked until poteto/noodle #69

Noodle’s Cursor cloud dispatcher is still a stub. Leave Noodle idle until #69 ships, then set `CURSOR_API_KEY`, flip `runtime.default` to `cursor`, set `runtime.cursor.repository`, and `noodle start`.

## 5. Day-to-day

- `/poteto-mode` for rigorous work
- Read/write `brain/`
- Backlog in `todos.md`
