fn warm_sample(index: i64) -> i64 {
    (index * 37 + (index * index) % 977) % 1000
}

fn main() {
    let mut total = 0i64;
    let mut total_squares = 0i64;
    let mut high = 0i64;
    for index in 0..250_000i64 {
        let value = warm_sample(index);
        total += value;
        total_squares += value * value;
        if value >= 900 {
            high += 1;
        }
    }
    let mean = total / 250_000;
    let variance = total_squares / 250_000 - mean * mean;
    println!("{total}");
    println!("{variance}");
    println!("{high}");
}
