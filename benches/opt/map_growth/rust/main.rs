use std::collections::HashMap;

fn main() {
    let mut values = HashMap::new();
    for index in 0..4000_i64 {
        values.insert(index, index % 11);
    }

    let mut checksum = 0_i64;
    for probe in 0..4000_i64 {
        checksum += values.get(&probe).copied().unwrap_or(-1);
    }
    println!("{checksum}");
}
