//! Demonstrates the case VocaDB exists for: curated romanization.
#[tokio::main]
async fn main() {
    let c = sift_meta::MetaClient::new();
    for q in [
        "ボーカロイド",
        "kz(livetune)",
        "ハチ",
        "EXIT TUNES PRESENTS Vocalogenesis",
    ] {
        println!("== {q}");
        match c.find_vocadb_album(q, sift_meta::VOCADB).await {
            Ok(v) if v.is_empty() => println!("  no results"),
            Ok(v) => {
                for m in v.iter().take(2) {
                    println!(
                        "  default={}\n    romaji={:?}\n    english={:?}\n    japanese={:?}",
                        m.default_name, m.romaji, m.english, m.japanese
                    );
                }
            }
            Err(e) => println!("  ERROR {e}"),
        }
    }
}
