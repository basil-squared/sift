//! Shows the three outcomes the verification pass distinguishes.
#[tokio::main]
async fn main() {
    let c = sift_meta::MetaClient::new();
    let cases = [
        (
            "Have a Nice Life",
            "Deathconsciousness",
            13u32,
            "should confirm",
        ),
        (
            "Have a Nice Life",
            "Deathconsciousness",
            4,
            "wrong count -> edition mismatch",
        ),
        (
            "Zzzq Nonexistent",
            "Qqxz Not An Album",
            5,
            "should be absent",
        ),
    ];
    for (artist, album, count, note) in cases {
        let v = c
            .find_release(artist, album, count)
            .await
            .unwrap_or_default();
        let verdict = if let Some(m) = v.iter().find(|m| m.score >= 90 && m.track_count_matches) {
            format!("CONFIRMED ({} tracks)", m.track_count.unwrap_or(0))
        } else if let Some(m) = v.iter().find(|m| m.score >= 90) {
            format!(
                "EDITION MISMATCH (local {} vs remote {})",
                count,
                m.track_count.unwrap_or(0)
            )
        } else {
            "NOT IN MUSICBRAINZ".into()
        };
        println!("{album:<22} n={count:<3} -> {verdict}   [{note}]");
    }
}
