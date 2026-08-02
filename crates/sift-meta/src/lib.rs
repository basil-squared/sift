//! Lookups against public music databases. Read-only, unauthenticated, and
//! rate-limited to what each service asks for.
//!
//! Nothing here decides anything. A lookup either confirms what the tags
//! already said or reports that the database doesn't know — it never overrides
//! a tag, because the whole premise of Sift is that the files are the source of
//! truth and the human resolves disagreements.

use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time::Instant;

/// MusicBrainz requires a descriptive User-Agent with contact info and blocks
/// clients that don't send one. LRCLIB asks for the same courtesy.
const UA: &str = concat!(
    "Sift/",
    env!("CARGO_PKG_VERSION"),
    " ( https://github.com/morweneclipsed/sift )"
);

#[derive(Debug, thiserror::Error)]
pub enum MetaError {
    #[error("network: {0}")]
    Http(#[from] reqwest::Error),
    #[error("{0}")]
    Other(String),
}

/// Enforces a minimum gap between requests to one host.
///
/// MusicBrainz's documented limit is one request per second, averaged, and
/// exceeding it gets an IP blocked rather than throttled — so this is a hard
/// serial gate rather than a token bucket.
#[derive(Clone)]
pub struct RateLimiter {
    last: Arc<Mutex<Option<Instant>>>,
    gap: Duration,
}

impl RateLimiter {
    pub fn per_second(n: u32) -> Self {
        Self {
            last: Arc::new(Mutex::new(None)),
            gap: Duration::from_millis(1000 / n.max(1) as u64),
        }
    }

    async fn wait(&self) {
        let mut guard = self.last.lock().await;
        if let Some(prev) = *guard {
            let elapsed = prev.elapsed();
            if elapsed < self.gap {
                tokio::time::sleep(self.gap - elapsed).await;
            }
        }
        *guard = Some(Instant::now());
    }
}

#[derive(Clone)]
pub struct MetaClient {
    http: reqwest::Client,
    mb: RateLimiter,
    lrc: RateLimiter,
}

impl Default for MetaClient {
    fn default() -> Self {
        Self::new()
    }
}

impl MetaClient {
    pub fn new() -> Self {
        Self {
            http: reqwest::Client::builder()
                .user_agent(UA)
                .timeout(Duration::from_secs(15))
                .build()
                .unwrap_or_default(),
            mb: RateLimiter::per_second(1),
            // LRCLIB has no published hard limit; 4/s is polite and keeps a
            // full album's lookups under a few seconds.
            lrc: RateLimiter::per_second(4),
        }
    }
}

// ---------------------------------------------------------------- MusicBrainz

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseMatch {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub date: Option<String>,
    pub track_count: Option<u32>,
    /// MusicBrainz's own 0–100 relevance score for the query.
    pub score: u32,
    /// Whether the track count agrees with the local album. A high text score
    /// with the wrong track count usually means a different edition.
    pub track_count_matches: bool,
}

impl MetaClient {
    /// Search MusicBrainz for a release matching an album's tags.
    ///
    /// Returns candidates rather than a verdict. A confident match still isn't
    /// applied automatically — the point is to mark the album green instead of
    /// purple, not to rewrite what the tags say.
    pub async fn find_release(
        &self,
        artist: &str,
        album: &str,
        track_count: u32,
    ) -> Result<Vec<ReleaseMatch>, MetaError> {
        if artist.trim().is_empty() || album.trim().is_empty() {
            return Ok(Vec::new());
        }
        self.mb.wait().await;

        // Lucene syntax; quotes keep multi-word values from being split into
        // separate terms, and the escaping stops a quote in an album title
        // from breaking the query.
        let query = format!(
            "release:\"{}\" AND artist:\"{}\"",
            escape_lucene(album),
            escape_lucene(artist)
        );

        let body: serde_json::Value = self
            .http
            .get("https://musicbrainz.org/ws/2/release")
            .query(&[("query", query.as_str()), ("fmt", "json"), ("limit", "5")])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        let mut out = Vec::new();
        for r in body["releases"].as_array().unwrap_or(&Vec::new()) {
            let count = r["track-count"].as_u64().map(|n| n as u32);
            out.push(ReleaseMatch {
                id: r["id"].as_str().unwrap_or_default().to_string(),
                title: r["title"].as_str().unwrap_or_default().to_string(),
                artist: r["artist-credit"][0]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                date: r["date"].as_str().map(str::to_string),
                track_count: count,
                score: r["score"].as_u64().unwrap_or(0) as u32,
                track_count_matches: count == Some(track_count),
            });
        }
        Ok(out)
    }
}

/// Escape the characters Lucene treats as syntax. Album titles contain all of
/// these more often than you'd think.
fn escape_lucene(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(
            c,
            '+' | '-'
                | '&'
                | '|'
                | '!'
                | '('
                | ')'
                | '{'
                | '}'
                | '['
                | ']'
                | '^'
                | '"'
                | '~'
                | '*'
                | '?'
                | ':'
                | '\\'
                | '/'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

// ---------------------------------------------------------------- VocaDB

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VocaMatch {
    pub id: u64,
    /// The name in whichever language VocaDB considers primary.
    pub default_name: String,
    pub romaji: Option<String>,
    pub english: Option<String>,
    pub japanese: Option<String>,
    pub artist: String,
    pub year: Option<u32>,
}

/// Which name to prefer when building folder paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum NameLanguage {
    /// Whatever the tags already say. No lookup needed.
    #[default]
    AsTagged,
    Romaji,
    English,
    Japanese,
}

impl MetaClient {
    /// Search VocaDB, which also backs UtaiteDB and TouhouDB on the same API
    /// shape. Worth trying for doujin and Vocaloid releases, where MusicBrainz
    /// coverage is patchy.
    ///
    /// The real value isn't coverage though — it's names. VocaDB stores
    /// Japanese, Romaji and English titles as separate curated fields, so
    /// `初音ミク` → `Hatsune Miku` is a looked-up fact rather than a
    /// transliteration library's guess.
    pub async fn find_vocadb_album(
        &self,
        query: &str,
        base: &str,
    ) -> Result<Vec<VocaMatch>, MetaError> {
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        self.lrc.wait().await;

        let body: serde_json::Value = self
            .http
            .get(format!("{base}/api/albums"))
            .query(&[
                ("query", query),
                ("maxResults", "5"),
                ("nameMatchMode", "Auto"),
                ("fields", "Names,MainPicture"),
                ("lang", "Default"),
            ])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        let mut out = Vec::new();
        for a in body["items"].as_array().unwrap_or(&Vec::new()) {
            let names = a["names"].as_array().cloned().unwrap_or_default();
            let pick = |want: &str| {
                names
                    .iter()
                    .find_map(|n| (n["language"].as_str()? == want).then(|| n["value"].as_str())?)
                    .map(str::to_string)
            };
            out.push(VocaMatch {
                id: a["id"].as_u64().unwrap_or(0),
                default_name: a["name"].as_str().unwrap_or_default().to_string(),
                romaji: pick("Romaji"),
                english: pick("English"),
                japanese: pick("Japanese"),
                artist: a["artistString"].as_str().unwrap_or_default().to_string(),
                year: a["releaseDate"]["year"].as_u64().map(|y| y as u32),
            });
        }
        Ok(out)
    }
}

pub const VOCADB: &str = "https://vocadb.net";
pub const UTAITEDB: &str = "https://utaitedb.net";
pub const TOUHOUDB: &str = "https://touhoudb.com";

// ---------------------------------------------------------------- LRCLIB

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lyrics {
    /// Timed lyrics in LRC format, when available. Jellyfin prefers these.
    pub synced: Option<String>,
    pub plain: Option<String>,
}

impl Lyrics {
    /// What to write to disk, and with which extension. Synced lyrics go in a
    /// `.lrc`; unsynced go in a `.txt`, which Jellyfin also reads.
    pub fn sidecar(&self) -> Option<(&'static str, &str)> {
        if let Some(s) = self.synced.as_deref().filter(|s| !s.trim().is_empty()) {
            return Some(("lrc", s));
        }
        self.plain
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|s| ("txt", s))
    }
}

impl MetaClient {
    /// Look up lyrics for one track. Duration is the strongest signal LRCLIB
    /// has for telling versions apart, so it's sent whenever known.
    ///
    /// Returns None rather than erroring on a miss — most tracks in a large
    /// library won't be found, and that isn't a failure worth surfacing.
    pub async fn find_lyrics(
        &self,
        artist: &str,
        title: &str,
        album: &str,
        duration_secs: Option<u64>,
    ) -> Result<Option<Lyrics>, MetaError> {
        if artist.trim().is_empty() || title.trim().is_empty() {
            return Ok(None);
        }
        self.lrc.wait().await;

        let mut req = self.http.get("https://lrclib.net/api/get").query(&[
            ("artist_name", artist),
            ("track_name", title),
            ("album_name", album),
        ]);
        if let Some(d) = duration_secs {
            req = req.query(&[("duration", d.to_string())]);
        }

        let resp = req.send().await?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let body: serde_json::Value = resp.error_for_status()?.json().await?;

        let lyrics = Lyrics {
            synced: body["syncedLyrics"].as_str().map(str::to_string),
            plain: body["plainLyrics"].as_str().map(str::to_string),
        };
        Ok(lyrics.sidecar().is_some().then_some(lyrics))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lucene_special_characters_are_escaped() {
        assert_eq!(escape_lucene("AC/DC"), "AC\\/DC");
        assert_eq!(escape_lucene("Where? (Remix)"), "Where\\? \\(Remix\\)");
    }

    #[test]
    fn synced_lyrics_win_over_plain() {
        let l = Lyrics {
            synced: Some("[00:01.00] x".into()),
            plain: Some("x".into()),
        };
        assert_eq!(l.sidecar().unwrap().0, "lrc");
    }

    #[test]
    fn empty_lyrics_produce_no_sidecar() {
        let l = Lyrics {
            synced: Some("   ".into()),
            plain: None,
        };
        assert!(l.sidecar().is_none());
    }

    #[tokio::test]
    async fn rate_limiter_spaces_requests() {
        let rl = RateLimiter::per_second(4);
        let start = std::time::Instant::now();
        rl.wait().await;
        rl.wait().await;
        rl.wait().await;
        // Two gaps of 250ms between three calls.
        assert!(start.elapsed() >= Duration::from_millis(450));
    }
}
