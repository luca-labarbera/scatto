use std::env;
use std::error::Error;
use std::fs;

fn main() -> Result<(), Box<dyn Error>> {
    let path = env::var("REALISTIC_INPUT")?;
    let source = fs::read_to_string(path)?;
    let document: serde_json::Value = serde_json::from_str(&source)?;
    println!(
        "{}",
        document
            .get("service")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing service")?
    );
    println!(
        "{}",
        document
            .get("port")
            .and_then(serde_json::Value::as_i64)
            .ok_or("missing port")?
    );
    let mut total = 0usize;
    for _ in 0..256 {
        let repeated: serde_json::Value = serde_json::from_str(&source)?;
        let metadata = repeated.get("metadata").ok_or("missing metadata")?;
        total += serde_json::to_string(metadata)?.chars().count();
    }
    println!("{total}");
    Ok(())
}
