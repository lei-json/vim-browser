# Workspace Instructions

## Workflow

Task entry is `/poteto-mode` (pstack). It picks a playbook and runs the other skills. Read `brain/principles.md` before acting. Cite the principles that changed a decision.

Noodle (`noodle start`, `todos.md`, `.agents/skills/execute`) is the unattended overnight backlog. **Leave it idle** until poteto/noodle ships Cursor cloud dispatch (plan **#69** — `CursorBackend` is still a stub in v0.1.5) **and** you set `CURSOR_API_KEY` from the Cloud Agents dashboard. Do not fall back to Claude/Codex process providers in this workspace unless you deliberately change that policy.

These skills are installed globally. Do not copy them into `.agents/skills`.

- `/how` — how a subsystem works
- `/why` — why it was built this way
- `/interrogate` — multi-model review of a diff
- `/deslop` — before commit
- `/show-me-your-work` — decision trail for long or unattended work
- Thermos — `thermo-nuclear-review` and `thermo-nuclear-code-quality-review` for a branch audit
- `verify-this` — prove a claim against a fresh local artifact

There is no project verification skill until there is an app. When an app exists, generate one with `/create-verification-skill` and drive it with `control-ui` or `control-cli`. Add `/create-formal-verification-skill` only for a race or invariant tests will not catch.

pstack role models live in `~/.cursor/rules/pstack-models.mdc` (budget `large`). Re-run `/setup-pstack` to change them. Claude Code has a parallel install of pstack and `~/.claude/rules/pstack-models.md`.

# Brain

The `brain/` directory is an Obsidian vault — persistent memory across sessions.

- **Read first.** Read `brain/index.md` and relevant `brain/` files before acting.
- **Write** after mistakes, corrections, or notable codebase learnings.
- **Structure:** One topic per file. Directories with `[[wikilink]]` indexes — no inlined content.
- **Maintain:** Delete outdated notes and stale artifacts.
