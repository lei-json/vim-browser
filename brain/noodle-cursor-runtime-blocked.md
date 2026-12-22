# Noodle Cursor runtime blocked

Noodle v0.1.5 (and current main) accepts `runtime.default = "cursor"` and `CURSOR_API_KEY`, but **CursorBackend is a stub**. Real cloud dispatch is poteto/noodle plan **#69** (`brain/plans/69-cursor-dispatcher` in that repo).

Until #69 ships, overnight Noodle on Cursor cloud does not work. Process providers (`claude`, `codex`) work today. Local `cursor-agent` is not a Noodle provider.

This workspace waits on #69; Claude/Codex are intentionally unwired.
