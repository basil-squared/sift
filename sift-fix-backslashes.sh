#!/usr/bin/env bash
# Repairs directories named `Artist\Album` — created by a Sift bug where the
# Windows path separator leaked into remote paths — into proper `Artist/Album`
# nesting.
#
# Dry run first (default):
#   bash sift-fix-backslashes.sh /mnt/media/music
#
# Then commit:
#   bash sift-fix-backslashes.sh /mnt/media/music --apply

set -euo pipefail

ROOT="${1:-}"
APPLY=0
[[ "${2:-}" == "--apply" ]] && APPLY=1

[[ -n "$ROOT" && -d "$ROOT" ]] || { echo "usage: $0 <library-root> [--apply]" >&2; exit 1; }

say() { printf '\033[35m%s\033[0m\n' "$*"; }

if [[ $APPLY -eq 0 ]]; then
  say "DRY RUN — nothing will move. Add --apply to commit."
fi

count=0
merged=0

# -maxdepth 1: only the top level is affected. A backslash deeper in the tree
# is a legitimate part of a filename and must be left alone.
while IFS= read -r -d '' dir; do
  base="$(basename "$dir")"
  [[ "$base" == *\\* ]] || continue

  # Split on the FIRST backslash only. Album titles can legitimately contain
  # one, and the bug only ever inserted a separator between artist and album.
  artist="${base%%\\*}"
  album="${base#*\\}"

  [[ -n "$artist" && -n "$album" ]] || { echo "  skipping odd name: $base"; continue; }

  target="$ROOT/$artist/$album"
  count=$((count + 1))

  if [[ -e "$target" ]]; then
    echo "  MERGE  $base"
    echo "      -> $artist/$album  (destination exists)"
    merged=$((merged + 1))
    if [[ $APPLY -eq 1 ]]; then
      mkdir -p "$target"
      # -n: never overwrite an existing file. Anything that collides stays put
      # in the old folder so you can look at it yourself.
      cp -rn "$dir"/. "$target"/ 2>/dev/null || true
      rmdir "$dir" 2>/dev/null && echo "      removed empty source" \
        || echo "      source kept — it still has files that would have overwritten"
    fi
  else
    echo "  MOVE   $base"
    echo "      -> $artist/$album"
    if [[ $APPLY -eq 1 ]]; then
      mkdir -p "$ROOT/$artist"
      mv "$dir" "$target"
    fi
  fi
done < <(find "$ROOT" -maxdepth 1 -mindepth 1 -type d -print0)

echo
say "$count mangled folders found, $merged of them would merge into existing artists"

if [[ $APPLY -eq 1 ]]; then
  # The bug also left every file with mtime 0, which shows as "57 years ago".
  # There's no correct value to restore, so stamp them as now — at least the
  # library sorts sensibly and the dates stop being nonsense.
  say "Stamping epoch-zero timestamps to now"
  find "$ROOT" -newermt "@0" ! -newermt "@86400" -exec touch {} + 2>/dev/null || true

  say "Done. Trigger a Jellyfin library scan, then verify a few albums."
else
  echo
  echo "Rerun with --apply to make these changes."
fi
