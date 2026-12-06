use std::{fs, hint::black_box, time::Instant};

const REPLACEMENT: &str = "session=[redacted]";

fn main() {
    let input = fs::read_to_string("data/input.txt").unwrap();
    let pattern = regex::RegexBuilder::new("session=[0-9a-f]{12}")
        .size_limit(1024 * 1024)
        .dfa_size_limit(256 * 1024)
        .nest_limit(64)
        .build()
        .unwrap();
    println!(
        "{}",
        pattern.replace_all(&input, regex::NoExpand(REPLACEMENT))
    );
    let start = Instant::now();
    let mut score = 0;
    for _ in 0..24000 {
        let text = black_box(input.as_str());
        score += usize::from(pattern.is_match(text));
        score += pattern.find(text).map_or(0, |m| m.as_str().chars().count());
        score += pattern
            .replace_all(text, regex::NoExpand(REPLACEMENT))
            .chars()
            .count();
    }
    let elapsed = start.elapsed().as_secs_f64() * 1000.0;
    println!("{score}\n{elapsed}");
}
