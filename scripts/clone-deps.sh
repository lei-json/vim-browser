#!/usr/bin/env bash
# Clone the 10 upstream toolchain/skill repos into repos/.
# Safe to re-run: existing clones are fetched rather than overwritten.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST="$ROOT/repos"
mkdir -p "$DEST"

repos=(
  "https://github.com/antithesishq/bombadil.git|bombadil"
  "https://github.com/poteto/brainmaxxing.git|brainmaxxing"
  "https://github.com/cursor/plugins.git|cursor-plugins"
  "https://github.com/xai-org/grok-build.git|grok-build"
  "https://github.com/xai-org/grok-build-plugin-cc.git|grok-build-plugin-cc"
  "https://github.com/poteto/how.git|how"
  "https://github.com/poteto/noodle.git|noodle"
  "https://github.com/poteto/plugins.git|poteto-plugins"
  "https://github.com/poteto/verification-skill-example.git|verification-skill-example"
  "https://github.com/xai-org/plugin-marketplace.git|xai-plugin-marketplace"
)

for entry in "${repos[@]}"; do
  url="${entry%%|*}"
  name="${entry##*|}"
  target="$DEST/$name"
  if [[ -d "$target/.git" ]]; then
    echo "fetching $name (already cloned)"
    git -C "$target" fetch --all --prune
  else
    echo "cloning $name"
    git clone "$url" "$target"
  fi
done

echo "Done. Upstream repos are in $DEST"
