//! Uploading, redesigned around what actually costs time.
//!
//! ## Why not plain SFTP writes
//!
//! SFTP is a request/response protocol: the client sends a WRITE and waits for
//! the acknowledgement before sending the next one. Throughput is therefore
//! bounded by round-trip time, not bandwidth. With a 256 KB write size and a
//! few milliseconds of RTT — which is what Tailscale adds even on a LAN, since
//! every packet goes through WireGuard — you cap out at a fraction of link
//! speed no matter how fast the disks are. Real SFTP clients work around this
//! by pipelining dozens of outstanding writes; `russh-sftp`'s `AsyncWrite`
//! does not, so the naive loop is the slow path.
//!
//! ## What this does instead
//!
//! One `tar` stream per album, piped into an exec channel. SSH's own flow
//! control window paces the transfer, so there are zero application-level round
//! trips while data is moving — it runs at line rate. The remote command is:
//!
//! ```text
//! mkdir -p STAGING && tar -xf - -C STAGING && cd STAGING
//!   && sha256sum -c .sift-manifest && echo SIFT_VERIFIED
//! ```
//!
//! That single command extracts, verifies, and reports. Verification costs no
//! network traffic at all: hashes are computed locally while the tar is built,
//! shipped as a manifest inside the same stream, and checked by the server
//! against what actually landed on its disk. The previous design would have
//! needed a second full download to reach the same confidence.
//!
//! ## Why this is also the safest option
//!
//! - **Atomic per album.** Files extract into a staging directory under the
//!   library root — same filesystem, so final placement is a rename. A
//!   half-transferred album is never visible to Jellyfin.
//! - **Verified before placement.** Nothing enters the library until the server
//!   has confirmed every checksum against its own disk.
//! - **Bounded blast radius.** One stream per album means an interruption costs
//!   one album's progress, not the whole batch.
//! - **Metadata preserved for free.** tar carries mtime and mode in its
//!   headers, so there's no separate chmod/utimes pass to get wrong.

use crate::session::{ServerConfig, Session, SessionError};
use serde::{Deserialize, Serialize};
use sift_core::{Album, Plan};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum Progress {
    Connecting,
    CreatingFolders {
        total: usize,
    },
    Moving {
        file_name: String,
        files_done: usize,
        files_total: usize,
        bytes_done: u64,
        bytes_total: u64,
        bytes_per_sec: u64,
    },
    Finalizing,
    Done {
        albums_moved: usize,
        failures: Vec<Failure>,
        undo_log: PathBuf,
        elapsed_secs: u64,
        /// True when the run stopped early. Whatever was already verified and
        /// placed stays placed; the rest is left in staging for a resume.
        cancelled: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Failure {
    pub source: PathBuf,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UndoEntry {
    pub source: PathBuf,
    pub dest_remote: String,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UndoLog {
    pub started_at: chrono::DateTime<chrono::Utc>,
    pub host: String,
    pub library_root: String,
    pub entries: Vec<UndoEntry>,
}

pub struct MoveOptions {
    pub compression: sift_core::plan::Compression,
    /// Set from another thread to stop the run. Checked between albums and
    /// between stream chunks, so a cancel lands within a fraction of a second
    /// even mid-file.
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub delete_source: bool,
    /// Retained for API compatibility. Verification is now unconditional — it
    /// costs nothing extra, since the manifest rides inside the tar stream.
    pub verify: bool,
    pub chown_group: Option<String>,
}

/// Marker the remote command echoes on success. Anything else in the output is
/// an error from tar or sha256sum, surfaced verbatim.
const OK_MARKER: &str = "SIFT_VERIFIED";
const MANIFEST: &str = ".sift-manifest";
/// Append-only record of destination path to source size, kept at the library
/// root so duplicate detection still works after files have been re-encoded.
pub const LEDGER: &str = ".sift-ledger";
/// Sentinel prefix used to tag which file the following bytes belong to, so the
/// progress display can name it. Never appears in tar data.
const NAME_TAG: &[u8] = b"\x00SIFTNAME\x00";

type FileRecord = (String, String, u64, PathBuf);

pub async fn execute<F>(
    plan: &Plan,
    cfg: &ServerConfig,
    opts: &MoveOptions,
    mut emit: F,
) -> Result<UndoLog, SessionError>
where
    F: FnMut(Progress),
{
    let started = std::time::Instant::now();
    emit(Progress::Connecting);

    let session = Session::connect(cfg).await?;
    let albums: Vec<&Album> = plan.movable().collect();
    let (dir_mode, file_mode) = cfg.permissions.modes();

    emit(Progress::CreatingFolders {
        total: albums.len(),
    });

    // Staging lives under the library root so final placement is a rename on
    // the same filesystem, and so it inherits the root's setgid group.
    // Stable name, not timestamped: a run that dies partway leaves verified
    // files here, and the next run reuses them instead of re-uploading. Under
    // the library root so placement stays a same-filesystem rename.
    let staging = format!("{}/.sift-staging", cfg.library_root);
    session
        .exec(&format!("mkdir -p {}", shell_quote(&staging)))
        .await?;

    // What survived a previous interrupted run. Files here whose size matches
    // what we're about to upload are skipped — that's the resume.
    let resumable: std::collections::BTreeMap<String, u64> = session
        .exec(&format!(
            "find {} -type f -printf '%s\\t%P\\n' 2>/dev/null",
            shell_quote(&staging)
        ))
        .await
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (size, path) = l.split_once('\t')?;
            Some((path.to_string(), size.trim().parse().ok()?))
        })
        .collect();

    // Totals count only what will actually be sent, so the progress bar and
    // ETA reflect the real work rather than including skipped duplicates.
    let files_total: usize = albums.iter().map(|a| a.pending_tracks().len()).sum();
    let bytes_total: u64 = albums.iter().map(|a| a.pending_bytes()).sum();
    let mut files_done = 0usize;
    let mut bytes_done = 0u64;
    let mut failures: Vec<Failure> = Vec::new();
    let mut entries: Vec<UndoEntry> = Vec::new();
    let mut verified: Vec<&Album> = Vec::new();

    let mut cancelled = false;

    for album in &albums {
        // Between albums is the clean stopping point: everything before this
        // is verified and placed, everything after is untouched.
        if opts.cancel.load(std::sync::atomic::Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let done_before = (files_done, bytes_done);
        let result = send_album(
            &session,
            album,
            &staging,
            file_mode,
            dir_mode,
            files_total,
            bytes_total,
            done_before,
            started,
            opts.compression,
            &resumable,
            &opts.cancel,
            &mut emit,
        )
        .await;

        files_done += album.pending_tracks().len();

        match result {
            Ok(records) => {
                bytes_done += album.pending_bytes();
                verified.push(album);
                for (rel, hash, bytes, source) in records {
                    entries.push(UndoEntry {
                        source,
                        dest_remote: format!("{}/{}", cfg.library_root, rel),
                        sha256: hash,
                        bytes,
                    });
                }
            }
            Err(reason) => failures.push(Failure {
                source: PathBuf::from(&album.dest_rel),
                reason,
            }),
        }
    }

    emit(Progress::Finalizing);

    // Placement runs only for albums the server confirmed. Each move is a
    // rename within one filesystem, so it's atomic per album.
    let mut placed = 0usize;
    let mut placed_ok: Vec<String> = Vec::new();
    for album in &verified {
        let src = format!("{}/{}", staging, album.dest_rel);
        let dst = format!("{}/{}", cfg.library_root, album.dest_rel);
        let parent = dst
            .rsplit_once('/')
            .map(|(p, _)| p)
            .unwrap_or("/")
            .to_string();

        // cp -rn then rm when the destination exists: mv fails on a non-empty
        // directory, and merging without ever overwriting is what we want.
        let cmd = format!(
            "set -e; mkdir -p {parent}; if [ -e {dst} ]; then cp -rn {src}/. {dst}/; rm -rf {src}; else mv {src} {dst}; fi; echo {ok}",
            parent = shell_quote(&parent),
            dst = shell_quote(&dst),
            src = shell_quote(&src),
            ok = OK_MARKER
        );
        match session.exec(&cmd).await {
            Ok(out) if out.contains(OK_MARKER) => {
                placed += 1;
                placed_ok.push(album.dest_rel.clone());
            }
            Ok(out) => failures.push(Failure {
                source: PathBuf::from(&album.dest_rel),
                reason: format!("placement failed: {}", out.trim()),
            }),
            Err(e) => failures.push(Failure {
                source: PathBuf::from(&album.dest_rel),
                reason: format!("placement failed: {e}"),
            }),
        }
    }

    // Ledger append, after placement so it only ever describes files that
    // actually made it in. One line per file: source size, tab, dest path.
    if !placed_ok.is_empty() {
        let lines: String = entries
            .iter()
            .filter(|e| {
                placed_ok
                    .iter()
                    .any(|rel| e.dest_remote.contains(rel.as_str()))
            })
            .map(|e| {
                let rel = e
                    .dest_remote
                    .strip_prefix(&format!("{}/", cfg.library_root))
                    .unwrap_or(&e.dest_remote);
                format!("{}\t{}\n", e.bytes, rel)
            })
            .collect();
        if !lines.is_empty() {
            // printf %s rather than echo: the payload contains tabs and
            // newlines, and echo's handling of those is shell-dependent.
            let _ = session
                .exec(&format!(
                    "printf %s {} >> {}",
                    shell_quote(&lines),
                    shell_quote(&format!("{}/{}", cfg.library_root, LEDGER))
                ))
                .await;
        }
    }

    if let Some(group) = &opts.chown_group {
        let _ = session
            .exec(&format!(
                "chgrp -R {g} {r} 2>/dev/null || sudo -n chgrp -R {g} {r}",
                g = shell_quote(group),
                r = shell_quote(&cfg.library_root)
            ))
            .await;
    }

    // tar recreates the artist directory inside staging, and the manifest is
    // extracted there too. Both are expected leftovers once the album has been
    // moved out, so clear them before deciding whether anything real remains.
    //
    // `find -depth -type d -empty -delete` removes empty directories
    // bottom-up, including staging itself. Anything still standing afterwards
    // holds files that failed verification — worth a manual look, so it's
    // reported rather than deleted.
    // On a cancel, staging is deliberately left alone — it holds the partial
    // work the next run will resume from. Only a completed run cleans up.
    let leftover = if cancelled {
        String::new()
    } else {
        session
            .exec(&format!(
                "rm -f {s}/{m}; find {s} -depth -type d -empty -delete 2>/dev/null; \
             if [ -e {s} ]; then echo dirty; else echo clean; fi",
                s = shell_quote(&staging),
                m = MANIFEST
            ))
            .await
            .unwrap_or_default()
    };
    if leftover.contains("dirty") {
        failures.push(Failure {
            source: PathBuf::from(&staging),
            reason: "unverified files left in staging; inspect or delete manually".into(),
        });
    }

    // Only files that actually made it into the library go in the undo log,
    // otherwise undo would try to restore things that were never placed.
    entries.retain(|e| {
        placed_ok
            .iter()
            .any(|rel| e.dest_remote.contains(rel.as_str()))
    });

    let log = UndoLog {
        started_at: chrono::Utc::now(),
        host: cfg.host.clone(),
        library_root: cfg.library_root.clone(),
        entries,
    };
    let log_path = write_undo_log(&log)?;

    // Sources are deleted only after the log is on disk and the files are
    // verified in place. Worst case on a crash is a duplicate, never a loss.
    // A cancelled run still deletes the sources of albums that DID complete —
    // those files are verified on the server, so keeping them would just
    // create duplicates on the next run.
    if opts.delete_source {
        for entry in &log.entries {
            let _ = std::fs::remove_file(&entry.source);
        }
        prune_empty_dirs(&plan.source_root);
    }

    emit(Progress::Done {
        albums_moved: placed,
        failures,
        undo_log: log_path,
        elapsed_secs: started.elapsed().as_secs(),
        cancelled,
    });

    Ok(log)
}

/// Stream one album as a tar into an exec channel, then let the server verify
/// it. Returns (relative path, sha256, bytes, source path) per file.
#[allow(clippy::too_many_arguments)]
async fn send_album<F>(
    session: &Session,
    album: &Album,
    staging: &str,
    file_mode: u32,
    dir_mode: u32,
    files_total: usize,
    bytes_total: u64,
    done_before: (usize, u64),
    started: std::time::Instant,
    compression: sift_core::plan::Compression,
    resumable: &std::collections::BTreeMap<String, u64>,
    cancel: &std::sync::atomic::AtomicBool,
    emit: &mut F,
) -> Result<Vec<FileRecord>, String>
where
    F: FnMut(Progress),
{
    // 2>&1 on the whole group: the channel stream carries stdout only, so
    // without this every remote error arrives as empty output and gets reported
    // as a generic "no output" instead of what tar or sha256sum actually said.
    let cmd = format!(
        "{{ set -e; mkdir -p {s}; tar -xf - -C {s}; cd {s}; sha256sum -c {m} >/dev/null; echo {ok}; }} 2>&1",
        s = shell_quote(staging),
        m = shell_quote(MANIFEST),
        ok = OK_MARKER
    );

    let channel = session
        .open_exec(&cmd)
        .await
        .map_err(|e| format!("exec: {e}"))?;
    let mut stream = channel.into_stream();

    // The tar crate is synchronous, so it runs on a blocking thread and hands
    // finished chunks back over a bounded channel. The bound is what applies
    // backpressure: if the network is slower than the disk, the builder blocks
    // rather than buffering a whole album in memory.
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(8);
    // Only what's actually missing. A partially-copied album re-sends the
    // difference rather than the whole thing.
    let files: Vec<(PathBuf, String)> = album
        .pending_tracks()
        .into_iter()
        .filter_map(|t| t.dest_rel.clone().map(|d| (t.source_path.clone(), d)))
        .collect();

    if files.is_empty() && album.extras.is_empty() {
        return Ok(Vec::new());
    }
    // Most extras keep their filename. Staged lyric sidecars don't: they live
    // in a temp file but have to land beside their track, so their destination
    // is carried alongside rather than derived from the local name.
    let lyric_start = album.extras.len() - album.lyric_dests.len();
    let extras: Vec<(PathBuf, String)> = album
        .extras
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            if i >= lyric_start {
                album
                    .lyric_dests
                    .get(i - lyric_start)
                    .map(|d| (p.clone(), d.clone()))
            } else {
                p.file_name().map(|n| {
                    (
                        p.clone(),
                        format!("{}/{}", album.dest_rel, n.to_string_lossy()),
                    )
                })
            }
        })
        .collect();

    // Encode + hash everything first, in parallel. Encoding is CPU-bound and
    // the upload is network-bound; running them strictly in sequence idles
    // whichever resource isn't currently busy.
    let mode = compression;
    let scratch = std::env::temp_dir().join(format!("sift-encode-{}", std::process::id()));
    let to_prepare: Vec<(PathBuf, String)> = files
        .iter()
        .cloned()
        .chain(extras.iter().cloned())
        .collect();
    let audio_count = files.len();
    let jobs = crate::encode::default_jobs();

    let prep_scratch = scratch.clone();
    let prepared = tokio::task::spawn_blocking(move || {
        crate::encode::prepare_all(&to_prepare, mode, &prep_scratch, jobs, |_, _| {})
    })
    .await
    .map_err(|e| format!("encode task: {e}"))??;

    // Extras are never re-encoded, so anything past the audio count was passed
    // through untouched regardless of mode.
    let _ = audio_count;

    // Resume: a file already sitting in staging at exactly the size we're
    // about to send was uploaded and verified by an earlier run. It still goes
    // in the manifest so it gets re-verified, it just isn't re-transmitted.
    let (send, skip): (Vec<_>, Vec<_>) = prepared
        .iter()
        .cloned()
        .partition(|p| resumable.get(&p.dest_rel) != Some(&p.size));

    let resumed_bytes: u64 = skip.iter().map(|p| p.size).sum();
    let manifest_all = prepared.clone();
    let builder =
        tokio::task::spawn_blocking(move || build_tar(tx, send, manifest_all, file_mode, dir_mode));

    let (files_done, bytes_done) = done_before;
    // Resumed bytes count as progress: they're part of the album and already
    // on the server, so excluding them would make a resumed run appear to
    // stall at zero before jumping.
    let mut sent = resumed_bytes;
    // Zeroed rather than "now" so the first chunk always emits. A small album
    // can finish inside the throttle window, and a progress bar that never
    // moves reads as a hang.
    let mut last_emit = std::time::Instant::now()
        .checked_sub(std::time::Duration::from_secs(1))
        .unwrap_or_else(std::time::Instant::now);
    let mut current = String::new();
    let mut write_err: Option<String> = None;

    while let Some(chunk) = rx.recv().await {
        if let Some(name) = chunk.strip_prefix(NAME_TAG) {
            current = String::from_utf8_lossy(name).to_string();
            continue;
        }
        // Drain the channel on error rather than returning early: dropping the
        // receiver would make the builder thread fail with a confusing "stream
        // closed" that masks the real cause.
        if write_err.is_some() {
            continue;
        }
        // Mid-album cancel. The partial upload is abandoned rather than
        // finished: the album fails verification, nothing is placed, and the
        // bytes already in staging are picked up by the next run's resume.
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            write_err = Some("cancelled".to_string());
            continue;
        }
        if let Err(e) = stream.write_all(&chunk).await {
            write_err = Some(format!("stream write: {e}"));
            continue;
        }
        sent += chunk.len() as u64;

        if last_emit.elapsed().as_millis() >= 100 {
            let secs = started.elapsed().as_secs_f64().max(0.001);
            emit(Progress::Moving {
                file_name: current.clone(),
                files_done,
                files_total,
                bytes_done: bytes_done + sent,
                bytes_total,
                bytes_per_sec: ((bytes_done + sent) as f64 / secs) as u64,
            });
            last_emit = std::time::Instant::now();
        }
    }

    let records = builder
        .await
        .map_err(|e| format!("tar task: {e}"))?
        .map_err(|e| format!("reading source files: {e}"))?;

    if let Some(e) = write_err {
        return Err(e);
    }

    // EOF tells the remote tar the archive is complete.
    stream.shutdown().await.map_err(|e| format!("eof: {e}"))?;

    let mut out = String::new();
    stream
        .read_to_string(&mut out)
        .await
        .map_err(|e| format!("read reply: {e}"))?;

    if !out.contains(OK_MARKER) {
        let msg = out.trim();
        return Err(if msg.is_empty() {
            "remote command produced no output — check that tar and sha256sum exist on the server"
                .into()
        } else {
            msg.to_string()
        });
    }

    // Clean up any scratch directory the encoders left behind.
    let _ = std::fs::remove_dir(&scratch);

    // Final emit so the bar lands on this album's true total even when the
    // whole transfer fit inside one throttle window.
    let secs = started.elapsed().as_secs_f64().max(0.001);
    emit(Progress::Moving {
        file_name: current,
        files_done: files_done + album.pending_tracks().len(),
        files_total,
        bytes_done: bytes_done + sent,
        bytes_total,
        bytes_per_sec: ((bytes_done + sent) as f64 / secs) as u64,
    });

    Ok(records)
}

/// Tar the files that still need sending, plus a manifest covering every file
/// the album should end up with — including ones resumed from a previous run,
/// so verification always checks the complete album rather than just the part
/// this run happened to transmit.
fn build_tar(
    tx: tokio::sync::mpsc::Sender<Vec<u8>>,
    send: Vec<crate::encode::Prepared>,
    manifest_all: Vec<crate::encode::Prepared>,
    file_mode: u32,
    dir_mode: u32,
) -> std::io::Result<Vec<FileRecord>> {
    {
        let mut ar = tar::Builder::new(BlockingChannelWriter { tx: tx.clone() });

        for p in &send {
            let name = p
                .dest_rel
                .rsplit('/')
                .next()
                .unwrap_or(&p.dest_rel)
                .to_string();
            let mut marker = NAME_TAG.to_vec();
            marker.extend_from_slice(name.as_bytes());
            let _ = tx.blocking_send(marker);

            let mut header = tar::Header::new_gnu();
            header.set_size(p.size);
            header.set_mode(file_mode);
            // Source mtime, not the encoder temp file's — the encode happened
            // seconds ago but the music didn't.
            header.set_mtime(
                std::fs::metadata(&p.source)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
            );
            header.set_entry_type(tar::EntryType::Regular);

            let mut f = std::fs::File::open(&p.upload)?;
            // append_data emits a GNU long-name entry automatically when the
            // path exceeds tar's 100-byte field, which music paths routinely do.
            ar.append_data(&mut header, &p.dest_rel, &mut f)?;
        }

        let manifest: String = manifest_all
            .iter()
            .map(|p| format!("{}  {}\n", p.sha256, p.dest_rel))
            .collect();
        let bytes = manifest.into_bytes();
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(dir_mode & 0o666);
        header.set_mtime(0);
        header.set_entry_type(tar::EntryType::Regular);
        ar.append_data(&mut header, MANIFEST, &bytes[..])?;

        ar.finish()?;
    }

    for p in &manifest_all {
        if p.temp {
            let _ = std::fs::remove_file(&p.upload);
            if let Some(d) = p.upload.parent() {
                let _ = std::fs::remove_dir(d);
            }
        }
    }

    Ok(manifest_all
        .into_iter()
        .map(|p| (p.dest_rel, p.sha256, p.source_size, p.source))
        .collect())
}

/// Bridges the synchronous tar writer to the async side.
struct BlockingChannelWriter {
    tx: tokio::sync::mpsc::Sender<Vec<u8>>,
}

impl std::io::Write for BlockingChannelWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.tx
            .blocking_send(buf.to_vec())
            .map_err(|_| std::io::Error::other("upload stream closed"))?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Single-quote for `sh`. Every path we send is user-controlled — album names
/// come from tags — so nothing reaches a command line unquoted.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn write_undo_log(log: &UndoLog) -> Result<PathBuf, SessionError> {
    let dir = dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("sift")
        .join("undo");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}.json", log.started_at.format("%Y%m%d-%H%M%S")));
    std::fs::write(&path, serde_json::to_vec_pretty(log).unwrap_or_default())?;
    Ok(path)
}

fn prune_empty_dirs(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        if entry.path().is_dir() {
            prune_empty_dirs(&entry.path());
            let _ = std::fs::remove_dir(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::shell_quote;

    #[test]
    fn quoting_survives_apostrophes_in_album_names() {
        // "Something's off with my ..." is a real album name in the wild, and
        // an unquoted apostrophe would break out of the shell string.
        assert_eq!(shell_quote("Don't Stop"), r#"'Don'\''t Stop'"#);
    }

    // Pattern-matching the escaped string is a weak test — the only thing that
    // matters is what a real shell does with it. Album names come from tags,
    // which come from files someone else made, so this is untrusted input.
    #[cfg(unix)]
    #[test]
    fn quoting_neutralizes_injection_attempts() {
        for evil in [
            "album'; rm -rf /tmp/nope; echo '",
            "$(whoami)",
            "`id`",
            "a\\b",
            "Don't Stop",
            "Ἀποκάλυψις",
            "* ; & | > <",
        ] {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("printf %s {}", shell_quote(evil)))
                .output()
                .expect("sh");
            assert_eq!(
                String::from_utf8_lossy(&out.stdout),
                evil,
                "shell mangled or executed: {evil}"
            );
        }
    }
}
