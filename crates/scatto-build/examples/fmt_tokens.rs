use std::{
    env,
    fs::File,
    io::{self, BufRead, Read, Write},
    path::Path,
};

use scatto_source::DEFAULT_MAX_FILE_BYTES;
use scatto_syntax::{SyntaxKind, checked_tokens};

const TOKENS_PER_FRAME: usize = 512;
const MAX_EDIT_LINE: usize = 64 * 1024;
const MAX_FORMAT_BYTES: usize = 64 * 1024 * 1024;
const RANGE_RADIX: u64 = 1 << 25;
const TAG_RADIX: u64 = 32;
type Token = (u64, u64);
type Edit = (u64, u64);
const SPACE_PADDING: [u8; 4096] = [b' '; 4096];

// The formatter uses the contiguous ranges for opening, closing and word-like kinds.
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

fn write_frame(out: &mut impl Write, buffer: &mut Vec<u8>, tokens: &[Token]) -> io::Result<()> {
    buffer.clear();
    let mut words = [0; TOKENS_PER_FRAME * 2];
    let compact = tokens
        .iter()
        .zip(&mut words)
        .all(|(&(widths, layout), word)| {
            let (gap, width) = (widths / RANGE_RADIX, widths % RANGE_RADIX);
            let (tail, gap_layout) = (
                layout / TAG_RADIX / RANGE_RADIX,
                layout / TAG_RADIX % RANGE_RADIX,
            );
            if gap >= 256 || width >= 256 || tail >= 32 || gap_layout >= 16 {
                return false;
            }
            // Gap and width occupy 8 bits each. Then come tail (5), gap layout (4), tag (5).
            *word = (((gap * 256 + width) * 32 + tail) * 16 + gap_layout) * TAG_RADIX
                + layout % TAG_RADIX;
            true
        });
    let word_count = if compact {
        tokens.len()
    } else {
        for (&(widths, layout), pair) in tokens.iter().zip(words.chunks_exact_mut(2)) {
            pair.copy_from_slice(&[widths, layout]);
        }
        tokens.len() * 2
    };
    serde_json::to_writer(&mut *buffer, &words[..word_count])?;
    write!(out, "{:>8}", buffer.len() * 2 + usize::from(!compact))?;
    out.write_all(buffer)
}

fn read_source(path: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let mut input = String::new();
    File::open(path)?
        .take(DEFAULT_MAX_FILE_BYTES as u64 + 1)
        .read_to_string(&mut input)?;
    if input.len() > DEFAULT_MAX_FILE_BYTES {
        return Err("source exceeds the 16 MiB file limit".into());
    }
    Ok(if input.contains("\r\n") {
        input.replace("\r\n", "\n")
    } else {
        input
    })
}

fn export(source: &str, mut out: impl Write) -> Result<(), Box<dyn std::error::Error>> {
    let checked = checked_tokens(source).map_err(|diagnostics| {
        diagnostics.first().map_or_else(
            || "syntax validation failed".to_owned(),
            ToString::to_string,
        )
    })?;
    write!(out, "{:>8}", source.len())?;
    let mut tokens = Vec::with_capacity(TOKENS_PER_FRAME);
    let mut buffer = Vec::new();
    let mut previous_end = 0;
    for token in checked {
        if matches!(token.kind, SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE) {
            continue;
        }
        let start = token.range.start();
        let end = token.range.end();
        let gap = &source.as_bytes()[previous_end..start];
        let newlines = gap.iter().filter(|&&byte| byte == b'\n').count();
        let canonical_gap = gap[..newlines].iter().all(|&byte| byte == b'\n')
            && gap[newlines..].iter().all(|&byte| byte == b' ');
        let text = &source[start..end];
        let tail = text.len() - text.trim_end_matches([' ', '\n']).len();
        // A 16 MiB source fits in 25 bits per relative width.
        // A nonempty token leaves at most 2^24 - 1 newlines in its gap.
        let widths = gap.len() as u64 * RANGE_RADIX + (end - start) as u64;
        let gap_layout = newlines as u64 * 2 + u64::from(!canonical_gap);
        let layout = (tail as u64 * RANGE_RADIX + gap_layout) * TAG_RADIX
            + u64::from(token_kind(token.kind));
        tokens.push((widths, layout));
        if tokens.len() == TOKENS_PER_FRAME {
            write_frame(&mut out, &mut buffer, &tokens)?;
            tokens.clear();
        }
        previous_end = end;
    }
    if !tokens.is_empty() {
        write_frame(&mut out, &mut buffer, &tokens)?;
    }
    write!(out, "{:>8}", 0)?;
    out.flush()?;
    Ok(())
}

fn apply(
    source: &str,
    mut input: impl BufRead,
    mut out: impl Write,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut line = Vec::new();
    let mut cursor = 0usize;
    let mut written = 0usize;
    loop {
        line.clear();
        let length = (&mut input)
            .take(MAX_EDIT_LINE as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if length == 0 || length > MAX_EDIT_LINE || line.last() != Some(&b'\n') {
            return Err("missing or oversized edit frame".into());
        }
        if line == b"true\n" {
            if !input.fill_buf()?.is_empty() {
                return Err("invalid edit stream terminator".into());
            }
            break;
        }
        let batches: Vec<Vec<Edit>> = serde_json::from_slice(&line)?;
        for (range, layout) in batches.into_iter().flatten() {
            let skip = usize::try_from(range / RANGE_RADIX)?;
            let width = usize::try_from(range % RANGE_RADIX)?;
            let lines = (layout % 4) as usize;
            let spaces = usize::try_from(layout / 4)?;
            let start = cursor
                .checked_add(skip)
                .ok_or("invalid format edit range")?;
            let end = start
                .checked_add(width)
                .ok_or("invalid format edit range")?;
            if !(end <= source.len()
                && source.is_char_boundary(start)
                && source.is_char_boundary(end)
                && lines <= 2)
            {
                return Err("invalid format edit range".into());
            }
            if !source.as_bytes()[start..end]
                .iter()
                .all(|byte| matches!(byte, b' ' | b'\t' | b'\n'))
            {
                return Err("format edit changes source tokens".into());
            }
            written = written
                .checked_add(start - cursor + lines)
                .and_then(|length| length.checked_add(spaces))
                .filter(|&length| length <= MAX_FORMAT_BYTES)
                .ok_or("format output exceeds 64 MiB")?;
            out.write_all(&source.as_bytes()[cursor..start])?;
            out.write_all(&b"\n\n"[..lines])?;
            for _ in 0..spaces / SPACE_PADDING.len() {
                out.write_all(&SPACE_PADDING)?;
            }
            out.write_all(&SPACE_PADDING[..spaces % SPACE_PADDING.len()])?;
            cursor = end;
        }
    }
    if written + source.len() - cursor > MAX_FORMAT_BYTES {
        return Err("format output exceeds 64 MiB".into());
    }
    out.write_all(&source.as_bytes()[cursor..])?;
    out.flush()?;
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let usage = "Usage: fmt_tokens [--apply] SOURCE.sctt";
    let first = args.next().ok_or(usage)?;
    let out = io::BufWriter::new(io::stdout().lock());
    match (first.to_str(), args.next(), args.next()) {
        (Some("--apply"), Some(path), None) => {
            apply(&read_source(Path::new(&path))?, io::stdin().lock(), out)
        }
        (_, None, None) if first != "--apply" => export(&read_source(Path::new(&first))?, out),
        _ => Err(usage.into()),
    }
}
