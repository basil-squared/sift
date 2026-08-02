# Packaging

## Cutting a release

1. Update `CHANGELOG.md`.
2. Bump the version in **three** places — they must agree or the AUR packages
   install a binary that reports the wrong version:
   - `Cargo.toml` (`workspace.package.version`)
   - `package.json`
   - `src-tauri/tauri.conf.json`
3. Commit, tag, push:
   ```sh
   ./packaging/bump-version.sh 0.2.0
   git commit -am "Release 0.2.0"
   git tag -a v0.2.0 -m "Sift 0.2.0"
   git push && git push --tags
   ```
4. The release workflow builds Linux, Windows, and both macOS architectures,
   then opens a **draft** release. Check the artifacts, then publish.
5. Update the AUR packages (below).

## AUR

Three packages, the standard Arch trio:

| Package | Source | Who it's for |
|---|---|---|
| `sift` | Tagged source tarball | Most people. Builds from the release. |
| `sift-bin` | The `.deb` from the release | People who don't want a 10-minute Rust build. |
| `sift-git` | `main` | Anyone tracking development. |

They `provides`/`conflicts` each other, so only one can be installed at a time.

### Publishing an update

The PKGBUILDs here are the source of truth; the AUR repos are checkouts you
push to. First time:

```sh
git clone ssh://aur@aur.archlinux.org/sift.git aur-sift
```

Then for each release:

```sh
cd aur-sift
cp ../sift/packaging/aur/sift/PKGBUILD .

# Real checksums, not SKIP. This downloads the tarball and rewrites the line.
updpkgsums

# .SRCINFO is what the AUR web interface reads. Out-of-date .SRCINFO is the
# single most common reason an AUR submission is rejected.
makepkg --printsrcinfo > .SRCINFO

# Build in a clean chroot, not on your own system. A build that succeeds only
# because of something already installed locally will fail for everyone else.
extra-x86_64-build

namcap PKGBUILD sift-*.pkg.tar.zst

git add PKGBUILD .SRCINFO
git commit -m "Update to 0.2.0"
git push
```

`sift-git` doesn't need a version bump — `pkgver()` derives it from
`git describe`. Push it only when the PKGBUILD itself changes.

### Why `sha256sums=('SKIP')` is in this repo

These files are templates. `updpkgsums` fills in real hashes at publish time,
against the artifact that actually exists. Committing a hash here would mean
committing a hash for a tarball that hasn't been generated yet.

**Do not push `SKIP` to the AUR** for the non-git packages. It disables
integrity checking for everyone who installs.

### Things that will bite you

**`npm ci` needs network in `prepare()`.** `makepkg` allows this; `build()` is
expected to work offline, which is why the Rust dependencies are fetched in
`prepare()` too and `build()` passes `--frozen`.

**Icon names must match the desktop file.** `Icon=com.morweneclipsed.sift`
means the installed PNG has to be `com.morweneclipsed.sift.png`, not
`sift.png`. Tauri's bundler names them after the product, so `sift-bin`
copies them to the right name after extraction.

**`--no-bundle`, not `-b none`.** The `-b` flag only accepts `deb`, `rpm`, and
`appimage`. Arch doesn't want any of those — the PKGBUILD installs the binary
itself.

**Test the `sift-bin` deb path after the first real release.** The filename
(`Sift_${pkgver}_amd64.deb`) comes from Tauri's bundler and is worth verifying
against an actual artifact rather than assumed.

## Other distributions

Nothing is set up for these, but the pieces are here if you want them:

- `packaging/linux/sift.desktop` and the AppStream metainfo are distro-agnostic.
- The release workflow already produces `.deb`, `.rpm`, and AppImage.
- Flatpak would need a manifest plus vendored Rust and npm sources, since the
  Flatpak builder runs offline. That's a real chunk of work, not a config file.
