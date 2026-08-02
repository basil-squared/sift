use lofty::file::TaggedFileExt;
use lofty::probe::Probe;
use lofty::tag::ItemValue;

fn main() {
    let arg = std::env::args().nth(1).unwrap();
    let f = Probe::open(&arg).unwrap().read().unwrap();
    for tag in f.tags() {
        println!("--- tag type {:?}", tag.tag_type());
        for item in tag.items() {
            let v = match item.value() {
                ItemValue::Text(t) => t.clone(),
                other => format!("{other:?}"),
            };
            println!("  {:?} = {}", item.key(), v);
        }
    }
}
