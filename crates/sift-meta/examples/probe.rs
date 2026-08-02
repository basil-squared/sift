//! Sanity-check the three services against real queries.
//! Prints only structural facts — never lyric content.
#[tokio::main]
async fn main() {
    let c = sift_meta::MetaClient::new();

    println!("== MusicBrainz");
    match c
        .find_release("Have a Nice Life", "Deathconsciousness", 13)
        .await
    {
        Ok(v) => {
            for m in v.iter().take(3) {
                println!(
                    "  {} | {} | {:?} | tracks={:?} match={} score={}",
                    m.title, m.artist, m.date, m.track_count, m.track_count_matches, m.score
                );
            }
        }
        Err(e) => println!("  ERROR {e}"),
    }

    println!("== MusicBrainz (nonsense query, expect empty)");
    match c
        .find_release(
            "zzzz nonexistent artist qqq",
            "zzzz nonexistent album qqq",
            1,
        )
        .await
    {
        Ok(v) => println!("  {} results", v.len()),
        Err(e) => println!("  ERROR {e}"),
    }

    println!("== VocaDB");
    match c.find_vocadb_album("supercell", sift_meta::VOCADB).await {
        Ok(v) => {
            for m in v.iter().take(3) {
                println!(
                    "  id={} default={} romaji={:?} en={:?} ja={:?} year={:?}",
                    m.id, m.default_name, m.romaji, m.english, m.japanese, m.year
                );
            }
        }
        Err(e) => println!("  ERROR {e}"),
    }

    println!("== LRCLIB (existence only)");
    match c
        .find_lyrics(
            "Daft Punk",
            "Get Lucky",
            "Random Access Memories",
            Some(369),
        )
        .await
    {
        Ok(Some(l)) => {
            let (ext, body) = l.sidecar().unwrap();
            println!(
                "  found: .{ext}, {} bytes, {} lines",
                body.len(),
                body.lines().count()
            );
        }
        Ok(None) => println!("  not found"),
        Err(e) => println!("  ERROR {e}"),
    }
    match c
        .find_lyrics("zzzz nobody", "zzzz nothing", "zzzz", None)
        .await
    {
        Ok(None) => println!("  miss handled cleanly"),
        Ok(Some(_)) => println!("  unexpected hit"),
        Err(e) => println!("  ERROR {e}"),
    }
}
