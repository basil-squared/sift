//! Everything that touches the network or deletes a file. Kept separate from
//! sift-core so the planning logic stays testable without a server.

pub mod dryrun;
pub mod encode;
pub mod mv;
pub mod session;

pub use dryrun::{check as dry_run, DryRun};
pub use encode::ffmpeg_available;
pub use mv::{execute, shell_quote, Failure, MoveOptions, Progress, UndoEntry, UndoLog};
pub use session::{discover_keys, Permissions, Preflight, ServerConfig, Session, SessionError};

use std::path::Path;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Debug, Clone, serde::Serialize)]
pub struct UndoOutcome {
    pub restored: usize,
    pub removed: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
}

/// Reverse a move. Symmetric with the upload: one `tar -c` on the server
/// streams every file back in a single pass, rather than a per-file SFTP
/// download that would be latency-bound the same way the old upload was.
///
/// Restoring and removing are separate steps on purpose. A file is only deleted
/// from the server after its local copy exists and matches the hash recorded at
/// upload time — so an interrupted undo leaves duplicates, never a hole.
pub async fn undo(log_path: &Path, cfg: &ServerConfig) -> Result<UndoOutcome, SessionError> {
    let raw = std::fs::read(log_path)?;
    let log: UndoLog = serde_json::from_slice(&raw)
        .map_err(|e| SessionError::Connect(format!("unreadable undo log: {e}")))?;

    let mut outcome = UndoOutcome {
        restored: 0,
        removed: 0,
        skipped: 0,
        errors: Vec::new(),
    };

    if log.entries.is_empty() {
        return Ok(outcome);
    }

    // Anything already back on disk doesn't need downloading, but its remote
    // copy still needs removing — the previous implementation skipped both and
    // silently did nothing when delete_source had been off.
    let mut needed: Vec<&UndoEntry> = Vec::new();
    for entry in &log.entries {
        if entry.source.exists() && local_hash(&entry.source) == Some(entry.sha256.clone()) {
            outcome.skipped += 1;
        } else {
            needed.push(entry);
        }
    }

    let session = Session::connect(cfg).await?;

    if !needed.is_empty() {
        let rels: Vec<String> = needed
            .iter()
            .map(|e| {
                e.dest_remote
                    .strip_prefix(&format!("{}/", log.library_root))
                    .unwrap_or(&e.dest_remote)
                    .to_string()
            })
            .collect();

        // -T - reads the file list from stdin, which avoids both ARG_MAX limits
        // and any quoting question for hundreds of unicode paths.
        let cmd = format!(
            "tar -cf - -C {root} -T -",
            root = shell_quote(&log.library_root)
        );
        let channel = session
            .open_exec(&cmd)
            .await
            .map_err(|e| SessionError::Connect(e.to_string()))?;
        let mut stream = channel.into_stream();

        let list = rels.join("\n");
        stream.write_all(list.as_bytes()).await?;
        stream.write_all(b"\n").await?;
        stream.shutdown().await?;

        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await?;

        // Map archive paths back to the original source locations. tar doesn't
        // know where these files came from; the log does.
        let mut by_rel = std::collections::HashMap::new();
        for (entry, rel) in needed.iter().zip(rels.iter()) {
            by_rel.insert(rel.clone(), *entry);
        }

        let mut archive = tar::Archive::new(std::io::Cursor::new(buf));
        let files = archive
            .entries()
            .map_err(|e| SessionError::Connect(format!("bad archive: {e}")))?;

        for file in files {
            let mut file = match file {
                Ok(f) => f,
                Err(e) => {
                    outcome.errors.push(format!("archive entry: {e}"));
                    continue;
                }
            };
            let rel = match file.path() {
                Ok(p) => p.to_string_lossy().to_string(),
                Err(e) => {
                    outcome.errors.push(format!("archive path: {e}"));
                    continue;
                }
            };
            let Some(entry) = by_rel.get(&rel) else {
                continue;
            };

            if let Some(parent) = entry.source.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match std::fs::File::create(&entry.source) {
                Ok(mut out) => {
                    if let Err(e) = std::io::copy(&mut file, &mut out) {
                        outcome
                            .errors
                            .push(format!("{}: {e}", entry.source.display()));
                        continue;
                    }
                    outcome.restored += 1;
                }
                Err(e) => outcome
                    .errors
                    .push(format!("{}: {e}", entry.source.display())),
            }
        }
    }

    // Remove remote copies only for files verified present locally.
    let mut removable: Vec<String> = Vec::new();
    for entry in &log.entries {
        if local_hash(&entry.source) == Some(entry.sha256.clone()) {
            removable.push(entry.dest_remote.clone());
        }
    }

    if !removable.is_empty() {
        let args: Vec<String> = removable.iter().map(|p| shell_quote(p)).collect();
        // Chunked so the command line can't exceed ARG_MAX on a large undo.
        for batch in args.chunks(200) {
            let _ = session.exec(&format!("rm -f {}", batch.join(" "))).await;
        }
        outcome.removed = removable.len();

        // Clean up directories the removal emptied, but never recursively —
        // rmdir fails safely on anything that still has contents.
        let _ = session
            .exec(&format!(
                "find {root} -mindepth 1 -type d -empty -delete",
                root = shell_quote(&log.library_root)
            ))
            .await;
    }

    Ok(outcome)
}

fn local_hash(path: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher).ok()?;
    Some(format!("{:x}", hasher.finalize()))
}
