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
const EDIT_GROUP_BITS: u32 = 12;
const EDIT_GROUP_RADIX: u64 = 1 << EDIT_GROUP_BITS;
const EDIT_PAIR_TAG: i64 = 1 << 25;
const EDIT_RUN_TAG_BIT: u32 = 40;
const PADDING_SPACES: usize = 4096;
const PADDING: [u8; PADDING_SPACES + 2] = {
    let mut pad = [b' '; PADDING_SPACES + 2];
    pad[0] = b'\n';
    pad[1] = b'\n';
    pad
};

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
            // Put the first descriptor in the low bits so the renderer can peel them off.
            words[written] = TOKEN_GROUP_TAG | (d << 45) | (c << 30) | (b << 15) | a;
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

// A wide token changes the frame's encoding. Expand the compact prefix in place.
fn expand_frame(words: &mut Vec<u64>) {
    let count = words.len();
    words.resize(count * 2, 0);
    for index in (0..count).rev() {
        let word = words[index];
        let gap = word >> 22;
        let width = (word >> 14) & 255;
        let tail = (word >> 9) & 31;
        let gap_layout = (word >> 5) & 15;
        let kind = word & 31;
        words[index * 2] = gap * RANGE_RADIX + width;
        words[index * 2 + 1] = (tail * RANGE_RADIX + gap_layout) * TAG_RADIX + kind;
    }
}

fn write_frame(
    out: &mut impl Write,
    buffer: &mut Vec<u8>,
    words: &mut Vec<u64>,
    compact: bool,
) -> io::Result<()> {
    buffer.clear();
    if compact {
        let used = group_tokens(words);
        words.truncate(used);
    }
    serde_json::to_writer(&mut *buffer, words)?;
    write!(out, "{:>8}", buffer.len() * 2 + usize::from(!compact))?;
    out.write_all(buffer)?;
    words.clear();
    Ok(())
}

fn read_source(path: &Path) -> Result<(String, bool), Box<dyn std::error::Error>> {
    let file = File::open(path)?;
    let limit = DEFAULT_MAX_FILE_BYTES as u64 + 1;
    let capacity = file
        .metadata()
        .map_or(0, |metadata| metadata.len().saturating_add(1).min(limit));
    let mut input = String::with_capacity(capacity as usize);
    file.take(limit).read_to_string(&mut input)?;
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

// A single newline followed by spaces, or just spaces. Longer or mixed
// gaps use the full scan so tabs and extra line breaks are still accounted for.
fn is_padding(gap: &[u8]) -> bool {
    PADDING[2..].starts_with(gap.strip_prefix(b"\n").unwrap_or(gap))
}

fn write_tokens(source: &str, checked: Vec<LexToken>, mut out: impl Write) -> io::Result<()> {
    write!(out, "{:>8}", source.len())?;
    let mut words = Vec::with_capacity(TOKENS_PER_FRAME * 2);
    let mut count = 0;
    let mut compact = true;
    let mut buffer = Vec::new();
    let mut previous_end = 0;
    for token in checked {
        if matches!(token.kind, SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE) {
            continue;
        }
        let start = token.range.start();
        let end = token.range.end();
        let gap = &source.as_bytes()[previous_end..start];
        let (newlines, canonical_gap) = match gap {
            [] | [b' '] => (0, true),
            [b'\n'] | [b'\n', b' '] => (1, true),
            [b'\t'] => (0, false),
            [b'\n', b'\t'] => (1, false),
            _ if is_padding(gap) => (usize::from(gap.starts_with(b"\n")), true),
            _ => {
                let newlines = gap.iter().filter(|&&byte| byte == b'\n').count();
                let canonical = gap[..newlines].iter().all(|&byte| byte == b'\n')
                    && gap[newlines..].iter().all(|&byte| byte == b' ');
                (newlines, canonical)
            }
        };
        let text = &source[start..end];
        let tail = match text.as_bytes().last() {
            Some(b' ' | b'\n') => text.len() - text.trim_end_matches([' ', '\n']).len(),
            _ => 0,
        };
        let gap = gap.len() as u64;
        let width = (end - start) as u64;
        let tail = tail as u64;
        let gap_layout = newlines as u64 * 2 + u64::from(!canonical_gap);
        let kind = u64::from(token_kind(token.kind));
        if compact && (gap >= 256 || width >= 256 || tail >= 32 || gap_layout >= 16) {
            expand_frame(&mut words);
            compact = false;
        }
        if compact {
            words.push((gap << 22) | (width << 14) | (tail << 9) | (gap_layout << 5) | kind);
        } else {
            // A 16 MiB source fits in 25 bits per relative width.
            // A nonempty token leaves at most 2^24 - 1 newlines in its gap.
            words.push(gap * RANGE_RADIX + width);
            words.push((tail * RANGE_RADIX + gap_layout) * TAG_RADIX + kind);
        }
        count += 1;
        if count == TOKENS_PER_FRAME {
            write_frame(&mut out, &mut buffer, &mut words, compact)?;
            count = 0;
            compact = true;
        }
        previous_end = end;
    }
    if count > 0 {
        write_frame(&mut out, &mut buffer, &mut words, compact)?;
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
        let mut repeat_budget = TOKENS_PER_FRAME;
        for batch in batches {
            let mut words = batch.into_iter();
            let mut group = 0;
            let mut group_shift = -1;
            let mut repeat = 0;
            let mut repeated = (0, 0, 0);
            loop {
                let (skip, width, layout) = if group_shift >= 0 {
                    let short = (group >> group_shift) & (EDIT_GROUP_RADIX - 1);
                    group_shift -= EDIT_GROUP_BITS as i32;
                    // The first two codes are horizontal. The remaining pairs encode
                    // one or two newlines at indentation depths zero through two.
                    let code = short & 7;
                    let layout = match code {
                        0 | 1 => code * 4,
                        _ => ((code - 2) / 2) * 16 + (code - 2) % 2 + 1,
                    };
                    (short >> 5, (short >> 3) & 3, layout)
                } else if repeat != 0 {
                    repeat -= 1;
                    repeated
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
                    } else if (EDIT_PAIR_TAG..EDIT_PAIR_TAG + (1 << 24)).contains(&word) {
                        group = (word - EDIT_PAIR_TAG) as u64;
                        group_shift = EDIT_GROUP_BITS as i32;
                        continue;
                    } else {
                        let top = word.ilog2();
                        match top {
                            36 | 48 | 60 => {
                                group = (word as u64) ^ (1 << top);
                                group_shift = top as i32 - EDIT_GROUP_BITS as i32;
                            }
                            EDIT_RUN_TAG_BIT => {
                                // A repeat keeps the ordinary edit in the low 24 bits.
                                let data = (word as u64) ^ (1 << top);
                                repeat = (data >> 24) as usize;
                                if repeat < 2 {
                                    return Err("invalid format edit run".into());
                                }
                                repeat_budget = repeat_budget
                                    .checked_sub(repeat)
                                    .ok_or("too many repeated format edits")?;
                                repeated = ((data >> 16) & 255, (data >> 8) & 255, data & 255);
                            }
                            _ => return Err("invalid packed format edit".into()),
                        }
                        continue;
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
                let gap = &source.as_bytes()[start..end];
                let padding = gap.len() >= 16 && is_padding(gap);
                if !padding && !gap.iter().all(|byte| matches!(byte, b' ' | b'\t' | b'\n')) {
                    return Err("format edit changes source tokens".into());
                }
                written = written
                    .checked_add(start - cursor + lines)
                    .and_then(|length| length.checked_add(spaces))
                    .filter(|&length| length <= MAX_FORMAT_BYTES)
                    .ok_or("format output exceeds 64 MiB")?;
                if let Some(path) = stage_changes {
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
                let padded = spaces.min(PADDING_SPACES);
                out.write_all(&PADDING[2 - lines..2 + padded])?;
                let mut left = spaces - padded;
                while left > 0 {
                    let take = left.min(PADDING_SPACES);
                    out.write_all(&PADDING[2..2 + take])?;
                    left -= take;
                }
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
        let result = open_token_pipe(&fifo).and_then(|writer| {
            // Reuse the space previously needed by the frame's stack scratch.
            write_tokens(
                &snapshot,
                checked,
                io::BufWriter::with_capacity(32 * 1024, writer),
            )
        });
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
