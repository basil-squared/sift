//! The shapes the UI renders. Every field the tree or inspector shows lives
//! here, including the provenance of each derived value.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Where a value came from. The whole point of the app is that you can see
/// why it decided something, so nothing derived is stored without this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Read straight out of the file's tags.
    Tag,
    /// Derived from another tag (e.g. albumartist falling back to artist).
    Fallback,
    /// Inferred from the source directory name.
    FolderName,
    /// Typed in by the user in this session.
    Edited,
    /// Nothing was available.
    Missing,
}

/// A value plus where it came from. Serializes as `{ value, source }` so the
/// inspector can render the dim provenance label next to every field.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Provenanced<T> {
    pub value: T,
    pub source: Source,
}

impl<T> Provenanced<T> {
    pub fn tagged(value: T) -> Self {
        Self {
            value,
            source: Source::Tag,
        }
    }
    pub fn fallback(value: T) -> Self {
        Self {
            value,
            source: Source::Fallback,
        }
    }
    pub fn missing(value: T) -> Self {
        Self {
            value,
            source: Source::Missing,
        }
    }
}

/// One audio file as read off disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub source_path: PathBuf,
    pub size_bytes: u64,

    pub title: Provenanced<String>,
    pub artist: Option<String>,
    pub album_artist: Provenanced<String>,
    pub album: Provenanced<String>,
    pub year: Option<u32>,
    pub track_no: Option<u32>,
    pub track_total: Option<u32>,
    pub disc_no: Option<u32>,
    pub disc_total: Option<u32>,

    pub duration_secs: Option<u64>,
    pub codec: String,
    pub bitrate_kbps: Option<u32>,
    pub has_embedded_art: bool,
    pub musicbrainz_album_id: Option<String>,

    /// True when a file with this exact destination path and size is already
    /// on the server. Set by the planner from the remote index.
    #[serde(default)]
    pub already_present: bool,

    /// Filled in by the planner. Relative to the library root, always
    /// forward-slash separated — this names a location on the *remote* server,
    /// so it must never be a PathBuf. On Windows, PathBuf::join would produce
    /// `Artist\Album`, which Linux treats as one filename containing a
    /// backslash rather than two directories.
    pub dest_rel: Option<String>,
}

/// Why an album can't move yet, or what it's missing. An album can carry
/// several of these at once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Issue {
    /// Blocking. No album artist could be determined from anything.
    NoAlbumArtist,
    /// Blocking. No album name could be determined from anything.
    NoAlbumTitle,
    /// Not blocking. Tags are fine, the database genuinely doesn't have it —
    /// this is only emitted after an actual lookup, never inferred from a
    /// missing embedded release ID.
    NotInMusicBrainz,
    /// A release was found but the track count disagrees, which usually means a
    /// different edition rather than a wrong album.
    MusicBrainzEditionMismatch { local: u32, remote: u32 },
    /// Not blocking, but Jellyfin will look broken.
    NoCoverArt,
    /// Not blocking. Mixed codecs in one album usually means a bad rip merge.
    MixedFormats { formats: Vec<String> },
    /// Not blocking. Something already lives at the destination, but placement
    /// merges with `cp -rn` and never overwrites, so this is information rather
    /// than an obstacle.
    DestinationExists { path: String },
    /// Not blocking. Track numbers have gaps — possibly an incomplete rip.
    IncompleteTracklist { present: u32, expected: u32 },
    /// Every track is already on the server at the same path and size. Skipped
    /// unless duplicate skipping is turned off in settings.
    AlreadyOnServer { matched: u32, total: u32 },
    /// Some tracks are already there. The album still moves; the ones that
    /// match are simply not re-sent.
    PartiallyOnServer { matched: u32, total: u32 },
}

impl Issue {
    /// Blocking issues keep an album out of the "ready" count. The rest are
    /// informational and never stop a move.
    pub fn is_blocking(&self) -> bool {
        matches!(self, Issue::NoAlbumArtist | Issue::NoAlbumTitle)
    }
}

/// The three colors in the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Green. Tags complete, nothing in the way.
    Ready,
    /// Amber. Needs a human before it can move.
    NeedsYou,
    /// Purple. Movable, but the commons is missing an entry you could add.
    Contributable,
    /// Grey. Already on the server; nothing to do.
    AlreadyThere,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Album {
    pub id: String,
    pub album_artist: Provenanced<String>,
    pub title: Provenanced<String>,
    pub year: Option<u32>,
    pub musicbrainz_album_id: Option<String>,
    pub tracks: Vec<Track>,
    /// Non-audio files from the source folder that passed the whitelist.
    pub extras: Vec<PathBuf>,
    /// Destination paths for extras whose name on the server differs from the
    /// name on disk — currently only staged lyric sidecars, which are written
    /// to a temp file but must land beside their track.
    #[serde(default)]
    pub lyric_dests: Vec<String>,
    /// Whether a lookup has actually been performed. Until it has, absence of
    /// a MusicBrainz id means "unknown", not "not in the database".
    #[serde(default)]
    pub checked: bool,
    pub issues: Vec<Issue>,
    pub status: Status,
    pub total_bytes: u64,
    /// Relative to the library root: `Artist/Album (Year)`. Forward slashes
    /// regardless of the host OS — see the note on Track::dest_rel.
    pub dest_rel: String,
}

impl Album {
    pub fn is_movable(&self) -> bool {
        !self.issues.iter().any(Issue::is_blocking) && self.status != Status::AlreadyThere
    }

    /// Tracks that still need sending. Anything already present on the server
    /// at the same path and size is filtered out, so a partially-copied album
    /// only transfers the difference.
    pub fn pending_tracks(&self) -> Vec<&Track> {
        self.tracks.iter().filter(|t| !t.already_present).collect()
    }

    pub fn pending_bytes(&self) -> u64 {
        self.pending_tracks().iter().map(|t| t.size_bytes).sum()
    }

    /// Re-derive status from the current issue list. Called after a lookup or
    /// an edit changes what's wrong with an album, so there's exactly one place
    /// that decides which colour a row is.
    pub fn recompute_status(&mut self) {
        let matched = self.tracks.iter().filter(|t| t.already_present).count();
        self.status = if self.issues.iter().any(Issue::is_blocking) {
            Status::NeedsYou
        } else if matched > 0 && matched == self.tracks.len() {
            Status::AlreadyThere
        } else if self.issues.contains(&Issue::NotInMusicBrainz) {
            Status::Contributable
        } else {
            Status::Ready
        };
    }

    pub fn disc_count(&self) -> u32 {
        self.tracks
            .iter()
            .filter_map(|t| t.disc_no)
            .max()
            .unwrap_or(1)
    }
}

/// The whole thing the UI renders, and the whole thing the transfer layer
/// consumes. Produced by pure functions; contains no handles or open files.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub source_root: PathBuf,
    pub library_root: String,
    pub albums: Vec<Album>,
    /// Audio files that couldn't be grouped at all, kept so nothing is
    /// silently dropped from the count.
    pub orphans: Vec<Track>,
}

impl Plan {
    pub fn ready_count(&self) -> usize {
        self.albums
            .iter()
            .filter(|a| a.status == Status::Ready)
            .count()
    }

    pub fn total_bytes(&self) -> u64 {
        self.albums.iter().map(|a| a.total_bytes).sum()
    }

    pub fn already_there_count(&self) -> usize {
        self.albums
            .iter()
            .filter(|a| a.status == Status::AlreadyThere)
            .count()
    }

    pub fn movable(&self) -> impl Iterator<Item = &Album> {
        self.albums.iter().filter(|a| a.is_movable())
    }
}
