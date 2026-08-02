//! Dumps a plan for a directory. Useful for eyeballing what the tree will show
//! without launching the GUI: `cargo run -p sift-core --example plan_dir -- /path`
use sift_core::{plan_directory, PlanOptions};
use std::path::Path;

fn main() {
    let arg = std::env::args()
        .nth(1)
        .expect("usage: plan_dir <directory>");
    let plan = plan_directory(Path::new(&arg), &PlanOptions::default());

    for album in &plan.albums {
        println!(
            "[{:?}] {} / {}",
            album.status, album.album_artist.value, album.title.value
        );
        println!(
            "  artist src: {:?}   album src: {:?}",
            album.album_artist.source, album.title.source
        );
        for issue in &album.issues {
            println!("  issue: {issue:?}");
        }
        if !album.extras.is_empty() {
            println!("  extras: {:?}", album.extras);
        }
        for t in &album.tracks {
            println!("    -> {}", t.dest_rel.clone().unwrap());
        }
    }
    if !plan.orphans.is_empty() {
        println!("orphans: {}", plan.orphans.len());
    }
}
