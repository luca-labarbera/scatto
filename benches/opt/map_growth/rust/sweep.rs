use std::collections::HashMap;

fn main() {
    let mut args = std::env::args().skip(1);
    let cardinality: i64 = args.next().expect("cardinality").parse().expect("integer");
    let repetitions: i64 = args.next().expect("repetitions").parse().expect("integer");
    let mut total = 0_i64;

    for _ in 0..repetitions {
        let mut values = HashMap::new();
        for index in 0..cardinality {
            values.insert(index, index % 11);
        }

        let mut checksum = 0_i64;
        for probe in 0..cardinality {
            checksum += values.get(&probe).copied().unwrap_or(-1);
        }
        total += checksum;
    }
    println!("{total}");
}
