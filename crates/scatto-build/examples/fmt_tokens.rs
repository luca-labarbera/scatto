use std::{
    env,
    fs::File,
    io::{self, BufRead, Read, Write},
    path::Path,
};

use scatto_source::DEFAULT_MAX_FILE_BYTES;
use scatto_syntax::{LexToken, SyntaxKind, checked_tokens};

// Keep in sync with the logical limit checked by the Scatto renderer.
const TOKENS_PER_FRAME: usize = 1536;
// Two decimal u64 words per token, including separators and brackets.
const _: () = assert!(TOKENS_PER_FRAME * 2 * 21 < 64 * 1024);
const MAX_EDIT_LINE: usize = 64 * 1024;
const MAX_FORMAT_BYTES: usize = 64 * 1024 * 1024;
const RANGE_RADIX: u64 = 1 << 25;
const TAG_RADIX: u64 = 32;
const TOKEN_GROUP_TAG: u64 = 1 << 60;
const EDIT_GROUP_RADIX: u64 = 1 << 15;
const EDIT_GROUP_TAGS: [i64; 3] = [1 << 30, 1 << 45, 1 << 60];
type Token = (u64, u64);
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

fn short_token(word: u64) -> Option<u64> {
    let gap = word >> 22;
    let width = (word >> 14) & 255;
    let tail = (word >> 9) & 31;
    let layout = (word >> 5) & 15;
    // Gap (3 bits), width minus one (5), gap layout (2), and kind (5).
    (gap < 8 && (1..=32).contains(&width) && tail == 0 && layout < 4)
        .then(|| (gap << 12) | ((width - 1) << 7) | (layout << 5) | (word & 31))
}

fn group_tokens(words: &mut [u64]) -> usize {
    let mut read = 0;
    let mut written = 0;
    while let Some(&[first, second, third, fourth]) = words.get(read..read + 4) {
        if let (Some(a), Some(b), Some(c), Some(d)) = (
            short_token(first),
            short_token(second),
            short_token(third),
            short_token(fourth),
        ) {
            words[written] = TOKEN_GROUP_TAG | (a << 45) | (b << 30) | (c << 15) | d;
            written += 1;
            read += 4;
        } else {
            words[written] = first;
            written += 1;
            read += 1;
        }
    }
    words.copy_within(read.., written);
    written + words.len() - read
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
        group_tokens(&mut words[..tokens.len()])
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

fn read_source(path: &Path) -> Result<(String, bool), Box<dyn std::error::Error>> {
    let mut input = String::new();
    File::open(path)?
        .take(DEFAULT_MAX_FILE_BYTES as u64 + 1)
        .read_to_string(&mut input)?;
    if input.len() > DEFAULT_MAX_FILE_BYTES {
        return Err("source exceeds the 16 MiB file limit".into());
    }
    let crlf = input.contains("\r\n");
    if crlf {
        input = input.replace("\r\n", "\n");
    }
    Ok((input, crlf))
}

fn validate(source: &str) -> Result<Vec<LexToken>, String> {
    checked_tokens(source).map_err(|diagnostics| {
        diagnostics.first().map_or_else(
            || "syntax validation failed".to_owned(),
            ToString::to_string,
        )
    })
}

fn export(source: &str, out: impl Write) -> Result<(), Box<dyn std::error::Error>> {
    Ok(write_tokens(source, validate(source)?, out)?)
}

fn write_tokens(source: &str, checked: Vec<LexToken>, mut out: impl Write) -> io::Result<()> {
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
    mut stage_changes: Option<&Path>,
    crlf: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut file = None;
    if crlf && let Some(path) = stage_changes.take() {
        file = Some(io::BufWriter::new(File::create_new(path)?));
    }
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
        let batches: Vec<Vec<i64>> = serde_json::from_slice(&line)?;
        for batch in batches {
            let mut words = batch.into_iter();
            let mut group = 0;
            let mut group_shift = -1;
            loop {
                let (skip, width, layout) = if group_shift >= 0 {
                    let short = (group >> group_shift) & (EDIT_GROUP_RADIX - 1);
                    group_shift -= 15;
                    (short >> 9, (short >> 5) & 15, short & 31)
                } else {
                    let Some(word) = words.next() else { break };
                    if word < 0 {
                        let range = word.unsigned_abs() - 1;
                        let layout =
                            u64::try_from(words.next().ok_or("truncated wide format edit")?)?;
                        (range / RANGE_RADIX, range % RANGE_RADIX, layout)
                    } else if word < 1 << 24 {
                        let word = word as u64;
                        (word >> 16, (word >> 8) & 255, word & 255)
                    } else if let Some(tag) = EDIT_GROUP_TAGS
                        .into_iter()
                        .find(|&tag| (tag..tag * 2).contains(&word))
                    {
                        group = (word - tag) as u64;
                        group_shift = tag.trailing_zeros() as i32 - 15;
                        continue;
                    } else {
                        return Err("invalid packed format edit".into());
                    }
                };
                let skip = usize::try_from(skip)?;
                let width = usize::try_from(width)?;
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
                if let Some(path) = stage_changes {
                    let gap = &source.as_bytes()[start..end];
                    if gap.len() == lines + spaces
                        && gap[..lines] == b"\n\n"[..lines]
                        && gap[lines..].iter().all(|&byte| byte == b' ')
                    {
                        cursor = end;
                        continue;
                    }
                    // The preceding edits kept their bytes. Copy the prefix when the
                    // first change makes the result require file-backed staging.
                    let mut staged = io::BufWriter::new(File::create_new(path)?);
                    staged.write_all(&source.as_bytes()[..cursor])?;
                    file = Some(staged);
                    stage_changes = None;
                }
                let out: &mut dyn Write = match &mut file {
                    Some(staged) => staged,
                    None => &mut out,
                };
                out.write_all(&source.as_bytes()[cursor..start])?;
                out.write_all(&b"\n\n"[..lines])?;
                for _ in 0..spaces / SPACE_PADDING.len() {
                    out.write_all(&SPACE_PADDING)?;
                }
                out.write_all(&SPACE_PADDING[..spaces % SPACE_PADDING.len()])?;
                cursor = end;
            }
        }
    }
    if written + source.len() - cursor > MAX_FORMAT_BYTES {
        return Err("format output exceeds 64 MiB".into());
    }
    let (out, start): (&mut dyn Write, _) = match &mut file {
        Some(staged) => (staged, cursor),
        None if stage_changes.is_some() => (&mut out, 0),
        None => (&mut out, cursor),
    };
    out.write_all(&source.as_bytes()[start..])?;
    out.flush()?;
    Ok(())
}

#[cfg(unix)]
fn open_token_pipe(path: &Path) -> io::Result<File> {
    use std::os::unix::{
        fs::{FileTypeExt, OpenOptionsExt},
        io::AsRawFd,
    };
    use std::time::{Duration, Instant};

    let start = Instant::now();
    // Opening a FIFO for writing must not block if the renderer never opens it.
    loop {
        match File::options()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
        {
            Ok(file) => {
                if !file.metadata()?.file_type().is_fifo() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "expected a token FIFO",
                    ));
                }
                // SAFETY: File keeps the descriptor live and F_SETFL takes a c_int mask.
                // Only O_NONBLOCK was set by the opener. Writes can now block on the reader.
                if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFL, 0 as libc::c_int) } == -1 {
                    return Err(io::Error::last_os_error());
                }
                return Ok(file);
            }
            Err(error)
                if error.raw_os_error() == Some(libc::ENXIO)
                    && start.elapsed() < Duration::from_secs(30) =>
            {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(unix)]
fn pipeline(
    source_path: &Path,
    fifo: std::path::PathBuf,
    out: impl Write,
    stage_changes: Option<&Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    use std::{sync::Arc, thread};

    let (source, crlf) = read_source(source_path)?;
    let source = Arc::new(source);
    let checked = validate(&source)?;
    let snapshot = Arc::clone(&source);
    let producer = thread::Builder::new().spawn(move || {
        let result = open_token_pipe(&fifo)
            .and_then(|writer| write_tokens(&snapshot, checked, io::BufWriter::new(writer)));
        if let Err(error) = result {
            // The editor can still be waiting for this producer. Closing the process
            // also lets the launcher discard any staged bytes and stop the renderer.
            let _ = writeln!(io::stderr().lock(), "cannot export tokens: {error}");
            std::process::exit(1);
        }
    })?;
    apply(&source, io::stdin().lock(), out, stage_changes, crlf)?;
    producer.join().map_err(|_| "token exporter panicked")?;
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let usage = "Usage: fmt_tokens [--apply] SOURCE.sctt or fmt_tokens --pipeline SOURCE.sctt FIFO [CHANGED_OUTPUT]";
    let first = args.next().ok_or(usage)?;
    let out = io::BufWriter::new(io::stdout().lock());
    match (
        first.to_str(),
        args.next(),
        args.next(),
        args.next(),
        args.next(),
    ) {
        #[cfg(unix)]
        (Some("--pipeline"), Some(path), Some(fifo), stage, None) => pipeline(
            Path::new(&path),
            fifo.into(),
            out,
            stage.as_deref().map(Path::new),
        ),
        (Some("--apply"), Some(path), None, None, None) => apply(
            &read_source(Path::new(&path))?.0,
            io::stdin().lock(),
            out,
            None,
            false,
        ),
        (_, None, None, None, None) if first != "--apply" && first != "--pipeline" => {
            export(&read_source(Path::new(&first))?.0, out)
        }
        _ => Err(usage.into()),
    }
}
