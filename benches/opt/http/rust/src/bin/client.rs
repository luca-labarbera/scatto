use std::env;
use std::fs;

use scatto_net::{Client, RequestOptions, body_text};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let url = args.next().ok_or("missing URL")?;
    let ca_path = args.next().ok_or("missing CA path")?;
    let max_body_bytes = args
        .next()
        .ok_or("missing maximum body size")?
        .parse::<usize>()?;
    if args.next().is_some() {
        return Err("unexpected arguments".into());
    }

    let ca = fs::read(ca_path)?;
    let client = Client::test_ca(&ca);
    let response = client.get(
        &url,
        RequestOptions {
            timeout_ms: 10_000,
            max_redirects: 0,
            max_body_bytes,
            headers: Vec::new(),
        },
    )?;
    let body = body_text(&response)?;
    println!("{}", body.chars().count());
    Ok(())
}
