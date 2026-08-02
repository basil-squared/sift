//! Turning a flat list of tracks into a tree of albums with destinations and
//! issues. Pure — no I/O, no network. Everything here is testable against
//! fabricated tracks, which is how the nasty cases get covered.

use crate::model::{Album, Issue, Plan, Provenanced, Source, Status, Track};
use crate::sanitize::{segment, track_prefix, SanitizeOptions};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct PlanOptions {
    pub sanitize: SanitizeOptions,
    pub library_root: String,
    /// Extensions to carry along from the source folder, lowercase, no dot.
    pub extras_whitelist: Vec<String>,
    /// What the server already has: relative path to size in bytes. Built once
    /// per connection by walking the library remotely.
    pub remote_index: RemoteIndex,
    /// When true (the default), files already on the server at the same path
    /// and size are not re-sent, and albums fully present are marked done.
    pub skip_duplicates: bool,
    pub compression: Compression,
}

/// What to do to audio before it's uploaded.
///
/// Measured on a 60s realistic signal, starting from FLAC at its default
/// level — which is what a normal library actually contains:
///
/// | mode           | size vs source |
/// |----------------|----------------|
/// | FlacReencode   | 99%            |
/// | OpusHigh 160k  | 15%            |
/// | OpusSmall 96k  | 9%             |
///
/// So `FlacReencode` is a rounding error on already-compressed input; the
/// widely-quoted "FLAC halves your files" figure is versus WAV, not versus
/// FLAC. The Opus modes are the only ones that change the order of magnitude,
/// and they are irreversible. Transcoding an already-lossy file compounds the
/// damage for little gain, so lossy sources pass through untouched in every
/// mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Compression {
    /// Upload byte-for-byte.
    None,
    /// Re-encode lossless sources at FLAC -8. Lossy sources pass through.
    #[default]
    FlacReencode,
    /// Opus 160k. Transparent for nearly all listening, ~6x smaller than FLAC.
    OpusHigh,
    /// Opus 96k. Noticeably smaller again; fine on phones and speakers, audible
    /// on good headphones with some material.
    OpusSmall,
}

impl Compression {
    pub fn is_lossy(&self) -> bool {
        matches!(self, Compression::OpusHigh | Compression::OpusSmall)
    }

    /// Whether this source file will actually be re-encoded. Lossy inputs are
    /// always passed through, so `FlacReencode` transcodes a .flac but not a
    /// .mp3 — which matters for duplicate detection, since a passed-through
    /// file still has its original size on the far end.
    pub fn transcodes(&self, source_ext: &str) -> bool {
        self.output_ext(source_ext) != source_ext
            || (*self == Compression::FlacReencode && source_ext == "flac")
            || (self.is_lossy() && source_ext == "flac")
    }

    /// The extension a source file ends up with. Lossy sources are never
    /// transcoded, so they keep their own.
    pub fn output_ext(&self, source_ext: &str) -> String {
        let lossless = matches!(
            source_ext,
            "flac" | "wav" | "aiff" | "alac" | "wv" | "ape" | "m4a"
        );
        match self {
            Compression::None => source_ext.to_string(),
            Compression::FlacReencode if lossless => "flac".into(),
            Compression::FlacReencode => source_ext.to_string(),
            _ if lossless => "opus".into(),
            _ => source_ext.to_string(),
        }
    }
}

/// A snapshot of the remote library. Path is relative to the library root.
///
/// Size is the only cheap identity check available: hashing the whole remote
/// library would mean reading every byte on the server, which for a real
/// collection is minutes of disk I/O per connect. Path plus exact size is
/// wrong only if a file was replaced by a different one of identical length,
/// which for audio is vanishingly unlikely.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RemoteIndex {
    pub files: BTreeMap<String, u64>,
    /// Destination path to the size of the *source* file it came from, read
    /// from a ledger Sift maintains on the server.
    ///
    /// This exists because transcoding breaks size-based identity: the file on
    /// the server isn't the size of the file on disk, and the encoder's output
    /// size isn't knowable in advance. Recording what a file was built from
    /// keeps duplicate detection honest in every compression mode, instead of
    /// silently degrading to path-only matching.
    #[serde(default)]
    pub ledger: BTreeMap<String, u64>,
}

impl RemoteIndex {
    pub fn has(&self, rel: &str, size: u64) -> bool {
        self.files.get(rel).is_some_and(|s| *s == size)
    }

    /// Path-only match. Last resort for a transcoded file with no ledger entry
    /// — libraries that predate the ledger, or files put there by other tools.
    pub fn has_path(&self, rel: &str) -> bool {
        self.files.contains_key(rel)
    }

    /// Was this destination built from a source of exactly this size?
    pub fn built_from(&self, rel: &str, source_size: u64) -> Option<bool> {
        self.ledger.get(rel).map(|s| *s == source_size)
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

impl Default for PlanOptions {
    fn default() -> Self {
        Self {
            sanitize: SanitizeOptions::default(),
            library_root: "/mnt/media/music".into(),
            extras_whitelist: ["cue", "log", "jpg", "jpeg", "png", "m3u", "nfo"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            remote_index: RemoteIndex::default(),
            skip_duplicates: true,
            compression: Compression::default(),
        }
    }
}

/// Case- and whitespace-insensitive key so `Boards Of Canada` and
/// `boards of canada` land in one folder instead of two.
fn fold(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Compilations are the single most common way a music library explodes into
/// hundreds of one-track artist folders. Detect and route them.
fn is_various(album_artist: &str) -> bool {
    matches!(
        fold(album_artist).as_str(),
        "various" | "various artists" | "va" | "v/a" | "compilation" | "soundtrack"
    )
}

const VARIOUS: &str = "Various Artists";

pub fn build(
    tracks: Vec<Track>,
    non_audio: &[PathBuf],
    source_root: &Path,
    opts: &PlanOptions,
) -> Plan {
    let mut groups: BTreeMap<(String, String, Option<u32>), Vec<Track>> = BTreeMap::new();
    let mut orphans: Vec<Track> = Vec::new();

    for mut track in tracks {
        // A missing album tag isn't fatal if the file sits in its own folder —
        // that folder name is a reasonable guess, marked as such.
        if track.album.source == Source::Missing {
            // Only trust the parent folder if it's actually below the scan
            // root. A file sitting directly in the dumped folder tells us
            // nothing — that folder is "downloads", not an album.
            let root_name = source_root
                .file_name()
                .map(|s| s.to_string_lossy().to_string());
            if let Some(dir) = track.source_path.parent().and_then(|p| p.file_name()) {
                let guess = dir.to_string_lossy().to_string();
                if !guess.is_empty() && Some(&guess) != root_name.as_ref() {
                    track.album = Provenanced {
                        value: guess,
                        source: Source::FolderName,
                    };
                }
            }
        }

        let artist_key = if is_various(&track.album_artist.value) {
            VARIOUS.to_string()
        } else {
            track.album_artist.value.clone()
        };

        if artist_key.trim().is_empty() && track.album.value.trim().is_empty() {
            orphans.push(track);
            continue;
        }

        // MusicBrainz release ID, when present, is authoritative — it groups
        // correctly even when artist or album strings disagree across files.
        let key = match &track.musicbrainz_album_id {
            Some(id) => (String::new(), format!("mbid:{id}"), None),
            None => (fold(&artist_key), fold(&track.album.value), track.year),
        };

        groups.entry(key).or_default().push(track);
    }

    let albums = groups
        .into_values()
        .map(|tracks| assemble(tracks, non_audio, opts))
        .collect();

    Plan {
        source_root: source_root.to_path_buf(),
        library_root: opts.library_root.clone(),
        albums,
        orphans,
    }
}

fn assemble(mut tracks: Vec<Track>, non_audio: &[PathBuf], opts: &PlanOptions) -> Album {
    tracks.sort_by_key(|t| {
        (
            t.disc_no.unwrap_or(1),
            t.track_no.unwrap_or(0),
            t.title.value.clone(),
        )
    });

    let first = &tracks[0];

    let various =
        tracks.iter().any(|t| is_various(&t.album_artist.value)) || distinct_artists(&tracks) > 2;

    let album_artist = if various {
        Provenanced {
            value: VARIOUS.to_string(),
            source: Source::Fallback,
        }
    } else {
        first.album_artist.clone()
    };

    let title = first.album.clone();
    let year = tracks.iter().filter_map(|t| t.year).min();
    let mbid = tracks.iter().find_map(|t| t.musicbrainz_album_id.clone());
    let total_bytes = tracks.iter().map(|t| t.size_bytes).sum();

    let mut issues = Vec::new();

    if album_artist.value.trim().is_empty() || album_artist.source == Source::Missing {
        issues.push(Issue::NoAlbumArtist);
    }
    if title.value.trim().is_empty() || title.source == Source::Missing {
        issues.push(Issue::NoAlbumTitle);
    }
    // Deliberately NOT inferring "not in MusicBrainz" from a missing embedded
    // release id: most files don't carry one even when the release exists, so
    // that inference labelled almost everything purple. The issue is added by
    // the verification pass, after a real lookup.

    let extras = collect_extras(&tracks, non_audio, opts);
    let has_art = tracks.iter().any(|t| t.has_embedded_art)
        || extras.iter().any(|p| {
            matches!(
                p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase())
                    .as_deref(),
                Some("jpg") | Some("jpeg") | Some("png")
            )
        });
    if !has_art {
        issues.push(Issue::NoCoverArt);
    }

    let mut formats: Vec<String> = tracks.iter().map(|t| t.codec.clone()).collect();
    formats.sort();
    formats.dedup();
    if formats.len() > 1 {
        issues.push(Issue::MixedFormats { formats });
    }

    if let Some(expected) = tracks.iter().filter_map(|t| t.track_total).max() {
        let present = tracks.len() as u32;
        if expected > present {
            issues.push(Issue::IncompleteTracklist { present, expected });
        }
    }

    // Destination: Artist/Album (Year)
    let artist_seg = segment(&album_artist.value, &opts.sanitize);
    let album_seg = match year {
        Some(y) => segment(&format!("{} ({})", title.value, y), &opts.sanitize),
        None => segment(&title.value, &opts.sanitize),
    };
    // Joined with an explicit '/' rather than PathBuf::join: this path names a
    // location on the remote server, and the host's separator is irrelevant.
    let dest_rel = format!("{artist_seg}/{album_seg}");

    let multi_disc = tracks.iter().filter_map(|t| t.disc_no).max().unwrap_or(1) > 1;
    // Hoisted: the loop below borrows `tracks` mutably, so anything derived
    // from its length has to be computed first.
    let track_count = tracks.len() as u32;

    for t in tracks.iter_mut() {
        let prefix = track_prefix(t.track_no, t.track_total.or(Some(track_count)));
        let stem = if prefix.is_empty() {
            segment(&t.title.value, &opts.sanitize)
        } else {
            segment(&format!("{prefix} {}", t.title.value), &opts.sanitize)
        };
        let file = format!("{stem}.{}", opts.compression.output_ext(&t.codec));

        let mut rel = dest_rel.clone();
        if multi_disc {
            rel = format!("{rel}/Disc {}", t.disc_no.unwrap_or(1));
        }
        t.dest_rel = Some(format!("{rel}/{file}"));
    }

    // Duplicate detection runs after destinations are known, since identity is
    // "same path, same size" — the plan has to decide where a file would go
    // before it can ask whether it's already there.
    let mut matched = 0u32;
    if opts.skip_duplicates {
        for t in tracks.iter_mut() {
            if let Some(rel) = &t.dest_rel {
                // Ledger first: it knows what the file was made from, which is
                // the only identity that survives transcoding. Then exact size,
                // valid whenever the bytes were passed through untouched. Path
                // alone is the fallback, and only for transcoded files where
                // nothing better exists.
                let hit = match opts.remote_index.built_from(rel, t.size_bytes) {
                    Some(matched) => matched,
                    None if !opts.compression.transcodes(&t.codec) => {
                        opts.remote_index.has(rel, t.size_bytes)
                    }
                    None => opts.remote_index.has_path(rel),
                };
                if hit {
                    t.already_present = true;
                    matched += 1;
                }
            }
        }
    }
    let total = tracks.len() as u32;
    if matched > 0 {
        issues.push(if matched == total {
            Issue::AlreadyOnServer { matched, total }
        } else {
            Issue::PartiallyOnServer { matched, total }
        });
    } else if opts
        .remote_index
        .files
        .keys()
        .any(|k| k.starts_with(&format!("{dest_rel}/")))
    {
        // Directory exists with content we didn't send. Not blocking — the
        // placement step merges without overwriting — but worth surfacing.
        issues.push(Issue::DestinationExists {
            path: dest_rel.clone(),
        });
    }

    let status = if issues.iter().any(Issue::is_blocking) {
        Status::NeedsYou
    } else if matched > 0 && matched == total {
        Status::AlreadyThere
    } else if issues.contains(&Issue::NotInMusicBrainz) {
        Status::Contributable
    } else {
        Status::Ready
    };

    Album {
        id: dest_rel.clone(),
        album_artist,
        title,
        year,
        musicbrainz_album_id: mbid,
        tracks,
        extras,
        lyric_dests: Vec::new(),
        checked: false,
        issues,
        status,
        total_bytes,
        dest_rel,
    }
}

fn distinct_artists(tracks: &[Track]) -> usize {
    let mut seen: Vec<String> = tracks
        .iter()
        .filter_map(|t| t.artist.as_ref().map(|a| fold(a)))
        .collect();
    seen.sort();
    seen.dedup();
    seen.len()
}

/// Extras are matched by shared parent directory, so a `scans/` folder three
/// levels up doesn't get attached to an album it has nothing to do with.
fn collect_extras(tracks: &[Track], non_audio: &[PathBuf], opts: &PlanOptions) -> Vec<PathBuf> {
    let dirs: Vec<&Path> = tracks
        .iter()
        .filter_map(|t| t.source_path.parent())
        .collect();
    non_audio
        .iter()
        .filter(|p| p.parent().map(|d| dirs.contains(&d)).unwrap_or(false))
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .map(|e| opts.extras_whitelist.contains(&e.to_ascii_lowercase()))
                .unwrap_or(false)
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Provenanced;

    fn track(artist: &str, album_artist: &str, album: &str, n: u32, path: &str) -> Track {
        Track {
            id: path.into(),
            source_path: PathBuf::from(path),
            size_bytes: 1000,
            title: Provenanced::tagged(format!("Track {n}")),
            artist: Some(artist.into()),
            album_artist: if album_artist.is_empty() {
                Provenanced::missing(String::new())
            } else {
                Provenanced::tagged(album_artist.into())
            },
            album: if album.is_empty() {
                Provenanced::missing(String::new())
            } else {
                Provenanced::tagged(album.into())
            },
            year: Some(2008),
            track_no: Some(n),
            track_total: Some(2),
            disc_no: Some(1),
            disc_total: Some(1),
            duration_secs: Some(180),
            codec: "flac".into(),
            bitrate_kbps: Some(1000),
            has_embedded_art: true,
            musicbrainz_album_id: None,
            already_present: false,
            dest_rel: None,
        }
    }

    #[test]
    fn case_differences_do_not_split_an_album() {
        let tracks = vec![
            track(
                "HANL",
                "Have a Nice Life",
                "Deathconsciousness",
                1,
                "/a/1.flac",
            ),
            track(
                "HANL",
                "have a nice life",
                "deathconsciousness",
                2,
                "/a/2.flac",
            ),
        ];
        let plan = build(tracks, &[], Path::new("/a"), &PlanOptions::default());
        assert_eq!(plan.albums.len(), 1);
        assert_eq!(plan.albums[0].tracks.len(), 2);
    }

    #[test]
    fn compilations_collapse_into_various_artists() {
        let tracks = vec![
            track("Artist A", "Various Artists", "Mix", 1, "/a/1.flac"),
            track("Artist B", "Various Artists", "Mix", 2, "/a/2.flac"),
        ];
        let plan = build(tracks, &[], Path::new("/a"), &PlanOptions::default());
        assert_eq!(plan.albums.len(), 1);
        assert_eq!(plan.albums[0].album_artist.value, "Various Artists");
        assert!(plan.albums[0].dest_rel.starts_with("Various Artists"));
    }

    #[test]
    fn missing_album_tag_falls_back_to_folder_name() {
        let mut t = track("X", "X", "", 1, "/dump/Some Album/1.flac");
        t.musicbrainz_album_id = None;
        let plan = build(vec![t], &[], Path::new("/dump"), &PlanOptions::default());
        assert_eq!(plan.albums[0].title.value, "Some Album");
        assert_eq!(plan.albums[0].title.source, Source::FolderName);
    }

    #[test]
    fn no_artist_and_no_album_becomes_an_orphan_not_a_bad_guess() {
        let t = track("", "", "", 1, "/dump/1.flac");
        let mut t = t;
        t.artist = None;
        let plan = build(vec![t], &[], Path::new("/dump"), &PlanOptions::default());
        assert_eq!(plan.albums.len(), 0);
        assert_eq!(plan.orphans.len(), 1);
    }

    #[test]
    fn destination_includes_year_and_pads_track_numbers() {
        let tracks = vec![track("A", "A", "B", 1, "/a/1.flac")];
        let plan = build(tracks, &[], Path::new("/a"), &PlanOptions::default());
        let dest = plan.albums[0].tracks[0].dest_rel.clone().unwrap();
        assert_eq!(dest, "A/B (2008)/01 Track 1.flac");
    }

    #[test]
    fn multi_disc_albums_get_disc_folders() {
        let mut a = track("A", "A", "B", 1, "/a/1.flac");
        let mut b = track("A", "A", "B", 1, "/a/2.flac");
        a.disc_no = Some(1);
        b.disc_no = Some(2);
        let plan = build(vec![a, b], &[], Path::new("/a"), &PlanOptions::default());
        let paths: Vec<String> = plan.albums[0]
            .tracks
            .iter()
            .map(|t| t.dest_rel.clone().unwrap())
            .collect();
        assert!(paths.iter().any(|p| p.contains("Disc 1/")));
        assert!(paths.iter().any(|p| p.contains("Disc 2/")));
    }

    #[test]
    fn missing_album_artist_blocks_the_move() {
        let mut t = track("", "", "Album", 1, "/a/1.flac");
        t.artist = None;
        let plan = build(vec![t], &[], Path::new("/a"), &PlanOptions::default());
        assert_eq!(plan.albums[0].status, Status::NeedsYou);
        assert!(!plan.albums[0].is_movable());
    }

    // An unchecked album is Ready, not Contributable. Most files carry no
    // embedded release id even when the release exists, so inferring absence
    // from that painted nearly every album purple — a badge that's usually
    // wrong is worse than no badge.
    #[test]
    fn absence_of_a_release_id_is_not_evidence_of_absence() {
        let tracks = vec![track("A", "A", "B", 1, "/a/1.flac")];
        let plan = build(tracks, &[], Path::new("/a"), &PlanOptions::default());
        assert_eq!(plan.albums[0].status, Status::Ready);
        assert!(!plan.albums[0].checked);
        assert!(!plan.albums[0].issues.contains(&Issue::NotInMusicBrainz));
        assert!(plan.albums[0].is_movable());
    }

    #[test]
    fn a_confirmed_absence_marks_the_album_contributable_but_movable() {
        let mut plan = build(
            vec![track("A", "A", "B", 1, "/a/1.flac")],
            &[],
            Path::new("/a"),
            &PlanOptions::default(),
        );
        let album = &mut plan.albums[0];
        album.checked = true;
        album.issues.push(Issue::NotInMusicBrainz);
        album.recompute_status();
        assert_eq!(album.status, Status::Contributable);
        assert!(album.is_movable());
    }

    // Regression: destinations were PathBuf, so PathBuf::join used the HOST
    // separator. Building a plan on Windows produced `Artist\\Album`, which the
    // Linux server then created as a single directory with a backslash in its
    // name. Tests passed on Linux the whole time.
    fn index(pairs: &[(&str, u64)]) -> RemoteIndex {
        RemoteIndex {
            files: pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
            ledger: BTreeMap::new(),
        }
    }

    fn indexed_with_ledger(files: &[(&str, u64)], ledger: &[(&str, u64)]) -> RemoteIndex {
        RemoteIndex {
            files: files.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
            ledger: ledger.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        }
    }

    #[test]
    fn flac_reencode_keeps_the_extension_but_opus_changes_it() {
        assert_eq!(Compression::None.output_ext("flac"), "flac");
        assert_eq!(Compression::FlacReencode.output_ext("flac"), "flac");
        assert_eq!(Compression::FlacReencode.output_ext("wav"), "flac");
        assert_eq!(Compression::OpusHigh.output_ext("flac"), "opus");
    }

    #[test]
    fn already_lossy_sources_are_never_transcoded() {
        // mp3 -> opus would be lossy-on-lossy, which compounds artefacts for
        // little gain. Those files pass through untouched in every mode.
        for mode in [
            Compression::FlacReencode,
            Compression::OpusHigh,
            Compression::OpusSmall,
        ] {
            assert_eq!(mode.output_ext("mp3"), "mp3");
            assert_eq!(mode.output_ext("opus"), "opus");
            assert_eq!(mode.output_ext("ogg"), "ogg");
        }
    }

    #[test]
    fn transcoding_changes_the_destination_filename() {
        let opts = PlanOptions {
            compression: Compression::OpusHigh,
            ..Default::default()
        };
        let plan = build(
            vec![track("A", "A", "B", 1, "/a/1.flac")],
            &[],
            Path::new("/a"),
            &opts,
        );
        assert_eq!(
            plan.albums[0].tracks[0].dest_rel.clone().unwrap(),
            "A/B (2008)/01 Track 1.opus"
        );
    }

    #[test]
    fn the_ledger_catches_a_changed_source_even_when_transcoding() {
        // The whole reason the ledger exists. The server holds an .opus built
        // from a 1000-byte flac; the local flac is now 2000 bytes, so it's a
        // different file and must be re-sent even though the path matches.
        let opts = PlanOptions {
            compression: Compression::OpusHigh,
            remote_index: indexed_with_ledger(
                &[("A/B (2008)/01 Track 1.opus", 42)],
                &[("A/B (2008)/01 Track 1.opus", 2000)],
            ),
            ..Default::default()
        };
        let mut t = track("A", "A", "B", 1, "/a/1.flac");
        t.size_bytes = 1000;
        let plan = build(vec![t], &[], Path::new("/a"), &opts);
        assert_ne!(plan.albums[0].status, Status::AlreadyThere);
        assert_eq!(plan.albums[0].pending_tracks().len(), 1);
    }

    #[test]
    fn the_ledger_recognises_an_unchanged_source() {
        let opts = PlanOptions {
            compression: Compression::OpusHigh,
            remote_index: indexed_with_ledger(
                &[("A/B (2008)/01 Track 1.opus", 42)],
                &[("A/B (2008)/01 Track 1.opus", 1000)],
            ),
            ..Default::default()
        };
        let plan = build(
            vec![track("A", "A", "B", 1, "/a/1.flac")],
            &[],
            Path::new("/a"),
            &opts,
        );
        assert_eq!(plan.albums[0].status, Status::AlreadyThere);
    }

    #[test]
    fn transcoded_duplicates_fall_back_to_path_without_a_ledger() {
        // The uploaded file is not the size of the source, and the output size
        // isn't knowable until the encoder runs — so size can't be the check.
        let opts = PlanOptions {
            compression: Compression::OpusHigh,
            remote_index: index(&[("A/B (2008)/01 Track 1.opus", 42)]),
            ..Default::default()
        };
        let plan = build(
            vec![track("A", "A", "B", 1, "/a/1.flac")],
            &[],
            Path::new("/a"),
            &opts,
        );
        assert_eq!(plan.albums[0].status, Status::AlreadyThere);
    }

    #[test]
    fn an_album_fully_on_the_server_is_marked_done_and_not_moved() {
        let opts = PlanOptions {
            remote_index: index(&[("A/B (2008)/01 Track 1.flac", 1000)]),
            ..Default::default()
        };
        let plan = build(
            vec![track("A", "A", "B", 1, "/a/1.flac")],
            &[],
            Path::new("/a"),
            &opts,
        );
        assert_eq!(plan.albums[0].status, Status::AlreadyThere);
        assert!(!plan.albums[0].is_movable());
        assert!(plan.albums[0].pending_tracks().is_empty());
    }

    #[test]
    fn a_partially_present_album_only_sends_the_difference() {
        let opts = PlanOptions {
            remote_index: index(&[("A/B (2008)/01 Track 1.flac", 1000)]),
            ..Default::default()
        };
        let plan = build(
            vec![
                track("A", "A", "B", 1, "/a/1.flac"),
                track("A", "A", "B", 2, "/a/2.flac"),
            ],
            &[],
            Path::new("/a"),
            &opts,
        );
        let album = &plan.albums[0];
        assert!(album.is_movable());
        assert_eq!(album.pending_tracks().len(), 1);
        assert_eq!(album.pending_bytes(), 1000);
        assert!(album.issues.iter().any(|i| matches!(
            i,
            Issue::PartiallyOnServer {
                matched: 1,
                total: 2
            }
        )));
    }

    #[test]
    fn a_different_size_at_the_same_path_is_not_a_duplicate() {
        // Same filename, different bytes — a better rip, or a truncated one.
        // Either way it is not the same file and must not be silently skipped.
        let opts = PlanOptions {
            compression: Compression::None,
            remote_index: index(&[("A/B (2008)/01 Track 1.flac", 999)]),
            ..Default::default()
        };
        let plan = build(
            vec![track("A", "A", "B", 1, "/a/1.flac")],
            &[],
            Path::new("/a"),
            &opts,
        );
        assert_ne!(plan.albums[0].status, Status::AlreadyThere);
        assert_eq!(plan.albums[0].pending_tracks().len(), 1);
    }

    #[test]
    fn skipping_can_be_turned_off() {
        let opts = PlanOptions {
            remote_index: index(&[("A/B (2008)/01 Track 1.flac", 1000)]),
            skip_duplicates: false,
            ..Default::default()
        };
        let plan = build(
            vec![track("A", "A", "B", 1, "/a/1.flac")],
            &[],
            Path::new("/a"),
            &opts,
        );
        assert_ne!(plan.albums[0].status, Status::AlreadyThere);
        assert_eq!(plan.albums[0].pending_tracks().len(), 1);
    }

    #[test]
    fn destinations_never_contain_a_host_separator() {
        let mut a = track("A", "A", "B", 1, "/a/1.flac");
        let mut b = track("A", "A", "B", 1, "/a/2.flac");
        a.disc_no = Some(1);
        b.disc_no = Some(2);
        let plan = build(vec![a, b], &[], Path::new("/a"), &PlanOptions::default());

        for album in &plan.albums {
            assert!(!album.dest_rel.contains('\\'), "album: {}", album.dest_rel);
            assert!(album.dest_rel.contains('/'), "album: {}", album.dest_rel);
            for t in &album.tracks {
                let d = t.dest_rel.clone().unwrap();
                assert!(!d.contains('\\'), "track: {d}");
                // artist / album / disc / file
                assert_eq!(d.matches('/').count(), 3, "track: {d}");
            }
        }
    }

    #[test]
    fn slashes_in_artist_names_do_not_create_directories() {
        let tracks = vec![track("AC/DC", "AC/DC", "Back in Black", 1, "/a/1.flac")];
        let plan = build(tracks, &[], Path::new("/a"), &PlanOptions::default());
        let dest = plan.albums[0].dest_rel.clone();
        // Exactly one separator: the artist's slash was substituted, not kept.
        assert_eq!(dest.matches('/').count(), 1);
        assert!(!dest.contains('\\'), "backslash leaked into a remote path");
    }
}
