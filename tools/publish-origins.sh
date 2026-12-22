#!/usr/bin/env bash
# Publish every local origin package to R2. Small packages go first so the
# engine weights upload last.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PY="$ROOT/tools/publish-origin.py"
VERSION="${VERSION:-$(date +%F)}"

publish() {
  local kind="$1" name="$2" dir="$3"
  python3 "$PY" "$kind" "$name" "$dir" "$VERSION"
}

for name in vi-VN en-US; do
  publish adapters "$name" "$ROOT/origins/adapters/$name"
done
for dir in "$ROOT"/origins/voices/*; do
  [ -d "$dir" ] || continue
  publish voices "$(basename "$dir")" "$dir"
done
for dir in "$ROOT"/origins/packs/*; do
  [ -d "$dir" ] || continue
  publish packs "$(basename "$dir")" "$dir"
done
publish scripts relibrary "$ROOT/library/scripts/relibrary"
for name in openrouter gemini vieneu chatterbox; do
  publish engines "$name" "$ROOT/origins/engines/$name"
done
