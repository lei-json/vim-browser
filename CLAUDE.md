# Workflow

Task entry is `/poteto-mode`. It picks a playbook and runs the other skills. Noodle stays the unattended backlog and stays idle until poteto/noodle Cursor cloud dispatch (#69) ships and `CURSOR_API_KEY` is set. Do not wire Claude/Codex into Noodle unless that policy changes.

Installed skills to use, not copy: `/how`, `/why`, `/interrogate`, `/deslop`, `/show-me-your-work`, Thermos, `verify-this`. No project verification skill until there is an app.

# Brain

The `brain/` directory is an Obsidian vault — persistent memory across sessions.

- **Read first.** Read brain files relevant to your task before acting.
- **Write** after mistakes, corrections, or notable codebase learnings.
- **Structure:** One topic per file. Directories with `[[wikilink]]` indexes — no inlined content.
- **Maintain:** Delete outdated notes and stale artifacts.
