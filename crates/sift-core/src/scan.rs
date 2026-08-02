//! Walk a directory, read tags, produce Tracks. Read-only: this module never
//! writes a byte, and never touches the tags themselves.

use crate::model::{Provenanced, Source, Track};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::prelude::ItemKey;
use lofty::probe::Probe;
use lofty::tag::Accessor;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

const AUDIO_EXTS: &[&str] = &[
    "flac", "mp3", "m4a", "aac", "ogg", "opus", "wv", "ape", "wav", "aiff", "alac", "mpc",
];

#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    #[error("cannot read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// A file we walked past. Audio files become tracks; everything else is a
/// candidate "extra" that the whitelist decides on later.
pub struct ScanResult {
    pub tracks: Vec<Track>,
    pub non_audio: Vec<PathBuf>,
    /// Files we tried to read and couldn't. Surfaced rather than swallowed.
    pub unreadable: Vec<(PathBuf, String)>,
}

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| AUDIO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

pub fn scan(root: &Path) -> ScanResult {
    let mut tracks = Vec::new();
    let mut non_audio = Vec::new();
    let mut unreadable = Vec::new();

    for entry in WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
    {
        let path = entry.path();

        // Skip resource forks, Windows thumbnail caches, and partial
        // downloads — none of them are music and all of them show up.
        let name = entry.file_name().to_string_lossy();
        if name.starts_with("._") || name == "Thumbs.db" || name.ends_with(".part") {
            continue;
        }

        if !is_audio(path) {
            non_audio.push(path.to_path_buf());
            continue;
        }

        match read_track(path) {
            Ok(t) => tracks.push(t),
            Err(e) => unreadable.push((path.to_path_buf(), e)),
        }
    }

    ScanResult {
        tracks,
        non_audio,
        unreadable,
    }
}

/// Read one file's tags. Missing tags are represented, never invented — a
/// track with no album tag gets `Source::Missing`, and the planner decides
/// whether the folder name is an acceptable fallback.
/// `disk()` and `track()` return None when the value is the `n/m` form rather
/// than a bare number — and plenty of taggers, ffmpeg included, write `2/2`.
/// lofty maps the key correctly, so read the string and split it ourselves.
fn slashed(tag: &lofty::tag::Tag, key: &ItemKey, want_total: bool) -> Option<u32> {
    let raw = tag.get_string(key)?;
    let part = if want_total {
        raw.split('/').nth(1)?
    } else {
        raw.split('/').next()?
    };
    part.trim().parse::<u32>().ok()
}

fn read_track(path: &Path) -> Result<Track, String> {
    let size_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);

    let tagged = Probe::open(path)
        .map_err(|e| e.to_string())?
        .read()
        .map_err(|e| e.to_string())?;

    let props = tagged.properties();
    let duration_secs = Some(props.duration().as_secs()).filter(|d| *d > 0);
    let bitrate_kbps = props.audio_bitrate();

    let codec = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("unknown")
        .to_ascii_lowercase();

    let tag = tagged.primary_tag().or_else(|| tagged.first_tag());

    let (
        title,
        artist,
        album,
        album_artist,
        year,
        track_no,
        track_total,
        disc_no,
        disc_total,
        mbid,
        art,
    ) = match tag {
        None => (
            None, None, None, None, None, None, None, None, None, None, false,
        ),
        Some(t) => (
            t.title().map(|s| s.to_string()),
            t.artist().map(|s| s.to_string()),
            t.album().map(|s| s.to_string()),
            t.get_string(&ItemKey::AlbumArtist).map(|s| s.to_string()),
            t.year(),
            t.track()
                .or_else(|| slashed(t, &ItemKey::TrackNumber, false)),
            t.track_total()
                .or_else(|| slashed(t, &ItemKey::TrackTotal, false))
                .or_else(|| slashed(t, &ItemKey::TrackNumber, true)),
            t.disk().or_else(|| slashed(t, &ItemKey::DiscNumber, false)),
            t.disk_total()
                .or_else(|| slashed(t, &ItemKey::DiscTotal, false))
                .or_else(|| slashed(t, &ItemKey::DiscNumber, true)),
            t.get_string(&ItemKey::MusicBrainzReleaseId)
                .map(|s| s.to_string()),
            t.picture_count() > 0,
        ),
    };

    // Album artist is the field Jellyfin actually groups on. Falling back to
    // artist is correct for single-artist albums and wrong for compilations,
    // which is why the fallback is marked rather than silent.
    let album_artist = match (album_artist, &artist) {
        (Some(aa), _) if !aa.trim().is_empty() => Provenanced::tagged(aa),
        (_, Some(a)) if !a.trim().is_empty() => Provenanced::fallback(a.clone()),
        _ => Provenanced::missing(String::new()),
    };

    let title = match title {
        Some(t) if !t.trim().is_empty() => Provenanced::tagged(t),
        // A filename is a worse title than a tag but a much better one than
        // nothing, and it's almost always right for well-named rips.
        _ => Provenanced {
            value: path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default(),
            source: Source::FolderName,
        },
    };

    let album = match album {
        Some(a) if !a.trim().is_empty() => Provenanced::tagged(a),
        _ => Provenanced::missing(String::new()),
    };

    Ok(Track {
        id: path.to_string_lossy().to_string(),
        source_path: path.to_path_buf(),
        size_bytes,
        title,
        artist,
        album_artist,
        album,
        year,
        track_no,
        track_total,
        disc_no,
        disc_total,
        duration_secs,
        codec,
        bitrate_kbps,
        has_embedded_art: art,
        musicbrainz_album_id: mbid,
        already_present: false,
        dest_rel: None,
    })
}

/// Pull the first embedded picture out of a file, as (mime, bytes).
///
/// Deliberately separate from `read_track`: cover art is often several hundred
/// kilobytes, and holding one per track in the plan would make a large library
/// scan balloon in memory for data the UI shows one album at a time.
pub fn embedded_art(path: &Path) -> Option<(String, Vec<u8>)> {
    let tagged = Probe::open(path).ok()?.read().ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
    let pic = tag.pictures().first()?;
    let mime = pic
        .mime_type()
        .map(|m| m.to_string())
        .unwrap_or_else(|| "image/jpeg".to_string());
    Some((mime, pic.data().to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::tag::{Tag, TagType};

    fn vorbis(key: ItemKey, value: &str) -> Tag {
        let mut t = Tag::new(TagType::VorbisComments);
        t.insert_text(key, value.to_string());
        t
    }

    // Regression: ffmpeg and many taggers write `2/2` rather than a bare
    // number, and lofty's disk()/track() return None for that form. Silently
    // losing disc numbers means multi-disc albums flatten into one folder and
    // identically-numbered tracks collide.
    #[test]
    fn slash_form_disc_numbers_are_parsed() {
        let tag = vorbis(ItemKey::DiscNumber, "2/2");
        assert_eq!(slashed(&tag, &ItemKey::DiscNumber, false), Some(2));
        assert_eq!(slashed(&tag, &ItemKey::DiscNumber, true), Some(2));
    }

    #[test]
    fn bare_numbers_still_work() {
        let tag = vorbis(ItemKey::TrackNumber, "7");
        assert_eq!(slashed(&tag, &ItemKey::TrackNumber, false), Some(7));
        assert_eq!(slashed(&tag, &ItemKey::TrackNumber, true), None);
    }

    #[test]
    fn garbage_does_not_panic() {
        let tag = vorbis(ItemKey::TrackNumber, "side A");
        assert_eq!(slashed(&tag, &ItemKey::TrackNumber, false), None);
    }

    #[test]
    fn audio_detection_is_case_insensitive() {
        assert!(is_audio(Path::new("/x/A.FLAC")));
        assert!(is_audio(Path::new("/x/b.Mp3")));
        assert!(!is_audio(Path::new("/x/cover.jpg")));
    }
}
