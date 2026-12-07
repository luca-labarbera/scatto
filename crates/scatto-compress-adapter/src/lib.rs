//! Optional, bounded gzip and zlib operations for Scatto.
//!
//! The adapter uses flate2's pinned pure-Rust miniz_oxide backend. It is a
//! separate static archive and is not pulled into the base runtime.

use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};

pub const MAX_INPUT_BYTES: usize = scatto_abi::compress::MAX_INPUT_BYTES;
pub const MAX_OUTPUT_BYTES: usize = scatto_abi::compress::MAX_OUTPUT_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Gzip,
    Zlib,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InputTooLarge,
    OutputLimit,
    InvalidData,
    InvalidLimit,
}

#[derive(Debug)]
struct OutputLimitReached;

impl std::fmt::Display for OutputLimitReached {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("compression output exceeded the configured limit")
    }
}

impl std::error::Error for OutputLimitReached {}

struct BoundedOutput {
    bytes: Vec<u8>,
    limit: usize,
}

impl BoundedOutput {
    fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(limit.min(16 * 1024)),
            limit,
        }
    }

    fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

impl Write for BoundedOutput {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        if input.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(io::Error::other(OutputLimitReached));
        }
        self.bytes.extend_from_slice(input);
        Ok(input.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn compress(format: Format, input: &[u8], max_output: usize) -> Result<Vec<u8>, Error> {
    validate_limits(input.len(), max_output)?;
    let output = match format {
        Format::Gzip => {
            let mut encoder = flate2::write::GzEncoder::new(
                BoundedOutput::new(max_output),
                flate2::Compression::default(),
            );
            encoder.write_all(input).map_err(map_io)?;
            encoder.finish().map_err(map_io)?.finish()
        }
        Format::Zlib => {
            let mut encoder = flate2::write::ZlibEncoder::new(
                BoundedOutput::new(max_output),
                flate2::Compression::default(),
            );
            encoder.write_all(input).map_err(map_io)?;
            encoder.finish().map_err(map_io)?.finish()
        }
    };
    Ok(output)
}

pub fn decompress(format: Format, input: &[u8], max_output: usize) -> Result<Vec<u8>, Error> {
    validate_limits(input.len(), max_output)?;
    let cursor = io::Cursor::new(input);
    match format {
        Format::Gzip => {
            // bufread decoder stops after exactly one member, so a second
            // member or arbitrary suffix is rejected below.
            let decoder = flate2::bufread::GzDecoder::new(cursor);
            let (output, decoder) = read_limited(decoder, max_output)?;
            if decoder.into_inner().position() as usize != input.len() {
                return Err(Error::InvalidData);
            }
            Ok(output)
        }
        Format::Zlib => {
            let decoder = flate2::bufread::ZlibDecoder::new(cursor);
            let (output, decoder) = read_limited(decoder, max_output)?;
            if decoder.into_inner().position() as usize != input.len() {
                return Err(Error::InvalidData);
            }
            Ok(output)
        }
    }
}

fn read_limited<R: Read>(reader: R, max_output: usize) -> Result<(Vec<u8>, R), Error> {
    let mut output = Vec::with_capacity(max_output.min(16 * 1024));
    let mut reader = reader;
    let mut chunk = [0u8; 8192];
    loop {
        let length = reader.read(&mut chunk).map_err(map_io)?;
        if length == 0 {
            return Ok((output, reader));
        }
        let remaining = max_output.saturating_sub(output.len());
        if length > remaining {
            return Err(Error::OutputLimit);
        }
        output.extend_from_slice(&chunk[..length]);
    }
}

fn validate_limits(input_len: usize, output_limit: usize) -> Result<(), Error> {
    if input_len > MAX_INPUT_BYTES {
        return Err(Error::InputTooLarge);
    }
    if output_limit == 0 || output_limit > MAX_OUTPUT_BYTES {
        return Err(Error::InvalidLimit);
    }
    Ok(())
}

fn map_io(error: io::Error) -> Error {
    if error
        .get_ref()
        .is_some_and(|inner| inner.is::<OutputLimitReached>())
    {
        Error::OutputLimit
    } else {
        Error::InvalidData
    }
}

/// Dedicated compression adapter ABI marker; separate from the base runtime.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_compress_adapter_abi_v1() -> u64 {
    scatto_abi::compress::COMPRESS_ADAPTER_ABI_VERSION
}

/// Compresses or decompresses one bounded buffer.
///
/// Operation codes: 0 gzip compress, 1 gzip decompress, 2 zlib compress,
/// 3 zlib decompress. Status: 0 success, 1 invalid argument/limit, 2 malformed
/// data, 3 output limit, 4 input limit, 5 panic contained.
///
/// # Safety
/// Non-empty input/output ranges must be valid for reads or writes respectively
/// for the call. `output_len` must point to a writable aligned `usize` and must
/// be disjoint from both ranges. Input and output must not overlap.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_compress_v1(
    operation: u32,
    input: *const u8,
    input_len: usize,
    output: *mut u8,
    output_cap: usize,
    output_len: *mut usize,
) -> u32 {
    if output_len.is_null()
        || (input_len != 0 && input.is_null())
        || (output_cap != 0 && output.is_null())
    {
        return 1;
    }
    // SAFETY: validity of output_len is required by this function's contract.
    // Set it before any fallible work so failures cannot expose a stale length.
    unsafe { output_len.write(0) };
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if input_len > MAX_INPUT_BYTES || output_cap == 0 || output_cap > MAX_OUTPUT_BYTES {
            return Err(if input_len > MAX_INPUT_BYTES {
                Error::InputTooLarge
            } else {
                Error::InvalidLimit
            });
        }
        let (format, decompress) = match operation {
            0 => (Format::Gzip, false),
            1 => (Format::Gzip, true),
            2 => (Format::Zlib, false),
            3 => (Format::Zlib, true),
            _ => return Err(Error::InvalidData),
        };
        // SAFETY: caller validity is required above; the input length is
        // capped before constructing the slice. The zero-length case uses a
        // valid empty slice and never passes null to from_raw_parts.
        let source = if input_len == 0 {
            &[]
        } else {
            // SAFETY: the caller contract promises input_len readable bytes.
            unsafe { std::slice::from_raw_parts(input, input_len) }
        };
        let bytes = if decompress {
            self::decompress(format, source, output_cap)
        } else {
            compress(format, source, output_cap)
        }?;
        if bytes.len() > output_cap {
            return Err(Error::OutputLimit);
        }
        // SAFETY: output validity/capacity is part of the call contract, and
        // the produced buffer is no larger than output_cap.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), output, bytes.len()) };
        // SAFETY: output_len validity is part of the call contract.
        unsafe { output_len.write(bytes.len()) };
        Ok(())
    }));
    match outcome {
        Ok(Ok(())) => 0,
        Ok(Err(Error::InvalidLimit)) => 1,
        Ok(Err(Error::InvalidData)) => 2,
        Ok(Err(Error::OutputLimit)) => 3,
        Ok(Err(Error::InputTooLarge)) => 4,
        Err(_) => 5,
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, Format, MAX_OUTPUT_BYTES, compress, decompress};

    #[test]
    fn gzip_and_zlib_round_trip_binary_data() {
        let original = b"Scatto gzip zlib conformance \0 payload";
        for format in [Format::Gzip, Format::Zlib] {
            let encoded = compress(format, original, 1024).unwrap();
            assert_eq!(decompress(format, &encoded, 1024).unwrap(), original);
        }
    }

    #[test]
    fn rejects_truncated_corrupt_trailing_and_second_gzip_member() {
        let encoded = compress(Format::Gzip, b"payload", 1024).unwrap();
        for end in 0..encoded.len() {
            assert_eq!(
                decompress(Format::Gzip, &encoded[..end], 1024),
                Err(Error::InvalidData),
                "gzip prefix length {end} must be rejected"
            );
        }
        assert_eq!(
            decompress(Format::Gzip, b"not gzip", 1024),
            Err(Error::InvalidData)
        );
        let mut trailing = encoded.clone();
        trailing.push(0);
        assert_eq!(
            decompress(Format::Gzip, &trailing, 1024),
            Err(Error::InvalidData)
        );
        let second = compress(Format::Gzip, b"another member", 1024).unwrap();
        let mut concatenated = encoded;
        concatenated.extend(second);
        assert_eq!(
            decompress(Format::Gzip, &concatenated, 1024),
            Err(Error::InvalidData)
        );

        let zlib = compress(Format::Zlib, b"payload", 1024).unwrap();
        let mut zlib_trailing = zlib.clone();
        zlib_trailing.push(0);
        assert_eq!(
            decompress(Format::Zlib, &zlib_trailing, 1024),
            Err(Error::InvalidData)
        );
        for end in 0..zlib.len() {
            assert_eq!(
                decompress(Format::Zlib, &zlib[..end], 1024),
                Err(Error::InvalidData),
                "zlib prefix length {end} must be rejected"
            );
        }
    }

    #[test]
    fn enforces_expansion_budget_and_global_cap() {
        let encoded = compress(Format::Gzip, &vec![b'a'; 8192], 1024).unwrap();
        assert_eq!(
            decompress(Format::Gzip, &encoded, 100),
            Err(Error::OutputLimit)
        );
        assert_eq!(
            compress(Format::Gzip, b"payload", 4),
            Err(Error::OutputLimit)
        );
        assert_eq!(
            compress(Format::Gzip, b"x", MAX_OUTPUT_BYTES + 1),
            Err(Error::InvalidLimit)
        );
        assert_eq!(decompress(Format::Zlib, b"x", 0), Err(Error::InvalidLimit));
    }
}
