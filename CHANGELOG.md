# Changelog

Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Versioning is [semver](https://semver.org/), starting from 0.1.0 — expect
breaking changes between 0.x releases.

## [Unreleased]

## [0.1.0]

First release.

### Added

- Scan a folder, read existing tags, and show the Jellyfin library it would
  build — with the source of every derived value visible
- Per-album tar streaming over SSH with server-side checksum verification
- Atomic placement: albums enter the library only after the server confirms
  every hash
- Resume from an interrupted run using files left in staging
- Cancellation that stops between albums and leaves partial work recoverable
- Undo, backed by a log written before any source file is deleted
- Remote library indexing so repeat runs skip what's already there
- Optional re-encoding (FLAC -8, Opus 160k, Opus 96k) via ffmpeg
- MusicBrainz and VocaDB lookups, plus manual release search
- Lyrics from LRCLIB written as `.lrc` / `.txt` sidecars
- Bulk editing with shift-click range selection
- Dry run reporting space, permissions, collisions, and encoder availability
- First-run setup wizard with SSH key generation and optional Tailscale onboarding
- Embedded and sidecar cover art rendering, and audio preview

### Notes

- Lossy compression and "delete source after verify" are mutually exclusive.
  Together they would replace your only lossless copy and then delete the
  original.
- Sift never writes to your audio files. It only decides where they go.
