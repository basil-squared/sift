//! Command surface. Thin — every command either calls into sift-core (pure,
//! synchronous, fast) or sift-transfer (async, emits events). No logic here.

mod tailscale;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sift_core::{Plan, PlanOptions, SanitizeOptions, TargetFs};
use sift_transfer::{MoveOptions, Preflight, Progress, ServerConfig, Session};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{Emitter, Manager};

#[derive(Default)]
struct AppState {
    /// The current plan, held so edits can be applied without a rescan.
    plan: Mutex<Option<Plan>>,
    /// Raised by `cancel_move`, cleared at the start of each run.
    cancel: Arc<std::sync::atomic::AtomicBool>,
}

/// Tauri converts top-level command *arguments* to snake_case, but struct
/// fields go through serde untouched — so a struct argument sent from JS
/// arrives camelCase and silently fails to deserialize without this.
/// Everything that shapes a plan except where the files are. Shared by scan
/// and edit so there's one definition of "how destinations are derived".
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSettings {
    pub library_root: String,
    pub transliterate: bool,
    pub target_fs: TargetFs,
    pub extras_whitelist: Vec<String>,
    #[serde(default)]
    pub compression: sift_core::plan::Compression,
    /// What the server already has. Supplied by the frontend from a prior
    /// index_library call, so scanning stays a pure local operation.
    #[serde(default)]
    pub remote_index: sift_core::plan::RemoteIndex,
    #[serde(default = "default_true")]
    pub skip_duplicates: bool,
}

fn default_true() -> bool {
    true
}

impl From<PlanSettings> for PlanOptions {
    fn from(s: PlanSettings) -> Self {
        PlanOptions {
            sanitize: SanitizeOptions {
                target: s.target_fs,
                transliterate: s.transliterate,
                ..Default::default()
            },
            library_root: s.library_root,
            extras_whitelist: s.extras_whitelist,
            remote_index: s.remote_index,
            skip_duplicates: s.skip_duplicates,
            compression: s.compression,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanRequest {
    pub source: PathBuf,
    #[serde(flatten)]
    pub settings: PlanSettings,
}

/// Scan and plan. Runs on a blocking thread because walking a large directory
/// and reading thousands of tag headers will otherwise stall the UI.
#[tauri::command]
async fn scan_directory(
    state: tauri::State<'_, Arc<AppState>>,
    req: ScanRequest,
) -> Result<Plan, String> {
    let opts: PlanOptions = req.settings.into();
    let source = req.source.clone();
    let plan = tokio::task::spawn_blocking(move || sift_core::plan_directory(&source, &opts))
        .await
        .map_err(|e| e.to_string())?;

    *state.plan.lock() = Some(plan.clone());
    Ok(plan)
}

/// Apply a user edit to an album and re-derive its destination and status.
/// Cheap enough to run on every keystroke.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumEdit {
    pub album_id: String,
    pub album_artist: Option<String>,
    pub title: Option<String>,
    pub year: Option<u32>,
}

/// Apply one edit to many albums at once.
///
/// Twelve mis-tagged albums from the same rip is the common case, and fixing
/// them one at a time is the slowest thing in the app. Everything routes
/// through the same rebuild as a single edit, so bulk and single can't drift.
#[tauri::command]
fn apply_bulk_edit(
    state: tauri::State<'_, Arc<AppState>>,
    album_ids: Vec<String>,
    album_artist: Option<String>,
    title: Option<String>,
    year: Option<u32>,
    settings: PlanSettings,
) -> Result<Plan, String> {
    let mut guard = state.plan.lock();
    let plan = guard.as_mut().ok_or("no plan loaded")?;
    let opts: PlanOptions = settings.into();

    let mut tracks = Vec::new();
    for album in plan.albums.iter() {
        let targeted = album_ids.contains(&album.id);
        for t in &album.tracks {
            let mut t = t.clone();
            if targeted {
                if let Some(a) = &album_artist {
                    t.album_artist = sift_core::Provenanced {
                        value: a.clone(),
                        source: sift_core::Source::Edited,
                    };
                }
                if let Some(title) = &title {
                    t.album = sift_core::Provenanced {
                        value: title.clone(),
                        source: sift_core::Source::Edited,
                    };
                }
                if let Some(y) = year {
                    t.year = Some(y);
                }
            }
            tracks.push(t);
        }
    }

    let source_root = plan.source_root.clone();
    let rebuilt = sift_core::build(tracks, &[], &source_root, &opts);
    *guard = Some(rebuilt.clone());
    Ok(rebuilt)
}

#[tauri::command]
fn apply_edit(
    state: tauri::State<'_, Arc<AppState>>,
    edit: AlbumEdit,
    settings: PlanSettings,
) -> Result<Plan, String> {
    let mut guard = state.plan.lock();
    let plan = guard.as_mut().ok_or("no plan loaded")?;

    let opts: PlanOptions = settings.into();

    // Edits are applied to the tracks, then the whole album is rebuilt, so
    // there's exactly one code path that derives destinations.
    let mut tracks = Vec::new();
    for album in plan.albums.iter() {
        for t in &album.tracks {
            let mut t = t.clone();
            if album.id == edit.album_id {
                if let Some(a) = &edit.album_artist {
                    t.album_artist = sift_core::Provenanced {
                        value: a.clone(),
                        source: sift_core::Source::Edited,
                    };
                }
                if let Some(title) = &edit.title {
                    t.album = sift_core::Provenanced {
                        value: title.clone(),
                        source: sift_core::Source::Edited,
                    };
                }
                if let Some(y) = edit.year {
                    t.year = Some(y);
                }
            }
            tracks.push(t);
        }
    }

    let source_root = plan.source_root.clone();
    let rebuilt = sift_core::build(tracks, &[], &source_root, &opts);
    *guard = Some(rebuilt.clone());
    Ok(rebuilt)
}

#[tauri::command]
async fn test_connection(cfg: ServerConfig) -> Result<Preflight, String> {
    let session = Session::connect(&cfg).await.map_err(|e| e.to_string())?;
    session.preflight(&cfg).await.map_err(|e| e.to_string())
}

/// Whether re-encoding is actually possible on this machine. Surfaced so the
/// settings panel can say "install ffmpeg" instead of silently doing nothing.
#[tauri::command]
fn encoder_available() -> bool {
    sift_transfer::ffmpeg_available()
}

#[tauri::command]
fn find_ssh_keys() -> Vec<PathBuf> {
    sift_transfer::discover_keys()
}

/// Generate an SSH keypair for someone who has never made one. Written to the
/// usual location so other tools find it too; returns the public half for the
/// person to send to whoever runs the server.
///
/// Never overwrites an existing key — silently replacing one would lock the
/// user out of everything else it was used for.
#[tauri::command]
fn create_ssh_key() -> Result<SshKeyInfo, String> {
    use russh::keys::ssh_key::{rand_core::OsRng, Algorithm, LineEnding, PrivateKey};

    let home = dirs::home_dir().ok_or("cannot find your home folder")?;
    let dir = home.join(".ssh");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("id_ed25519_sift");

    if path.exists() {
        let public = std::fs::read_to_string(path.with_extension("pub"))
            .map_err(|_| "a key already exists but its public half is missing".to_string())?;
        return Ok(SshKeyInfo {
            path,
            public: public.trim().to_string(),
            created: false,
        });
    }

    let key = PrivateKey::random(&mut OsRng, Algorithm::Ed25519)
        .map_err(|e| format!("could not generate a key: {e}"))?;
    let pem = key
        .to_openssh(LineEnding::LF)
        .map_err(|e| format!("could not encode the key: {e}"))?;
    std::fs::write(&path, pem.as_bytes()).map_err(|e| e.to_string())?;

    // 0600 or ssh refuses to use it. No-op on Windows, where ACLs inherited
    // from the user profile already restrict it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }

    let public = key
        .public_key()
        .to_openssh()
        .map_err(|e| format!("could not encode the public key: {e}"))?;
    let public = format!("{public} sift");
    std::fs::write(path.with_extension("pub"), &public).map_err(|e| e.to_string())?;

    Ok(SshKeyInfo {
        path,
        public,
        created: true,
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKeyInfo {
    pub path: PathBuf,
    pub public: String,
    /// False when an existing key was reused rather than a new one made.
    pub created: bool,
}

/// A setup code is the whole server configuration as one pasteable string, so
/// somebody can be onboarded without being walked through five fields over
/// text message. Base64 of JSON — not encrypted, and it deliberately contains
/// no secret: the private key never leaves the machine that made it.
#[tauri::command]
fn encode_setup_code(cfg: ServerConfig, auth_key: Option<String>) -> String {
    use base64::Engine;
    // `k` is a Tailscale auth key when present. Unlike the rest of the code
    // this IS a credential — it lets the bearer join the tailnet — so the UI
    // says so, and single-use keys are recommended.
    let slim = serde_json::json!({
        "h": cfg.host,
        "p": cfg.port,
        "u": cfg.user,
        "r": cfg.library_root,
        "k": auth_key.filter(|k| !k.trim().is_empty()),
    });
    let raw = serde_json::to_vec(&slim).unwrap_or_default();
    format!(
        "SIFT-{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
    )
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecodedSetup {
    pub server: ServerConfig,
    pub tailscale_key: Option<String>,
}

#[tauri::command]
fn decode_setup_code(code: String) -> Result<DecodedSetup, String> {
    use base64::Engine;
    let body = code
        .trim()
        .strip_prefix("SIFT-")
        .ok_or("That doesn't look like a setup code — it should start with SIFT-")?;
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(body.trim())
        .map_err(|_| "That code looks incomplete. Try copying it again.".to_string())?;
    let v: serde_json::Value =
        serde_json::from_slice(&raw).map_err(|_| "That code is damaged.".to_string())?;

    Ok(DecodedSetup {
        server: ServerConfig {
            host: v["h"].as_str().unwrap_or_default().to_string(),
            port: v["p"].as_u64().unwrap_or(22) as u16,
            user: v["u"].as_str().unwrap_or_default().to_string(),
            key_path: None,
            library_root: v["r"].as_str().unwrap_or("/mnt/media/music").to_string(),
            permissions: sift_transfer::Permissions::GroupWrite,
        },
        tailscale_key: v["k"].as_str().map(str::to_string),
    })
}

/// Persisted settings, so the wizard runs once and never again.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub server: ServerConfig,
    pub extras: Vec<String>,
    pub delete_source: bool,
    pub transliterate: bool,
    pub skip_duplicates: bool,
    #[serde(default)]
    pub compression: sift_core::plan::Compression,
    pub setup_complete: bool,
}

fn config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("sift")
        .join("config.json")
}

#[tauri::command]
fn load_config() -> Option<AppConfig> {
    let raw = std::fs::read(config_path()).ok()?;
    serde_json::from_slice(&raw).ok()
}

#[tauri::command]
fn save_config(config: AppConfig) -> Result<(), String> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&config).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumArt {
    pub mime: String,
    /// Base64 so it can go straight into an <img src="data:…">. Simpler than
    /// wiring up the asset protocol for something the UI shows one at a time.
    pub data: String,
    /// "tags" or the sidecar filename, so the panel can say where it came from.
    pub origin: String,
}

/// Cover art for an album: embedded picture first, then a sidecar image from
/// the source folder. Loaded on demand rather than during the scan, since art
/// is often hundreds of kilobytes per album.
#[tauri::command]
fn album_art(
    state: tauri::State<'_, Arc<AppState>>,
    album_id: String,
) -> Result<Option<AlbumArt>, String> {
    use base64::Engine;

    let guard = state.plan.lock();
    let plan = guard.as_ref().ok_or("no plan loaded")?;
    let album = plan
        .albums
        .iter()
        .find(|a| a.id == album_id)
        .ok_or("album not found")?;

    for track in album.tracks.iter().filter(|t| t.has_embedded_art) {
        if let Some((mime, bytes)) = sift_core::embedded_art(&track.source_path) {
            return Ok(Some(AlbumArt {
                mime,
                data: base64::engine::general_purpose::STANDARD.encode(&bytes),
                origin: "tags".into(),
            }));
        }
    }

    // Sidecars, in the order Jellyfin itself prefers them.
    let preferred = ["cover", "folder", "front", "album"];
    let mut candidates: Vec<&std::path::PathBuf> = album
        .extras
        .iter()
        .filter(|p| {
            matches!(
                p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase())
                    .as_deref(),
                Some("jpg") | Some("jpeg") | Some("png") | Some("webp")
            )
        })
        .collect();
    candidates.sort_by_key(|p| {
        let stem = p
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        preferred.iter().position(|n| stem == *n).unwrap_or(99)
    });

    if let Some(path) = candidates.first() {
        if let Ok(bytes) = std::fs::read(path) {
            let mime = match path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .as_deref()
            {
                Some("png") => "image/png",
                Some("webp") => "image/webp",
                _ => "image/jpeg",
            };
            return Ok(Some(AlbumArt {
                mime: mime.into(),
                data: base64::engine::general_purpose::STANDARD.encode(&bytes),
                origin: path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default(),
            }));
        }
    }

    Ok(None)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsResult {
    pub found: usize,
    pub missing: usize,
}

/// Fetch lyrics for every track in the plan and stage them as sidecar files
/// next to where the audio will land.
///
/// Written as `.lrc` (timed) or `.txt` (plain) beside the track, which is where
/// Jellyfin looks. Nothing is written into the audio files themselves — Sift
/// still never modifies your music.
///
/// Misses are the normal case for a large library and aren't reported as
/// errors; the count is just shown so you know what happened.
#[tauri::command]
async fn fetch_lyrics(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<LyricsResult, String> {
    let plan = {
        let guard = state.plan.lock();
        guard.clone().ok_or("no plan loaded")?
    };

    let client = sift_meta::MetaClient::new();
    let scratch = std::env::temp_dir().join("sift-lyrics");
    std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;

    let mut found = 0usize;
    let mut missing = 0usize;
    let mut staged: Vec<(String, PathBuf)> = Vec::new();

    // LRCLIB is rate-limited, so a few hundred tracks is over a minute. A
    // button that goes quiet for that long reads as a hang.
    let total: usize = plan.movable().map(|a| a.pending_tracks().len()).sum();
    let mut done = 0usize;

    for album in plan.movable() {
        for track in album.pending_tracks() {
            done += 1;
            let _ = app.emit(
                "sift://lyrics",
                serde_json::json!({
                    "done": done,
                    "total": total,
                    "track": track.title.value,
                    "found": found,
                }),
            );
            let Some(dest) = &track.dest_rel else {
                continue;
            };
            let artist = track
                .artist
                .clone()
                .unwrap_or_else(|| album.album_artist.value.clone());

            match client
                .find_lyrics(
                    &artist,
                    &track.title.value,
                    &album.title.value,
                    track.duration_secs,
                )
                .await
            {
                Ok(Some(lyrics)) => {
                    let Some((ext, body)) = lyrics.sidecar() else {
                        missing += 1;
                        continue;
                    };
                    // Sidecar shares the audio file's stem, which is how every
                    // player pairs them.
                    let rel = match dest.rsplit_once('.') {
                        Some((stem, _)) => format!("{stem}.{ext}"),
                        None => format!("{dest}.{ext}"),
                    };
                    let local = scratch.join(format!("{}.{ext}", staged.len()));
                    if std::fs::write(&local, body).is_ok() {
                        staged.push((rel, local));
                        found += 1;
                    }
                }
                Ok(None) => missing += 1,
                // A network blip on one track shouldn't abort the whole album.
                Err(_) => missing += 1,
            }
        }
    }

    // Attach to the plan as extras so they ride along in the same tar stream
    // as the audio, verified by the same checksums.
    {
        let mut guard = state.plan.lock();
        if let Some(p) = guard.as_mut() {
            for album in p.albums.iter_mut() {
                for (rel, local) in &staged {
                    if rel.starts_with(&format!("{}/", album.dest_rel)) {
                        album.extras.push(local.clone());
                        album.lyric_dests.push(rel.clone());
                    }
                }
            }
        }
    }

    Ok(LyricsResult { found, missing })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyResult {
    pub checked: usize,
    pub found: usize,
    pub not_found: usize,
    pub edition_mismatch: usize,
    pub renamed: usize,
}

/// Look every album up for real, then re-derive its status.
///
/// MusicBrainz is rate-limited to one request per second and this runs
/// serially, so a large batch takes a while — hence the progress events.
///
/// A lookup never overwrites a tag. Finding a release marks the album as
/// confirmed; not finding one marks it contributable. The only thing that
/// changes a name is an explicit name-language preference, and even then it
/// comes from a curated field rather than a guess.
#[tauri::command]
async fn verify_metadata(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<AppState>>,
    name_language: sift_meta::NameLanguage,
    settings: PlanSettings,
) -> Result<VerifyResult, String> {
    let plan = {
        let guard = state.plan.lock();
        guard.clone().ok_or("no plan loaded")?
    };

    let client = sift_meta::MetaClient::new();
    let mut result = VerifyResult {
        checked: 0,
        found: 0,
        not_found: 0,
        edition_mismatch: 0,
        renamed: 0,
    };

    // (album id, found mbid, issue to add, optional renamed title/artist)
    type Outcome = (
        String,
        Option<String>,
        Option<sift_core::Issue>,
        Option<(String, String)>,
    );
    let mut outcomes: Vec<Outcome> = Vec::new();
    let total = plan.albums.len();

    for (i, album) in plan.albums.iter().enumerate() {
        let _ = app.emit(
            "sift://verify",
            serde_json::json!({ "done": i, "total": total, "album": album.title.value }),
        );

        let count = album.tracks.len() as u32;
        let mut mbid = album.musicbrainz_album_id.clone();
        let mut issue = None;

        if mbid.is_none() {
            match client
                .find_release(&album.album_artist.value, &album.title.value, count)
                .await
            {
                Ok(matches) => {
                    // Require a strong text score AND agreement on track count.
                    // A high score with the wrong track count is usually a
                    // different edition, which is worth flagging rather than
                    // silently accepting.
                    if let Some(exact) = matches
                        .iter()
                        .find(|m| m.score >= 90 && m.track_count_matches)
                    {
                        mbid = Some(exact.id.clone());
                        result.found += 1;
                    } else if let Some(near) = matches.iter().find(|m| m.score >= 90) {
                        issue = Some(sift_core::Issue::MusicBrainzEditionMismatch {
                            local: count,
                            remote: near.track_count.unwrap_or(0),
                        });
                        result.edition_mismatch += 1;
                    } else {
                        issue = Some(sift_core::Issue::NotInMusicBrainz);
                        result.not_found += 1;
                    }
                }
                Err(_) => {
                    // A network failure is not evidence the release is absent.
                    // Leave the album unchecked rather than mislabelling it.
                    continue;
                }
            }
        } else {
            result.found += 1;
        }

        // Name preference: ask VocaDB, which stores curated Japanese / Romaji /
        // English titles as separate fields. This is where `初音ミク` becomes
        // `Hatsune Miku` as a fact rather than a transliteration guess.
        let mut renamed = None;
        if name_language != sift_meta::NameLanguage::AsTagged {
            if let Ok(hits) = client
                .find_vocadb_album(&album.title.value, sift_meta::VOCADB)
                .await
            {
                if let Some(hit) = hits.first() {
                    let pick = match name_language {
                        sift_meta::NameLanguage::Romaji => hit.romaji.clone(),
                        sift_meta::NameLanguage::English => hit.english.clone(),
                        sift_meta::NameLanguage::Japanese => hit.japanese.clone(),
                        sift_meta::NameLanguage::AsTagged => None,
                    };
                    // Coverage is uneven — plenty of entries have no romaji —
                    // so a missing translation leaves the tag alone.
                    if let Some(name) = pick.filter(|n| n != &album.title.value) {
                        renamed = Some((album.album_artist.value.clone(), name));
                        result.renamed += 1;
                    }
                }
            }
        }

        result.checked += 1;
        outcomes.push((album.id.clone(), mbid, issue, renamed));
    }

    // Rebuild once at the end so destinations reflect any renames, then
    // reattach the lookup results.
    let opts: PlanOptions = settings.into();
    let mut guard = state.plan.lock();
    let plan = guard.as_mut().ok_or("no plan loaded")?;

    let mut tracks = Vec::new();
    for album in plan.albums.iter() {
        let outcome = outcomes.iter().find(|(id, ..)| id == &album.id);
        for t in &album.tracks {
            let mut t = t.clone();
            if let Some((_, mbid, _, renamed)) = outcome {
                t.musicbrainz_album_id = mbid.clone();
                if let Some((_, title)) = renamed {
                    t.album = sift_core::Provenanced {
                        value: title.clone(),
                        source: sift_core::Source::Edited,
                    };
                }
            }
            tracks.push(t);
        }
    }

    let source_root = plan.source_root.clone();
    let mut rebuilt = sift_core::build(tracks, &[], &source_root, &opts);
    for album in rebuilt.albums.iter_mut() {
        // Match on the mbid where we have one, since a rename changed the id.
        let outcome = outcomes.iter().find(|(id, mbid, ..)| {
            id == &album.id || (mbid.is_some() && *mbid == album.musicbrainz_album_id)
        });
        if let Some((_, _, issue, _)) = outcome {
            album.checked = true;
            if let Some(i) = issue {
                album.issues.push(i.clone());
            }
            album.recompute_status();
        }
    }

    *guard = Some(rebuilt);
    Ok(result)
}

/// Check everything that could make a long transfer fail, before starting it.
#[tauri::command]
async fn dry_run(
    state: tauri::State<'_, Arc<AppState>>,
    cfg: ServerConfig,
    compression: sift_core::plan::Compression,
) -> Result<sift_transfer::DryRun, String> {
    let plan = {
        let guard = state.plan.lock();
        guard.clone().ok_or("no plan loaded")?
    };
    sift_transfer::dry_run(&plan, &cfg, compression)
        .await
        .map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentMove {
    pub path: PathBuf,
    pub when: String,
    pub files: usize,
    pub bytes: u64,
}

/// Past moves, newest first. The logs were always written; nothing read them,
/// so dismissing the summary made undo unreachable.
#[tauri::command]
fn recent_moves() -> Vec<RecentMove> {
    let dir = dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("sift")
        .join("undo");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out: Vec<RecentMove> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| {
            let raw = std::fs::read(e.path()).ok()?;
            let log: sift_transfer::UndoLog = serde_json::from_slice(&raw).ok()?;
            Some(RecentMove {
                path: e.path(),
                when: log.started_at.format("%Y-%m-%d %H:%M").to_string(),
                files: log.entries.len(),
                bytes: log.entries.iter().map(|x| x.bytes).sum(),
            })
        })
        .collect();
    out.sort_by(|a, b| b.when.cmp(&a.when));
    out.truncate(20);
    out
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub source: String,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub year: Option<u32>,
    pub track_count: Option<u32>,
    pub score: u32,
    /// Alternate names, when the database has them. Lets you pick a
    /// romanisation from the same list rather than through a separate setting.
    pub romaji: Option<String>,
    pub english: Option<String>,
    pub japanese: Option<String>,
}

/// Free-text search across MusicBrainz and VocaDB.
///
/// The automatic pass is deliberately conservative — it only accepts a match
/// when the text score is high AND the track count agrees. This is the manual
/// escape hatch for everything it declined: search whatever you like, look at
/// the candidates, pick one.
#[tauri::command]
async fn search_releases(query: String, artist: Option<String>) -> Result<Vec<Candidate>, String> {
    let client = sift_meta::MetaClient::new();
    let mut out = Vec::new();

    let mb = client
        .find_release(artist.as_deref().unwrap_or(""), &query, 0)
        .await
        .unwrap_or_default();
    for m in mb {
        out.push(Candidate {
            source: "MusicBrainz".into(),
            id: m.id,
            title: m.title,
            artist: m.artist,
            year: m
                .date
                .as_deref()
                .and_then(|d| d.get(..4))
                .and_then(|y| y.parse().ok()),
            track_count: m.track_count,
            score: m.score,
            romaji: None,
            english: None,
            japanese: None,
        });
    }

    // VocaDB second: it's the fallback for doujin and Vocaloid releases that
    // MusicBrainz doesn't carry, and the source of curated romanisations.
    if let Ok(v) = client.find_vocadb_album(&query, sift_meta::VOCADB).await {
        for m in v {
            out.push(Candidate {
                source: "VocaDB".into(),
                id: m.id.to_string(),
                title: m.default_name,
                artist: m.artist,
                year: m.year,
                track_count: None,
                // VocaDB has no relevance score; rank below MusicBrainz exact
                // matches but above its weak ones.
                score: 80,
                romaji: m.romaji,
                english: m.english,
                japanese: m.japanese,
            });
        }
    }

    out.sort_by_key(|c| std::cmp::Reverse(c.score));
    Ok(out)
}

/// Attach a chosen release to an album: sets the id, optionally renames, and
/// clears any "not found" verdict the automatic pass had recorded.
#[tauri::command]
fn apply_release(
    state: tauri::State<'_, Arc<AppState>>,
    album_id: String,
    musicbrainz_id: Option<String>,
    title: Option<String>,
    artist: Option<String>,
    year: Option<u32>,
    settings: PlanSettings,
) -> Result<Plan, String> {
    let mut guard = state.plan.lock();
    let plan = guard.as_mut().ok_or("no plan loaded")?;
    let opts: PlanOptions = settings.into();

    let mut tracks = Vec::new();
    for album in plan.albums.iter() {
        let targeted = album.id == album_id;
        for t in &album.tracks {
            let mut t = t.clone();
            if targeted {
                if let Some(id) = &musicbrainz_id {
                    t.musicbrainz_album_id = Some(id.clone());
                }
                if let Some(v) = &title {
                    t.album = sift_core::Provenanced {
                        value: v.clone(),
                        source: sift_core::Source::Edited,
                    };
                }
                if let Some(v) = &artist {
                    t.album_artist = sift_core::Provenanced {
                        value: v.clone(),
                        source: sift_core::Source::Edited,
                    };
                }
                if let Some(y) = year {
                    t.year = Some(y);
                }
            }
            tracks.push(t);
        }
    }

    let source_root = plan.source_root.clone();
    let mut rebuilt = sift_core::build(tracks, &[], &source_root, &opts);
    // A manual pick counts as checked: you looked, so the purple badge goes.
    for album in rebuilt.albums.iter_mut() {
        if album.musicbrainz_album_id.is_some() {
            album.checked = true;
            album.issues.retain(|i| {
                !matches!(
                    i,
                    sift_core::Issue::NotInMusicBrainz
                        | sift_core::Issue::MusicBrainzEditionMismatch { .. }
                )
            });
            album.recompute_status();
        }
    }
    *guard = Some(rebuilt.clone());
    Ok(rebuilt)
}

/// Index the remote library so the planner can skip what's already there.
#[tauri::command]
async fn index_library(cfg: ServerConfig) -> Result<sift_core::plan::RemoteIndex, String> {
    let session = Session::connect(&cfg).await.map_err(|e| e.to_string())?;
    session
        .index_library(&cfg.library_root)
        .await
        .map_err(|e| e.to_string())
}

/// Start the move. Progress arrives as `sift://progress` events rather than
/// a return value, so the UI can render the phase list live.
#[tauri::command]
async fn start_move(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<AppState>>,
    cfg: ServerConfig,
    delete_source: bool,
    compression: sift_core::plan::Compression,
    chown_group: Option<String>,
) -> Result<(), String> {
    // Explicit scope: parking_lot guards aren't Send, so one accidentally
    // living across the await below turns into an opaque compile error.
    let plan = {
        let guard = state.plan.lock();
        guard.clone().ok_or("no plan loaded")?
    };

    // Cleared per run, not per app launch — otherwise a cancel would poison
    // every subsequent move.
    state
        .cancel
        .store(false, std::sync::atomic::Ordering::Relaxed);

    let opts = MoveOptions {
        compression,
        cancel: state.cancel.clone(),
        delete_source,
        verify: true,
        chown_group,
    };

    let handle = app.clone();
    sift_transfer::execute(&plan, &cfg, &opts, move |p: Progress| {
        let _ = handle.emit("sift://progress", &p);
    })
    .await
    .map_err(|e| e.to_string())?;

    Ok(())
}

/// Ask the running move to stop. It finishes nothing further, leaves staging
/// intact for a resume, and reports what it did manage to place.
#[tauri::command]
fn cancel_move(state: tauri::State<'_, Arc<AppState>>) {
    state
        .cancel
        .store(true, std::sync::atomic::Ordering::Relaxed);
}

#[tauri::command]
async fn undo_move(
    log_path: PathBuf,
    cfg: ServerConfig,
) -> Result<sift_transfer::UndoOutcome, String> {
    sift_transfer::undo(&log_path, &cfg)
        .await
        .map_err(|e| e.to_string())
}

/// Seed a MusicBrainz release editor from tags we already hold.
///
/// The Add Release form is the one MusicBrainz form that CANNOT be seeded with
/// URL query parameters — it only accepts POSTed form data. (Artist, label, and
/// most other editors do take GET params, which is what made the earlier
/// query-string attempt look plausible.) The standard workaround, used by
/// Picard itself, is to write a tiny local HTML page containing a hidden form
/// that submits itself on load, then open that page in the browser.
///
/// Returns the path to the generated page; the caller opens it.
#[tauri::command]
fn musicbrainz_seed_page(
    state: tauri::State<'_, Arc<AppState>>,
    album_id: String,
) -> Result<PathBuf, String> {
    let guard = state.plan.lock();
    let plan = guard.as_ref().ok_or("no plan loaded")?;
    let album = plan
        .albums
        .iter()
        .find(|a| a.id == album_id)
        .ok_or("album not found")?;

    let mut fields: Vec<(String, String)> = vec![
        ("name".into(), album.title.value.clone()),
        (
            "artist_credit.names.0.name".into(),
            album.album_artist.value.clone(),
        ),
        // Prefills the artist search box, so the editor can match an existing
        // artist rather than offering to create a duplicate.
        (
            "artist_credit.names.0.artist.name".into(),
            album.album_artist.value.clone(),
        ),
    ];

    if let Some(y) = album.year {
        fields.push(("events.0.date.year".into(), y.to_string()));
    }

    // Tracks are grouped per medium: disc 1 is medium 0, and the indices must
    // be consecutive from zero with at least one track each.
    let mut discs: std::collections::BTreeMap<u32, Vec<&sift_core::Track>> =
        std::collections::BTreeMap::new();
    for t in &album.tracks {
        discs.entry(t.disc_no.unwrap_or(1)).or_default().push(t);
    }

    for (medium_idx, (_disc, tracks)) in discs.iter().enumerate() {
        for (track_idx, t) in tracks.iter().enumerate() {
            let base = format!("mediums.{medium_idx}.track.{track_idx}");
            fields.push((format!("{base}.name"), t.title.value.clone()));
            if let Some(n) = t.track_no {
                fields.push((format!("{base}.number"), n.to_string()));
            }
            if let Some(d) = t.duration_secs {
                // Length is milliseconds when given as a bare integer.
                fields.push((format!("{base}.length"), (d * 1000).to_string()));
            }
        }
    }

    fields.push((
        "edit_note".into(),
        "Seeded from local file tags via Sift.".into(),
    ));

    let inputs: String = fields
        .iter()
        .map(|(k, v)| {
            format!(
                "<input type=\"hidden\" name=\"{}\" value=\"{}\">",
                html_escape(k),
                html_escape(v)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    let html = format!(
        r#"<!doctype html>
<meta charset="utf-8">
<title>Opening MusicBrainz…</title>
<body style="background:#07060b;color:#e6dcff;font-family:system-ui;padding:2rem">
<p>Sending {} tracks to the MusicBrainz release editor…</p>
<form id="f" method="post" action="https://musicbrainz.org/release/add" accept-charset="UTF-8">
{}
</form>
<script>document.getElementById("f").submit();</script>
"#,
        album.tracks.len(),
        inputs
    );

    let path = std::env::temp_dir().join(format!("sift-mb-{}.html", std::process::id()));
    std::fs::write(&path, html).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Escapes for an HTML attribute value. Album and track names are arbitrary
/// text from tags, so a stray quote would otherwise break out of the attribute.
fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_store::Builder::new().build())
        .setup(|app| {
            app.manage(Arc::new(AppState::default()));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            scan_directory,
            apply_edit,
            apply_bulk_edit,
            test_connection,
            find_ssh_keys,
            encoder_available,
            create_ssh_key,
            encode_setup_code,
            decode_setup_code,
            load_config,
            save_config,
            index_library,
            fetch_lyrics,
            verify_metadata,
            search_releases,
            apply_release,
            dry_run,
            recent_moves,
            album_art,
            tailscale::tailscale_status,
            tailscale::tailscale_install,
            tailscale::tailscale_connect,
            start_move,
            cancel_move,
            undo_move,
            musicbrainz_seed_page,
        ])
        .run(tauri::generate_context!())
        .expect("error while running sift");
}
