//! A dry run that actually checks things.
//!
//! The point is to catch, before a long transfer starts, the failures that
//! otherwise surface twenty minutes in: not enough disk, an unwritable root, a
//! missing encoder, a destination that already holds different files.

use crate::session::{ServerConfig, Session, SessionError};
use serde::Serialize;
use sift_core::{plan::Compression, Plan};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DryRun {
    pub albums: usize,
    pub files: usize,
    /// Bytes on disk for everything that will be sent.
    pub source_bytes: u64,
    /// Best estimate of what will land on the server, after compression.
    pub estimated_bytes: u64,
    pub free_bytes: u64,
    pub enough_space: bool,
    pub library_writable: bool,
    pub encoder_ready: bool,
    /// Albums whose destination already holds files we aren't sending.
    pub collisions: Vec<String>,
    /// Bytes already sitting in staging from an interrupted run.
    pub resumable_bytes: u64,
    pub warnings: Vec<String>,
}

/// Ratios measured on realistic audio starting from FLAC at its default level.
/// Deliberately conservative — an estimate that under-promises space savings is
/// safer than one that over-promises and runs the disk out.
fn ratio(mode: Compression) -> f64 {
    match mode {
        Compression::None => 1.0,
        Compression::FlacReencode => 0.99,
        Compression::OpusHigh => 0.20,
        Compression::OpusSmall => 0.12,
    }
}

pub async fn check(
    plan: &Plan,
    cfg: &ServerConfig,
    compression: Compression,
) -> Result<DryRun, SessionError> {
    let session = Session::connect(cfg).await?;
    let pre = session.preflight(cfg).await?;
    let index = session.index_library(&cfg.library_root).await?;

    let albums: Vec<_> = plan.movable().collect();
    let files: usize = albums.iter().map(|a| a.pending_tracks().len()).sum();
    let source_bytes: u64 = albums.iter().map(|a| a.pending_bytes()).sum();

    // Lossy sources pass through untouched in every mode, so the ratio only
    // applies to the lossless portion.
    let mut estimated = 0f64;
    for album in &albums {
        for t in album.pending_tracks() {
            let r = if compression.transcodes(&t.codec) {
                ratio(compression)
            } else {
                1.0
            };
            estimated += t.size_bytes as f64 * r;
        }
    }
    let estimated_bytes = estimated as u64;

    let resumable_bytes: u64 = session
        .exec(&format!(
            "find {} -type f -printf '%s\\n' 2>/dev/null",
            crate::mv::shell_quote(&format!("{}/.sift-staging", cfg.library_root))
        ))
        .await
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().parse::<u64>().ok())
        .sum();

    let mut collisions = Vec::new();
    for album in &albums {
        let prefix = format!("{}/", album.dest_rel);
        let planned: std::collections::BTreeSet<&str> = album
            .tracks
            .iter()
            .filter_map(|t| t.dest_rel.as_deref())
            .collect();
        let strangers = index
            .files
            .keys()
            .filter(|k| k.starts_with(&prefix) && !planned.contains(k.as_str()))
            .count();
        if strangers > 0 {
            collisions.push(format!("{} ({strangers} existing files)", album.dest_rel));
        }
    }

    let encoder_ready = compression == Compression::None || crate::encode::ffmpeg_available();

    let mut warnings = Vec::new();
    if !encoder_ready {
        warnings.push(
            "ffmpeg isn't installed, so files would upload uncompressed at full size.".into(),
        );
    }
    if !pre.library_root_writable {
        warnings.push("The library folder isn't writable by this account.".into());
    }
    if pre.media_group.is_none() {
        warnings.push(
            "Couldn't find Jellyfin's group on the server; files may land unreadable to it.".into(),
        );
    }
    if !pre.root_is_setgid && !pre.can_chown {
        warnings.push(
            "The library root isn't setgid and this account can't chown, so group ownership won't be set.".into(),
        );
    }
    // 5% headroom: a filesystem run to literally zero is a different and worse
    // problem than one that merely got full.
    let enough_space = pre.free_bytes as f64 > estimated_bytes as f64 * 1.05;
    if !enough_space {
        warnings.push("There may not be enough free space on the server.".into());
    }
    if !collisions.is_empty() {
        warnings.push(format!(
            "{} album(s) already hold other files. Nothing will be overwritten — the folders merge.",
            collisions.len()
        ));
    }

    Ok(DryRun {
        albums: albums.len(),
        files,
        source_bytes,
        estimated_bytes,
        free_bytes: pre.free_bytes,
        enough_space,
        library_writable: pre.library_root_writable,
        encoder_ready,
        collisions,
        resumable_bytes,
        warnings,
    })
}
