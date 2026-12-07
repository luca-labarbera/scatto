use crate::{HtmlError, parse};

const MAX_PRESCAN_BYTES: usize = 1_024;

/// A charset declaration found in the initial HTML head.
pub enum CharsetDeclaration {
    Charset(String),
    ContentType(String),
}

/// Extracts head declarations from the first 1,024 bytes using the HTML parser.
/// Non-ASCII bytes are masked so this scan makes no assumption about encoding.
pub fn charset_declarations(input: &[u8]) -> Result<Vec<CharsetDeclaration>, HtmlError> {
    let prefix = &input[..input.len().min(MAX_PRESCAN_BYTES)];
    let prefix: String = prefix
        .iter()
        .map(|&byte| {
            if byte.is_ascii() {
                char::from(byte)
            } else {
                '\u{fffd}'
            }
        })
        .collect();
    let document = parse::parse(&prefix)?;
    let Some(head) = document
        .root_element()
        .child_elements()
        .find(|child| child.value().name() == "head")
    else {
        return Ok(Vec::new());
    };
    let mut declarations = Vec::new();
    for meta in head
        .child_elements()
        .filter(|child| child.value().name() == "meta")
    {
        if let Some(label) = meta.attr("charset") {
            declarations.push(CharsetDeclaration::Charset(label.to_owned()));
        } else if let Some(directive) = meta.attr("http-equiv")
            && directive.trim_ascii().eq_ignore_ascii_case("content-type")
            && let Some(content) = meta.attr("content")
        {
            declarations.push(CharsetDeclaration::ContentType(content.to_owned()));
        }
    }
    Ok(declarations)
}
