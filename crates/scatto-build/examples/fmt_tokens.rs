use std::{env, fs, io};

use scatto_syntax::parse;
use serde_json::json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = env::args_os()
        .nth(1)
        .ok_or("Usage: fmt_tokens SOURCE.sctt")?;
    let source = fs::read_to_string(path)?.replace("\r\n", "\n");
    let parsed = parse(&source);
    if let Some(diagnostic) = parsed.diagnostics.first() {
        return Err(diagnostic.to_string().into());
    }

    let tokens: Vec<_> = parsed
        .syntax
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .map(|token| {
            let kind = token.kind();
            json!({
                "kind": format!("{kind:?}"),
                "text": token.text(),
                "byte_len": token.text().len(),
                "keyword": kind.is_keyword(),
            })
        })
        .collect();
    serde_json::to_writer(io::stdout().lock(), &tokens)?;
    Ok(())
}
