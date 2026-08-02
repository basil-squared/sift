# Contributing

## Getting it running

You need Rust (stable), Node 22+, and the platform's webview headers.

```sh
# Arch
sudo pacman -S webkit2gtk-4.1 gtk3 libayatana-appindicator librsvg
# Debian/Ubuntu
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev

npm install
npm run tauri dev
```

Optional: `ffmpeg` on PATH enables re-encoding. Without it, compression modes
are detected as unavailable and files upload as-is.

## Before opening a PR

```sh
cargo fmt --all
cargo clippy --workspace --all-targets   # must be warning-free
cargo test --workspace
npx prettier --write "src/**/*.{ts,svelte,css}"
npx svelte-check --tsconfig ./tsconfig.json
```

CI runs all of the above with `-D warnings`, so a warning fails the build.

## Running the live transfer tests

The most failure-prone code — tar streaming, verification, resume, undo,
cancellation — is only covered by tests that need a real SSH server. They're
`#[ignore]` by default so `cargo test` stays offline-friendly.

Point them at any host you can SSH into with a key, ideally a throwaway:

```sh
SIFT_TEST_HOST=127.0.0.1 SIFT_TEST_PORT=22 SIFT_TEST_USER=you \
  cargo test -p sift-transfer --test live_transfer -- --ignored --nocapture
```

They need audio fixtures at `/tmp/mtest` (see `.github/workflows/ci.yml` for
the ffmpeg commands that build them) and they write to `/tmp/mlib*`.

**Do not point them at a real library.** They create and delete directories.

## Where things go

| Crate | Rule |
|---|---|
| `sift-core` | Pure. No network, no writes, no I/O beyond reads. Everything here is unit-testable without a server. |
| `sift-meta` | Outbound lookups only. Rate-limited. Never decides anything — it returns candidates. |
| `sift-transfer` | Anything that connects, encodes, or deletes. |
| `src-tauri` | Command surface. Glue, no logic. If you're writing a conditional here, it probably belongs in a crate. |
| `src` | Renders the plan. Computes nothing. |

The split is load-bearing: `sift-core` produces a `Plan` that is simultaneously
what the UI renders and what the transfer layer consumes, so the preview and the
actual move can never disagree.

## Things worth knowing before changing them

**Destination paths are `String`, not `PathBuf`.** They name a location on a
remote Linux server. `PathBuf::join` uses the *host* separator, so building a
plan on Windows produced `Artist\Album` — one directory with a backslash in its
name. `destinations_never_contain_a_host_separator` guards this.

**Duplicate detection consults the ledger first.** Re-encoding means the file on
the server isn't the size of the file on disk, so size alone stops working.
`.sift-ledger` at the library root records destination path to *source* size.

**Nothing infers "not in MusicBrainz" from a missing release ID.** Most files
don't carry one even when the release exists. That issue is only ever added
after a real lookup.

**Lossy compression and `delete_source` must stay mutually exclusive.**

## Releasing

Bump the version and push to `main`. If CI passes, the tag and the draft
release are created automatically:

```sh
./packaging/bump-version.sh 0.2.0
git commit -am "Release 0.2.0"
git push
```

Versions live in four files and must agree — the bump script handles all of
them, and both CI and the tagging job refuse to proceed if they've drifted. See
[packaging/README.md](packaging/README.md).

## Style

Comments explain *why*, not *what*. If a comment restates the code, delete it.
The valuable ones record a decision, a measured number, or a bug that a naive
change would reintroduce.
