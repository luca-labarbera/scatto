use std::env;
use std::error::Error;
use std::fs;

fn checksum(line: &str) -> i64 {
    let mut total = 0i64;
    let mut cursor = 0usize;
    for value in line.chars() {
        total += (cursor as i64 + 1) * i64::from(!(value as u32 == 0) as u8);
        cursor += value.len_utf8();
    }
    total
}

fn main() -> Result<(), Box<dyn Error>> {
    let path = env::var("REALISTIC_INPUT")?;
    let source = fs::read_to_string(path)?;
    let bytes = source.as_bytes();
    let mut offset = 0usize;
    let mut total = 0i64;
    while offset < 2048 {
        let line = std::str::from_utf8(&bytes[offset..offset + 64])?;
        total += checksum(line);
        offset += 64;
    }
    println!("{total}");
    println!("{}", source.chars().count());
    Ok(())
}
