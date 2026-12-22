# poteto-agent-workflow (grokathon checkout)

Skills, brain vault, and Noodle config for Lauren Tan’s agentic engineering stack. No app code.

Interactive work: **pstack** on `cursor-agent`. Overnight: **Noodle → Cursor cloud** when that dispatcher ships.

## Machine setup (Arch / this box)

Already done here:

- `cursor-agent` (interactive agents)
- `noodle` v0.1.5 at `~/.local/bin/noodle`

Plugins (done on this box):

- Marketplace: `cursor-plugins` → `https://github.com/cursor/plugins`
- Enabled in `.cursor/settings.json`: **pstack**, **thermos**, **cursor-team-kit**, **how**
- Cache: `~/.cursor/plugins/cache/cursor-public/{pstack,thermos,cursor-team-kit}/`
- Local: `~/.cursor/plugins/local/how/`
- Models: `~/.cursor/rules/pstack-models.mdc` (budget `large`)
- Claude Code also has user-scope `pstack@cursor-plugins`

Optional later (app / verification tooling): Playwright, Bombadil, linters, formal tools — not required for the skill loop itself.

## Noodle overnight — blocked on #69

`runtime.cursor` + `CURSOR_API_KEY` are prepared in `.noodle.toml`, but **Noodle’s CursorBackend is still a stub** (poteto/noodle plan **#69**). Do not run `noodle start` for Cursor cloud until that lands.

When it does:

1. Create a **Cloud Agents** API key: [dashboard → Cloud Agents → My Settings → API Keys](https://cursor.com/dashboard?tab=cloud-agents) (not the generic settings key).
2. `export CURSOR_API_KEY=...`
3. Set `runtime.default = "cursor"` and `runtime.cursor.repository` in `.noodle.toml`.
4. `noodle start`

Claude/Codex process providers work today but are intentionally unused here.

## Reuse on other projects

```bash
cp -a ~/Templates/poteto-agent-workflow/. /path/to/new-project/
# then follow UNPACK.md in that template
```

## What's in this repo

- `brain/`, `.agents/skills/`, `.claude/` (hooks)
- `AGENTS.md`, `CLAUDE.md`, `.noodle.toml`, `adapters/`, `todos.md`
- `scripts/clone-deps.sh` — optional upstream clones (not required for marketplace installs)

Upstream clones are gitignored. Prefer installing **pstack** / **thermos** from `cursor/plugins` rather than vendoring.
