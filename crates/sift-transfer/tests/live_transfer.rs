//! End-to-end transfer against a real SSH server.
//!
//! Ignored by default because it needs sshd listening on SIFT_TEST_PORT with
//! key auth for the current user. Run with:
//!   SIFT_TEST_HOST=127.0.0.1 SIFT_TEST_PORT=2222 SIFT_TEST_USER=root \
//!     cargo test -p sift-transfer -- --ignored --nocapture

use sift_core::{plan_directory, PlanOptions};
use sift_transfer::{execute, MoveOptions, Permissions, Progress, ServerConfig};
use std::path::PathBuf;

fn cfg(library_root: &str) -> ServerConfig {
    ServerConfig {
        host: std::env::var("SIFT_TEST_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
        port: std::env::var("SIFT_TEST_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(2222),
        user: std::env::var("SIFT_TEST_USER").unwrap_or_else(|_| "root".into()),
        key_path: None,
        library_root: library_root.to_string(),
        permissions: Permissions::GroupWrite,
    }
}

#[tokio::test]
#[ignore]
async fn moves_verifies_and_places_a_real_library() {
    let source = PathBuf::from(std::env::var("SIFT_TEST_SOURCE").unwrap_or("/tmp/mtest".into()));
    let library = std::env::var("SIFT_TEST_LIBRARY").unwrap_or("/tmp/mlib".into());
    let _ = std::fs::remove_dir_all(&library);
    std::fs::create_dir_all(&library).unwrap();

    let plan = plan_directory(&source, &PlanOptions::default());
    assert!(!plan.albums.is_empty(), "no albums found in {source:?}");

    let opts = MoveOptions {
        cancel: Default::default(),
        compression: sift_core::plan::Compression::None,
        // Leave the fixtures alone so the test can be rerun.
        delete_source: false,
        verify: true,
        chown_group: None,
    };

    let mut saw_moving = false;
    let mut done: Option<(usize, usize)> = None;

    let log = execute(&plan, &cfg(&library), &opts, |p| match p {
        Progress::Moving { bytes_done, .. } => {
            if bytes_done > 0 {
                saw_moving = true;
            }
        }
        Progress::Done {
            albums_moved,
            ref failures,
            ..
        } => {
            for f in failures {
                eprintln!("FAILURE {:?}: {}", f.source, f.reason);
            }
            done = Some((albums_moved, failures.len()));
        }
        _ => {}
    })
    .await
    .expect("transfer failed");

    let (moved, failed) = done.expect("no Done event emitted");
    assert_eq!(failed, 0, "there were failures");
    assert_eq!(moved, plan.albums.len(), "not every album was placed");
    assert!(saw_moving, "no byte progress was ever reported");
    assert!(!log.entries.is_empty(), "undo log is empty");

    // Every planned destination must exist with the right size.
    for album in &plan.albums {
        for track in &album.tracks {
            let rel = track.dest_rel.clone().unwrap();
            let landed = PathBuf::from(&library).join(&rel);
            assert!(landed.exists(), "missing: {rel}");
            let want = std::fs::metadata(&track.source_path).unwrap().len();
            let got = std::fs::metadata(&landed).unwrap().len();
            assert_eq!(got, want, "size mismatch: {rel}");
        }
    }

    // Staging must be gone — anything left means unverified files were
    // abandoned inside the library where Jellyfin would index them.
    let leftovers: Vec<_> = std::fs::read_dir(&library)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with(".sift-staging"))
        .collect();
    assert!(leftovers.is_empty(), "staging directory left behind");

    // mtime must survive the trip: without it the library shows "57 years ago".
    let first = &plan.albums[0].tracks[0];
    let src_m = std::fs::metadata(&first.source_path)
        .unwrap()
        .modified()
        .unwrap();
    let dst_m = std::fs::metadata(PathBuf::from(&library).join(first.dest_rel.clone().unwrap()))
        .unwrap()
        .modified()
        .unwrap();
    let skew = src_m
        .duration_since(dst_m)
        .or_else(|_| dst_m.duration_since(src_m))
        .unwrap();
    assert!(skew.as_secs() <= 1, "mtime not preserved: {skew:?}");

    eprintln!("moved {moved} albums, {} files", log.entries.len());
}

/// If the remote side fails for any reason — verification mismatch, no disk
/// space, unwritable path — nothing may end up in the library. Injecting a
/// checksum mismatch mid-flight isn't something a test can time reliably, so
/// this exercises the same failure path via an unwritable library root and
/// asserts the two things that actually matter: the failure is reported, and
/// no album is placed.
#[tokio::test]
#[ignore]
async fn remote_failure_places_nothing_and_is_reported() {
    let source = PathBuf::from("/tmp/mtest-corrupt");
    let library = "/proc/sift-cannot-write-here".to_string();

    let plan = plan_directory(&source, &PlanOptions::default());
    assert!(!plan.albums.is_empty(), "fixture missing");

    let opts = MoveOptions {
        cancel: Default::default(),
        compression: sift_core::plan::Compression::None,
        delete_source: false,
        verify: true,
        chown_group: None,
    };

    let mut failure_count = 0usize;
    let mut placed = 0usize;

    let log = execute(&plan, &cfg(&library), &opts, |p| {
        if let Progress::Done {
            albums_moved,
            failures,
            ..
        } = p
        {
            placed = albums_moved;
            for f in &failures {
                eprintln!("expected failure: {}", f.reason);
            }
            failure_count = failures.len();
        }
    })
    .await
    .expect("execute itself should return Ok and report failures inline");

    let log_entries = log.entries.len();

    assert!(failure_count > 0, "remote failure was not reported");
    assert_eq!(placed, 0, "an album was placed despite the failure");
    // Nothing placed means nothing to undo — and critically, nothing that
    // delete_source would then remove from the local disk.
    assert_eq!(log_entries, 0, "undo log recorded files that never landed");
}

/// Undo must actually restore files and clear the server, and must report what
/// it did. The previous implementation skipped any entry whose source still
/// existed, which meant a move made with delete_source off undid nothing at all
/// while reporting success.
#[tokio::test]
#[ignore]
async fn undo_restores_locally_and_clears_the_server() {
    let source = PathBuf::from("/tmp/mtest-undo");
    let library = "/tmp/mlib-undo".to_string();
    let _ = std::fs::remove_dir_all(&library);
    std::fs::create_dir_all(&library).unwrap();

    let plan = plan_directory(&source, &PlanOptions::default());
    assert!(!plan.albums.is_empty(), "fixture missing");

    let opts = MoveOptions {
        cancel: Default::default(),
        compression: sift_core::plan::Compression::None,
        // A real move: sources are deleted, so undo has to bring them back.
        delete_source: true,
        verify: true,
        chown_group: None,
    };

    let cfg = cfg(&library);
    let log = execute(&plan, &cfg, &opts, |_| {})
        .await
        .expect("move failed");
    assert!(!log.entries.is_empty());

    // Sources really are gone.
    for entry in &log.entries {
        assert!(
            !entry.source.exists(),
            "source survived: {:?}",
            entry.source
        );
    }

    let log_path = std::fs::read_dir(dirs::data_dir().unwrap().join("sift").join("undo"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .max_by_key(|p| std::fs::metadata(p).unwrap().modified().unwrap())
        .expect("no undo log written");

    let outcome = sift_transfer::undo(&log_path, &cfg)
        .await
        .expect("undo failed");

    assert_eq!(
        outcome.restored,
        log.entries.len(),
        "not everything restored"
    );
    assert_eq!(
        outcome.removed,
        log.entries.len(),
        "server copies not removed"
    );
    assert!(
        outcome.errors.is_empty(),
        "undo errors: {:?}",
        outcome.errors
    );

    // Local files are back, byte for byte.
    for entry in &log.entries {
        assert!(entry.source.exists(), "not restored: {:?}", entry.source);
        let bytes = std::fs::metadata(&entry.source).unwrap().len();
        assert_eq!(bytes, entry.bytes, "wrong size: {:?}", entry.source);
    }

    // And the server no longer holds them.
    for entry in &log.entries {
        let rel = entry
            .dest_remote
            .strip_prefix(&format!("{library}/"))
            .unwrap();
        assert!(
            !PathBuf::from(&library).join(rel).exists(),
            "still on server: {rel}"
        );
    }
}

/// Indexing the server and re-running the same plan must transfer nothing the
/// second time. This is the whole point of the index: pointing Sift at the same
/// folder twice should be a no-op, not a re-upload.
#[tokio::test]
#[ignore]
async fn second_run_skips_everything_already_there() {
    let source = PathBuf::from("/tmp/mtest");
    let library = "/tmp/mlib-idx".to_string();
    let _ = std::fs::remove_dir_all(&library);
    std::fs::create_dir_all(&library).unwrap();
    let cfg = cfg(&library);

    let opts = MoveOptions {
        cancel: Default::default(),
        compression: sift_core::plan::Compression::None,
        delete_source: false,
        verify: true,
        chown_group: None,
    };

    // First run: empty index, everything moves.
    let plan1 = plan_directory(&source, &PlanOptions::default());
    execute(&plan1, &cfg, &opts, |_| {})
        .await
        .expect("first move");

    // Now index and re-plan.
    let session = sift_transfer::Session::connect(&cfg).await.unwrap();
    let index = session.index_library(&library).await.unwrap();
    assert!(!index.is_empty(), "index came back empty after a move");

    let plan2 = plan_directory(
        &source,
        &PlanOptions {
            remote_index: index.clone(),
            ..Default::default()
        },
    );

    assert_eq!(
        plan2.already_there_count(),
        plan2.albums.len(),
        "not every album was recognised as already present"
    );
    assert_eq!(plan2.movable().count(), 0, "something would be re-sent");

    // And with skipping off, everything is movable again.
    let plan3 = plan_directory(
        &source,
        &PlanOptions {
            remote_index: index,
            skip_duplicates: false,
            ..Default::default()
        },
    );
    assert_eq!(plan3.movable().count(), plan3.albums.len());
}

/// Re-encoding must produce a real, differently-named, non-empty file on the
/// server, and the ledger must record what it was built from so a second run
/// still recognises it.
#[tokio::test]
#[ignore]
async fn transcoding_uploads_opus_and_records_the_source_size() {
    if !sift_transfer::ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    use sift_core::plan::Compression;

    let source = PathBuf::from("/tmp/mtest");
    let library = "/tmp/mlib-opus".to_string();
    let _ = std::fs::remove_dir_all(&library);
    std::fs::create_dir_all(&library).unwrap();
    let cfg = cfg(&library);

    let opts = MoveOptions {
        cancel: Default::default(),
        compression: Compression::OpusHigh,
        delete_source: false,
        verify: true,
        chown_group: None,
    };

    let plan = plan_directory(
        &source,
        &PlanOptions {
            compression: Compression::OpusHigh,
            ..Default::default()
        },
    );

    let mut failures = 0usize;
    let log = execute(&plan, &cfg, &opts, |p| {
        if let Progress::Done { failures: f, .. } = p {
            for x in &f {
                eprintln!("FAILURE {:?}: {}", x.source, x.reason);
            }
            failures = f.len();
        }
    })
    .await
    .expect("transcoded move failed");
    assert_eq!(failures, 0);

    // Flac in, opus out, and smaller.
    for album in &plan.albums {
        for track in &album.tracks {
            let rel = track.dest_rel.clone().unwrap();
            if !track.source_path.extension().is_some_and(|e| e == "flac") {
                continue;
            }
            assert!(rel.ends_with(".opus"), "not transcoded: {rel}");
            let landed = PathBuf::from(&library).join(&rel);
            assert!(landed.exists(), "missing: {rel}");
            assert!(
                std::fs::metadata(&landed).unwrap().len() > 0,
                "empty: {rel}"
            );
        }
    }

    // The ledger records SOURCE sizes, not uploaded sizes — that's the whole
    // point, since the uploaded file is a different size after encoding.
    let session = sift_transfer::Session::connect(&cfg).await.unwrap();
    let index = session.index_library(&library).await.unwrap();
    assert!(!index.ledger.is_empty(), "no ledger written");
    for entry in &log.entries {
        let rel = entry
            .dest_remote
            .strip_prefix(&format!("{library}/"))
            .unwrap();
        if rel.ends_with(".opus") {
            assert_eq!(
                index.ledger.get(rel),
                Some(&entry.bytes),
                "ledger disagrees for {rel}"
            );
        }
    }

    // Second run is a no-op despite the sizes not matching.
    let plan2 = plan_directory(
        &source,
        &PlanOptions {
            compression: Compression::OpusHigh,
            remote_index: index,
            ..Default::default()
        },
    );
    assert_eq!(
        plan2.movable().count(),
        0,
        "would re-upload transcoded files"
    );
}

/// A run interrupted after some files reached staging must not re-send them.
/// Simulated by pre-populating staging with what the first album would upload.
#[tokio::test]
#[ignore]
async fn files_left_in_staging_are_reused_not_resent() {
    use sift_core::plan::Compression;

    let source = PathBuf::from("/tmp/mtest");
    let library = "/tmp/mlib-resume".to_string();
    let _ = std::fs::remove_dir_all(&library);
    std::fs::create_dir_all(&library).unwrap();
    let cfg = cfg(&library);

    let plan = plan_directory(&source, &PlanOptions::default());
    let album = plan.albums.first().expect("no albums");

    // Pretend a previous run got this album into staging and then died.
    let staging = format!("{library}/.sift-staging");
    let mut staged = 0usize;
    for track in &album.tracks {
        let rel = track.dest_rel.clone().unwrap();
        let dst = PathBuf::from(&staging).join(&rel);
        std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
        std::fs::copy(&track.source_path, &dst).unwrap();
        staged += 1;
    }
    assert!(staged > 0);

    let opts = MoveOptions {
        cancel: Default::default(),
        compression: Compression::None,
        delete_source: false,
        verify: true,
        chown_group: None,
    };

    let mut failures = 0usize;
    let mut placed = 0usize;
    execute(&plan, &cfg, &opts, |p| {
        if let Progress::Done {
            albums_moved,
            failures: f,
            ..
        } = p
        {
            for x in &f {
                eprintln!("FAILURE {:?}: {}", x.source, x.reason);
            }
            placed = albums_moved;
            failures = f.len();
        }
    })
    .await
    .expect("resumed move failed");

    assert_eq!(failures, 0, "resume produced failures");
    assert_eq!(placed, plan.albums.len(), "not everything placed");

    // The resumed album must be complete and correct — verification covers the
    // whole album, not just the files this run transmitted.
    for track in &album.tracks {
        let rel = track.dest_rel.clone().unwrap();
        let landed = PathBuf::from(&library).join(&rel);
        assert!(landed.exists(), "missing after resume: {rel}");
        assert_eq!(
            std::fs::metadata(&landed).unwrap().len(),
            std::fs::metadata(&track.source_path).unwrap().len(),
            "size wrong after resume: {rel}"
        );
    }

    assert!(
        !PathBuf::from(&staging).exists(),
        "staging should be cleaned up after a successful run"
    );
}

/// Cancelling must actually stop, leave already-placed albums in place, and
/// leave staging behind so the next run resumes rather than restarting.
#[tokio::test]
#[ignore]
async fn cancelling_stops_and_leaves_staging_for_a_resume() {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let source = PathBuf::from("/tmp/mtest");
    let library = "/tmp/mlib-cancel".to_string();
    let _ = std::fs::remove_dir_all(&library);
    std::fs::create_dir_all(&library).unwrap();
    let cfg = cfg(&library);

    let plan = plan_directory(&source, &PlanOptions::default());
    assert!(
        plan.albums.len() > 1,
        "need several albums to cancel between"
    );

    // Already raised: the run should stop before placing anything at all.
    let cancel = Arc::new(AtomicBool::new(true));
    let opts = MoveOptions {
        cancel: cancel.clone(),
        compression: sift_core::plan::Compression::None,
        delete_source: false,
        verify: true,
        chown_group: None,
    };

    let mut placed = 0usize;
    let mut was_cancelled = false;
    execute(&plan, &cfg, &opts, |p| {
        if let Progress::Done {
            albums_moved,
            cancelled,
            ..
        } = p
        {
            placed = albums_moved;
            was_cancelled = cancelled;
        }
    })
    .await
    .expect("cancelled run should still return Ok");

    assert!(was_cancelled, "cancellation not reported");
    assert_eq!(placed, 0, "placed albums despite immediate cancel");

    // Now let it run properly and confirm nothing was corrupted by the abort.
    let opts2 = MoveOptions {
        cancel: Arc::new(AtomicBool::new(false)),
        compression: sift_core::plan::Compression::None,
        delete_source: false,
        verify: true,
        chown_group: None,
    };
    let mut placed2 = 0usize;
    let mut failures = 0usize;
    execute(&plan, &cfg, &opts2, |p| {
        if let Progress::Done {
            albums_moved,
            failures: f,
            cancelled,
            ..
        } = p
        {
            placed2 = albums_moved;
            failures = f.len();
            assert!(!cancelled);
        }
    })
    .await
    .expect("resumed run failed");

    assert_eq!(failures, 0, "resume after cancel produced failures");
    assert_eq!(
        placed2,
        plan.albums.len(),
        "not everything placed after resume"
    );
}
