#!/usr/bin/env bash
# Remake the two old workspaces from their JSON configs. Existing workspaces
# are moved into tmp/workspace-backups/<stamp>/ first.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BM="$ROOT/backend/target/debug/bm"
if [ ! -x "$BM" ]; then
  make -C "$ROOT" bm
fi

if [ -f "$ROOT/.env" ]; then
  set -a
  # shellcheck disable=SC1091
  . "$ROOT/.env"
  set +a
fi

STAMP="$(date +%Y%m%d-%H%M%S)"
for name in beyond-myriads vampire-princess-rose-colored-dream; do
  if [ -e "$ROOT/workspaces/$name" ]; then
    backup="$ROOT/tmp/workspace-backups/$STAMP"
    mkdir -p "$backup"
    mv "$ROOT/workspaces/$name" "$backup/$name"
    echo "backed up $name -> $backup/$name"
  fi
  "$BM" --root "$ROOT" create "$name" --config "$ROOT/tools/configs/$name.json"
  for key in OPENROUTER_API_KEY GEMINI_API_KEY; do
    if [ -n "${!key:-}" ]; then
      printf '%s\n' "${!key}" | "$BM" --root "$ROOT" secret set "$name" "$key"
    fi
  done
done
