#!/usr/bin/env bash
# Keeps the version in sync across the four places that carry it.
# Getting these out of step ships a binary that reports the wrong version and
# an AUR package that installs it under a different one.
#
#   ./packaging/bump-version.sh 0.2.0

set -euo pipefail

VERSION="${1:-}"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || {
  echo "usage: $0 <major.minor.patch>" >&2
  exit 1
}

cd "$(dirname "$0")/.."

# Workspace version — only the one under [workspace.package], not any dependency.
python3 - "$VERSION" <<'PY'
import re, sys, json, pathlib
v = sys.argv[1]

p = pathlib.Path("Cargo.toml")
s = p.read_text()
s = re.sub(r'(\[workspace\.package\][^\[]*?version = ")[^"]+(")', rf'\g<1>{v}\g<2>', s, flags=re.S)
p.write_text(s)

p = pathlib.Path("package.json")
c = json.loads(p.read_text())
c["version"] = v
p.write_text(json.dumps(c, indent=2) + "\n")

p = pathlib.Path("src-tauri/tauri.conf.json")
c = json.loads(p.read_text())
c["version"] = v
p.write_text(json.dumps(c, indent=2) + "\n")

for f in ("packaging/aur/sift/PKGBUILD", "packaging/aur/sift-bin/PKGBUILD"):
    p = pathlib.Path(f)
    s = p.read_text()
    s = re.sub(r"^pkgver=.*$", f"pkgver={v}", s, count=1, flags=re.M)
    s = re.sub(r"^pkgrel=.*$", "pkgrel=1", s, count=1, flags=re.M)
    p.write_text(s)
PY

# Cargo.lock records the workspace version too; refresh it without touching
# anything else.
cargo update --workspace --offline 2>/dev/null || cargo update --workspace

echo "Bumped to $VERSION:"
grep -m1 '^version' Cargo.toml
grep -m1 '"version"' package.json
grep -m1 '"version"' src-tauri/tauri.conf.json
grep -m1 '^pkgver=' packaging/aur/sift/PKGBUILD
echo
echo "Next: update CHANGELOG.md, then commit and tag v$VERSION"
