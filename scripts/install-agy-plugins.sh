#!/usr/bin/env bash
# Idempotently sync Cursor plugins, MCP servers, and skills into Antigravity CLI (agy).
# Safe to re-run from anywhere; when run in a project dir, also syncs distinct .cursor/mcp.json.
set -euo pipefail

CACHE="${HOME}/.cursor/plugins/cache/cursor-public"
LOCAL="${HOME}/.cursor/plugins/local"
CLAUDE_CACHE="${HOME}/.claude/plugins/cache/cursor-plugins"
AGY_CFG="${HOME}/.gemini/config"
CURSOR_PLUGINS="${CURSOR_PLUGINS:-pstack thermos cursor-team-kit}"
STAGING="$(mktemp -d)"
trap 'rm -rf "$STAGING"' EXIT

mkdir -p "$AGY_CFG" "${HOME}/.agents/skills" "${HOME}/.cursor/skills"

latest_subdir() {
  local dir="$1"
  [[ -d "$dir" ]] || return 1
  find "$dir" -mindepth 1 -maxdepth 1 -type d -printf '%T@ %p\n' 2>/dev/null \
    | sort -rn \
    | head -n 1 \
    | cut -d' ' -f2-
}

install_plugin_dir() {
  local name="$1" src="$2"
  local dest="$STAGING/$name"
  mkdir -p "$dest"
  rsync -a --delete "$src/" "$dest/"
  if [[ -f "$dest/.cursor-plugin/plugin.json" && ! -f "$dest/plugin.json" ]]; then
    cp "$dest/.cursor-plugin/plugin.json" "$dest/plugin.json"
  fi
  if [[ ! -f "$dest/plugin.json" ]]; then
    echo "error: no plugin.json for $name at $src" >&2
    return 1
  fi
  agy plugin install "$dest"
}

# 1. Sync selected Cursor plugins (newest hash dir) or Claude fallback into ~/.gemini/config/plugins/
for name in $CURSOR_PLUGINS; do
  src=""
  if [[ -n "${CURSOR_PLUGINS_HASH:-}" && -d "$CACHE/$name/$CURSOR_PLUGINS_HASH" ]]; then
    src="$CACHE/$name/$CURSOR_PLUGINS_HASH"
  elif src="$(latest_subdir "$CACHE/$name" || true)" && [[ -n "$src" ]]; then
    :
  elif [[ -d "$LOCAL/$name" ]]; then
    src="$LOCAL/$name"
  elif src="$(latest_subdir "$CLAUDE_CACHE/$name" || true)" && [[ -n "$src" ]]; then
    :
  fi

  if [[ -n "$src" ]]; then
    install_plugin_dir "$name" "$src"
  else
    echo "warn: plugin $name not found in Cursor or Claude caches" >&2
  fi
done

if [[ -d "$LOCAL" ]]; then
  while IFS= read -r -d '' local_dir; do
    local_name="$(basename "$local_dir")"
    install_plugin_dir "$local_name" "$local_dir"
  done < <(find "$LOCAL" -mindepth 1 -maxdepth 1 -type d -print0)
fi

# 2. Sync global MCP config (~/.gemini/config/mcp_config.json <-> ~/.cursor/mcp.json)
CURSOR_MCP="${HOME}/.cursor/mcp.json"
AGY_MCP="${AGY_CFG}/mcp_config.json"
if [[ -f "$CURSOR_MCP" ]]; then
  if [[ -L "$AGY_MCP" || ! -e "$AGY_MCP" || ! -s "$AGY_MCP" ]] || cmp -s "$CURSOR_MCP" "$AGY_MCP"; then
    ln -sfn "$CURSOR_MCP" "$AGY_MCP"
  else
    echo "warn: $AGY_MCP differs from $CURSOR_MCP; leaving both untouched" >&2
  fi
elif [[ -s "$AGY_MCP" ]]; then
  mkdir -p "$(dirname "$CURSOR_MCP")"
  ln -sfn "$AGY_MCP" "$CURSOR_MCP"
fi

# 3. Sync global personal skills and installed plugin skills using absolute paths
# (agy does not expand "~" in skills.json). Including plugin skill dirs lets hosts
# that symlink only skills.json (e.g., T3 Code) load them.
{
  printf '{\n  "entries": [\n'
  printf '    { "path": "%s/.agents/skills" },\n' "$HOME"
  printf '    { "path": "%s/.cursor/skills" }' "$HOME"
  for skill_dir in "${AGY_CFG}/plugins"/*/skills; do
    [[ -d "$skill_dir" ]] || continue
    printf ',\n    { "path": "%s" }' "$skill_dir"
  done
  printf '\n  ]\n}\n'
} > "${AGY_CFG}/skills.json"

# 4. Mirror workspace-local .cursor/mcp.json into .agents/plugins/cursor-mcp-sync if distinct
LOCAL_CURSOR_MCP="${PWD}/.cursor/mcp.json"
LOCAL_MCP_PLUGIN="${PWD}/.agents/plugins/cursor-mcp-sync"
if [[ -f "$LOCAL_CURSOR_MCP" ]] && ! { [[ -f "$CURSOR_MCP" ]] && cmp -s "$LOCAL_CURSOR_MCP" "$CURSOR_MCP"; }; then
  mkdir -p "$LOCAL_MCP_PLUGIN"
  cat > "${LOCAL_MCP_PLUGIN}/plugin.json" <<'EOF'
{
  "name": "cursor-mcp-sync",
  "description": "Mirror workspace .cursor/mcp.json into Antigravity"
}
EOF
  cp "$LOCAL_CURSOR_MCP" "${LOCAL_MCP_PLUGIN}/mcp_config.json"
elif [[ -d "$LOCAL_MCP_PLUGIN" ]]; then
  rm -rf "$LOCAL_MCP_PLUGIN"
fi

echo "--- agy plugins ---"
agy plugin list
echo "--- agy mcp ---"
agy mcp list
