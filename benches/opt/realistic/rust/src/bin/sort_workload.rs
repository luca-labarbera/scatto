fn insertion_sort(mut values: Vec<i64>) -> Vec<i64> {
    for outer in 1..values.len() {
        let key = values[outer];
        let mut inner = outer;
        while inner > 0 && values[inner - 1] > key {
            values[inner] = values[inner - 1];
            inner -= 1;
        }
        values[inner] = key;
    }
    values
}

fn main() {
    let size = 256usize;
    let mut state = 12_345i64;
    let values: Vec<i64> = (0..size)
        .map(|_| {
            state = (state * 1_103_515_245 + 12_345) % 2_147_483_647;
            state % size as i64
        })
        .collect();
    let values = insertion_sort(values);
    let mut hash = 0i64;
    for value in &values {
        hash = (hash * 131 + value) % 1_000_000_007;
    }
    println!("{hash}");
    println!("{}", values[0]);
    println!("{}", values[values.len() - 1]);
}
