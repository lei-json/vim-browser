# Antigravity (`agy`) integration and Cursor sync

- Global MCP config: `~/.gemini/config/mcp_config.json` symlinks to `~/.cursor/mcp.json` so Cursor and `agy` share global MCP servers live.
- Global personal skills: `~/.gemini/config/skills.json` registers `~/.agents/skills` and `~/.cursor/skills` across all projects.
- Workspace skills: `.agents/skills.json` loads `.cursor/skills` alongside `.agents/skills` (for example `/create-verification-skill` output). Cursor reads both directories natively.
- Cursor plugins (`pstack`, `thermos`, `cursor-team-kit`, local `how`): run `sync-cursor-agy` (`./scripts/install-agy-plugins.sh`) after plugin updates. It resolves the newest hash dir, copies `.cursor-plugin/plugin.json` to root `plugin.json`, and mirrors distinct repo `.cursor/mcp.json` into `.agents/plugins/cursor-mcp-sync/`.
- Limits: multi-model Task routing and Cursor model slugs in `pstack` remain Cursor-oriented (`~/.cursor/rules/pstack-models.mdc` is not read by `agy`).
