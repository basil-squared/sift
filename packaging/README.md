# Packaging

## Cutting a release

Tagging is automatic. Bump the version, push to `main`, and the rest happens:

```sh
./packaging/bump-version.sh 0.2.0
# edit CHANGELOG.md
git commit -am "Release 0.2.0"
git push
```

Then:

1. **CI runs.** Format, clippy, tests, frontend checks, live transfer tests
   against a real sshd, and a PKGBUILD lint.
2. **If CI passes**, `tag.yml` reads the version out of `Cargo.toml`. If no
   `v0.2.0` tag exists yet, it creates and pushes an annotated one.
3. **The release build runs** across Linux, Windows, and both macOS
   architectures, and opens a **draft** release.
4. **You review the artifacts and publish.** This step is deliberately manual —
   everything up to it is reversible, and publishing isn't.
5. **Update the AUR packages** (below).

Pushing to `main` without changing the version does nothing: the tag already
exists, the job reports "no new tag", and no release is built.

### Why it's built this way

**Tagging is triggered by CI succeeding, not by the push itself.** A tag is what
people install from, so tagging a commit whose tests failed would produce a
release nobody can trust.

**`tag.yml` calls `release.yml` directly rather than letting the tag push
trigger it.** Pushes made with `GITHUB_TOKEN` deliberately do not fire other
workflows — that's GitHub's recursion guard. A tag created by a workflow would
otherwise sit there and never build anything. Calling the reusable workflow
sidesteps it without needing a personal access token in secrets.

**The version is verified across all four files before tagging**, so a tag can
never point at a tree where `Cargo.toml` and `tauri.conf.json` disagree.

### Building a tag by hand

If you need to rebuild an existing tag — a failed runner, a flaky upload — use
the Release workflow's **Run workflow** button and give it the tag name. It
checks out that tag explicitly rather than whatever `main` currently is.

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
