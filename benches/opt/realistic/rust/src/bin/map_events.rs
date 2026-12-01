use std::collections::HashMap;

fn main() {
    let mut counts: HashMap<i64, i64> = HashMap::new();
    for index in 0..25_000i64 {
        let key = (index * 37) % 512;
        let value = counts.entry(key).or_insert(0);
        *value += index % 11;
    }
    let total: i64 = (0..512)
        .map(|probe| *counts.get(&probe).unwrap_or(&-1))
        .sum();
    println!("{total}");
}
