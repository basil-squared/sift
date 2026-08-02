//! Optional re-encoding before upload.
//!
//! Shells out to ffmpeg rather than linking an encoder: ffmpeg handles every
//! input format lofty can read, and bundling libFLAC/libopus plus decoders for
//! everything else would balloon the binary for a feature many people leave off.
//!
//! Output goes to a temp file rather than a pipe because tar needs the exact
//! byte length in the header before the data, and an encoder's output size
//! isn't known until it finishes.

use sift_core::plan::Compression;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Is a usable encoder available? Checked once at connect so the UI can say so
/// before someone selects a mode that would silently do nothing.
pub fn ffmpeg_available() -> bool {
    ffmpeg_path().is_some()
}

fn ffmpeg_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let names = ["ffmpeg.exe"];
    #[cfg(not(target_os = "windows"))]
    let names = ["ffmpeg"];

    for dir in std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .unwrap_or_default()
    {
        for n in names {
            let p = dir.join(n);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Re-encode `source` according to `mode`, returning the temp file to upload.
/// Returns None when this file should be sent as-is.
pub fn encode(source: &Path, mode: Compression, scratch: &Path) -> Result<Option<PathBuf>, String> {
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if !mode.transcodes(&ext) {
        return Ok(None);
    }

    let ffmpeg = ffmpeg_path().ok_or(
        "ffmpeg isn't installed, so files can't be re-encoded. Install it, or set compression to Off.",
    )?;

    let out_ext = mode.output_ext(&ext);
    let out = scratch.join(format!(
        "{}.{}",
        source
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "track".into()),
        out_ext
    ));
    let _ = std::fs::remove_file(&out);

    let mut cmd = Command::new(&ffmpeg);
    cmd.args(["-nostdin", "-loglevel", "error", "-y", "-i"])
        .arg(source);

    match mode {
        // -compression_level 8 is FLAC's maximum effort. Worth ~1-3% over the
        // default 5 on already-compressed input; the big win only exists when
        // the source is uncompressed.
        Compression::FlacReencode => {
            cmd.args(["-c:a", "flac", "-compression_level", "8"]);
        }
        Compression::OpusHigh => {
            cmd.args(["-c:a", "libopus", "-b:a", "160k", "-vbr", "on"]);
        }
        Compression::OpusSmall => {
            cmd.args(["-c:a", "libopus", "-b:a", "96k", "-vbr", "on"]);
        }
        Compression::None => unreachable!("guarded by transcodes()"),
    }

    // Carry tags and cover art across. Without -map_metadata the output loses
    // everything Jellyfin reads, and the library ends up unusable.
    cmd.args(["-map_metadata", "0", "-map", "0:a"]);
    if out_ext == "flac" {
        // Opus in Ogg can't carry an attached picture stream the way FLAC can;
        // art survives as metadata for FLAC only.
        cmd.args([
            "-map",
            "0:v?",
            "-c:v",
            "copy",
            "-disposition:v",
            "attached_pic",
        ]);
    }
    cmd.arg(&out);

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }

    let result = cmd.output().map_err(|e| format!("running ffmpeg: {e}"))?;
    if !result.status.success() {
        let err = String::from_utf8_lossy(&result.stderr);
        let _ = std::fs::remove_file(&out);
        return Err(format!("re-encoding failed: {}", err.trim()));
    }

    // A "successful" run that produced nothing usable is still a failure, and
    // uploading a zero-byte file would pass checksum verification happily.
    match std::fs::metadata(&out) {
        Ok(m) if m.len() > 0 => Ok(Some(out)),
        _ => {
            let _ = std::fs::remove_file(&out);
            Err("re-encoding produced an empty file".into())
        }
    }
}

/// One file, encoded (or not) and hashed, ready to be tarred.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub source: PathBuf,
    /// The bytes actually uploaded — the source itself when not transcoding.
    pub upload: PathBuf,
    pub dest_rel: String,
    pub sha256: String,
    /// Size of the uploaded bytes.
    pub size: u64,
    /// Size of the original on disk, for the ledger.
    pub source_size: u64,
    /// Present only when a temp file was created and needs cleaning up.
    pub temp: bool,
}

/// Encode and hash a batch of files in parallel.
///
/// Encoding is CPU-bound and the upload is network-bound, so doing them
/// strictly in sequence wastes whichever resource isn't currently busy. This
/// runs `jobs` encoders at once — bounded by core count, since oversubscribing
/// just adds context switching.
///
/// Hashing happens here too, in the same pass that writes the encoder output,
/// so the bytes are only walked once more than strictly necessary.
pub fn prepare_all(
    files: &[(PathBuf, String)],
    mode: Compression,
    scratch: &Path,
    jobs: usize,
    mut on_done: impl FnMut(usize, usize),
) -> Result<Vec<Prepared>, String> {
    use std::sync::mpsc;

    std::fs::create_dir_all(scratch).map_err(|e| e.to_string())?;
    let jobs = jobs.clamp(1, 16);
    let total = files.len();
    let mut out: Vec<Option<Prepared>> = vec![None; total];
    let (tx, rx) = mpsc::channel::<(usize, Result<Prepared, String>)>();

    let mut next = 0usize;
    let mut running = 0usize;
    let mut done = 0usize;
    let mut first_error: Option<String> = None;

    std::thread::scope(|scope| {
        loop {
            // Top the pool back up.
            while running < jobs && next < total && first_error.is_none() {
                let idx = next;
                let (source, dest_rel) = files[idx].clone();
                let scratch = scratch.to_path_buf();
                let tx = tx.clone();
                scope.spawn(move || {
                    let _ = tx.send((idx, prepare_one(source, dest_rel, mode, &scratch)));
                });
                next += 1;
                running += 1;
            }

            if running == 0 {
                break;
            }

            match rx.recv() {
                Ok((idx, Ok(p))) => {
                    out[idx] = Some(p);
                    running -= 1;
                    done += 1;
                    on_done(done, total);
                }
                Ok((idx, Err(e))) => {
                    let _ = idx;
                    running -= 1;
                    done += 1;
                    if first_error.is_none() {
                        first_error = Some(e);
                    }
                }
                Err(_) => break,
            }
        }
    });

    if let Some(e) = first_error {
        // Clean up anything the successful jobs produced; the album won't be
        // sent, so their temp files are just wasted disk.
        for p in out.into_iter().flatten() {
            if p.temp {
                let _ = std::fs::remove_file(&p.upload);
            }
        }
        return Err(e);
    }

    Ok(out.into_iter().flatten().collect())
}

fn prepare_one(
    source: PathBuf,
    dest_rel: String,
    mode: Compression,
    scratch: &Path,
) -> Result<Prepared, String> {
    let source_size = std::fs::metadata(&source)
        .map_err(|e| format!("{}: {e}", source.display()))?
        .len();

    // Unique per destination so two tracks with the same filename in different
    // discs can't collide in the scratch directory.
    let stamp = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        dest_rel.hash(&mut h);
        h.finish()
    };
    let sub = scratch.join(format!("{stamp:016x}"));
    std::fs::create_dir_all(&sub).map_err(|e| e.to_string())?;

    let encoded = encode(&source, mode, &sub)?;
    let temp = encoded.is_some();
    let upload = encoded.unwrap_or_else(|| source.clone());

    let size = std::fs::metadata(&upload)
        .map_err(|e| format!("{}: {e}", upload.display()))?
        .len();
    let sha256 = hash_file(&upload)?;

    Ok(Prepared {
        source,
        upload,
        dest_rel,
        sha256,
        size,
        source_size,
        temp,
    })
}

fn hash_file(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut f, &mut hasher).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// How many encoders to run at once. Leaves a core free so the UI and the
/// upload don't get starved on a small machine.
pub fn default_jobs() -> usize {
    std::thread::available_parallelism()
        .map(|n| (n.get().saturating_sub(1)).max(1))
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sift_core::plan::Compression;

    #[test]
    fn passthrough_formats_are_not_transcoded() {
        let p = Path::new("/tmp/x.mp3");
        let scratch = Path::new("/tmp");
        assert!(encode(p, Compression::OpusHigh, scratch).unwrap().is_none());
        assert!(encode(p, Compression::FlacReencode, scratch)
            .unwrap()
            .is_none());
    }

    #[test]
    fn off_never_transcodes_anything() {
        let scratch = Path::new("/tmp");
        for f in ["a.flac", "a.wav", "a.mp3"] {
            assert!(encode(Path::new(f), Compression::None, scratch)
                .unwrap()
                .is_none());
        }
    }
}
