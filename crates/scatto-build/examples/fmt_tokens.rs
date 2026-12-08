use std::{env, fs, io};

use scatto_syntax::{SyntaxKind, parse};
use serde::Serialize;

#[derive(Serialize)]
struct Snapshot {
    source_bytes: usize,
    tokens: Vec<(u8, usize, usize, i64, usize)>,
}

// Keep these wire tags in sync with token_kind in the Scatto formatter.
fn token_kind(kind: SyntaxKind) -> u8 {
    use SyntaxKind::*;

    match kind {
        LINE_COMMENT | DOC_COMMENT | BLOCK_COMMENT => 1,
        L_PAREN => 2,
        L_BRACE => 3,
        L_BRACKET => 4,
        R_PAREN => 5,
        R_BRACE => 6,
        R_BRACKET => 7,
        COMMA | SEMICOLON | COLON => 8,
        DOT => 9,
        QUESTION => 10,
        QUESTION_QUESTION => 11,
        BANG => 12,
        MINUS => 13,
        EQ | EQ_EQ | BANG_EQ | LT | LT_EQ | GT | GT_EQ | PLUS | STAR | SLASH | PERCENT
        | AMP_AMP | PIPE_PIPE | ARROW | FAT_ARROW => 14,
        IDENT => 15,
        INT_LITERAL | FLOAT_LITERAL | STRING_LITERAL | TRUE | FALSE => 16,
        UNDERSCORE => 17,
        EFFECTS => 18,
        ELSE => 19,
        _ if kind.is_keyword() => 20,
        _ => 21,
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = env::args_os()
        .nth(1)
        .ok_or("Usage: fmt_tokens SOURCE.sctt")?;
    let source = fs::read_to_string(path)?.replace("\r\n", "\n");
    let parsed = parse(&source);
    if let Some(diagnostic) = parsed.diagnostics.first() {
        return Err(diagnostic.to_string().into());
    }

    let mut snapshot = Snapshot {
        source_bytes: source.len(),
        tokens: Vec::new(),
    };
    let mut previous_end = 0;
    for token in parsed
        .syntax
        .descendants_with_tokens()
        .filter_map(|it| it.into_token())
    {
        if matches!(token.kind(), SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE) {
            continue;
        }
        let start = usize::from(token.text_range().start());
        let end = usize::from(token.text_range().end());
        let gap = &source.as_bytes()[previous_end..start];
        let newlines = gap.iter().filter(|&&byte| byte == b'\n').count();
        let canonical_gap = gap[..newlines].iter().all(|&byte| byte == b'\n')
            && gap[newlines..].iter().all(|&byte| byte == b' ');
        let newlines = i64::try_from(newlines)?;
        // Negative values retain the newline count for gaps with noncanonical byte order or tabs.
        let gap_code = if canonical_gap {
            newlines
        } else {
            -1 - newlines
        };
        let tail = token.text().len() - token.text().trim_end_matches([' ', '\n']).len();
        snapshot
            .tokens
            .push((token_kind(token.kind()), start, end, gap_code, tail));
        previous_end = end;
    }
    serde_json::to_writer(io::stdout().lock(), &snapshot)?;
    Ok(())
}
