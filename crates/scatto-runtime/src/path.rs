use std::ptr;

use super::{
    OBJECT_KIND_STRING, alloc_text, runtime_failure, validate_text_object, write_text_result,
};

const PATH_MAX_BYTES: usize = 1024 * 1024;
const PATH_ERROR_INVALID: u32 = 0;
const PATH_ERROR_TOO_LONG: u32 = 1;
const PATH_RESULT_OK: u32 = 1;
const PATH_OPTION_NONE: u32 = 0;
const PATH_OPTION_SOME: u32 = 1;
const PATH_OPTION_RESULT_SIZE: usize = 24;
const PATH_BOOL_RESULT_SIZE: usize = 12;

#[unsafe(no_mangle)]
/// Normalizes one managed UTF-8 path lexically.
///
/// # Safety
///
/// `input` must be a live managed String and `output` must point to at least
/// 24 writable bytes for `Result<String, PathError>`.
pub unsafe extern "C" fn scatto_rt_path_normalize(input: *const u8, output: *mut u8) {
    let text = managed_text(input);
    write_path_string_result(output, normalize(text));
}

#[unsafe(no_mangle)]
/// Joins and normalizes two managed UTF-8 paths.
///
/// # Safety
///
/// `base` and `child` must be live managed Strings and `output` must point to
/// at least 24 writable bytes for `Result<String, PathError>`.
pub unsafe extern "C" fn scatto_rt_path_join(base: *const u8, child: *const u8, output: *mut u8) {
    write_path_string_result(output, join(managed_text(base), managed_text(child)));
}

#[unsafe(no_mangle)]
/// Returns the lexical parent of a managed UTF-8 path.
///
/// # Safety
///
/// `input` must be a live managed String and `output` must point to at least
/// 24 writable bytes for `Result<Option<String>, PathError>`.
pub unsafe extern "C" fn scatto_rt_path_parent(input: *const u8, output: *mut u8) {
    write_path_option_result(output, parent(managed_text(input)));
}

#[unsafe(no_mangle)]
/// Returns the final component of a managed UTF-8 path.
///
/// # Safety
///
/// `input` must be a live managed String and `output` must point to at least
/// 24 writable bytes for `Result<Option<String>, PathError>`.
pub unsafe extern "C" fn scatto_rt_path_file_name(input: *const u8, output: *mut u8) {
    write_path_option_result(output, file_name(managed_text(input)));
}

#[unsafe(no_mangle)]
/// Returns the extension of a managed UTF-8 path.
///
/// # Safety
///
/// `input` must be a live managed String and `output` must point to at least
/// 24 writable bytes for `Result<Option<String>, PathError>`.
pub unsafe extern "C" fn scatto_rt_path_extension(input: *const u8, output: *mut u8) {
    write_path_option_result(output, extension(managed_text(input)));
}

#[unsafe(no_mangle)]
/// Returns the stem of a managed UTF-8 path.
///
/// # Safety
///
/// `input` must be a live managed String and `output` must point to at least
/// 24 writable bytes for `Result<Option<String>, PathError>`.
pub unsafe extern "C" fn scatto_rt_path_stem(input: *const u8, output: *mut u8) {
    write_path_option_result(output, stem(managed_text(input)));
}

#[unsafe(no_mangle)]
/// Reports whether a validated managed UTF-8 path is absolute.
///
/// # Safety
///
/// `input` must be a live managed String and `output` must point to at least
/// 12 writable bytes for `Result<Bool, PathError>`.
pub unsafe extern "C" fn scatto_rt_path_is_absolute(input: *const u8, output: *mut u8) {
    let text = managed_text(input);
    let result = validate_input(text).map(|_| text.starts_with('/'));
    write_path_bool_result(output, result);
}

fn managed_text(input: *const u8) -> &'static str {
    let bytes = validate_text_object(input as usize, OBJECT_KIND_STRING);
    std::str::from_utf8(bytes)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: corrupted managed String\n"))
}

fn validate_input(text: &str) -> Result<(), u32> {
    if text.is_empty() || text.as_bytes().contains(&0) {
        return Err(PATH_ERROR_INVALID);
    }
    if text.len() > PATH_MAX_BYTES {
        return Err(PATH_ERROR_TOO_LONG);
    }
    Ok(())
}

fn normalize(text: &str) -> Result<String, u32> {
    validate_input(text)?;
    let absolute = text.starts_with('/');
    let mut output = String::new();
    for segment in text.split('/') {
        apply_segment(&mut output, segment, absolute)?;
    }
    finish_normalized(output, absolute)
}

fn join(base: &str, child: &str) -> Result<String, u32> {
    validate_input(base)?;
    validate_input(child)?;
    if child.starts_with('/') {
        return normalize(child);
    }
    let absolute = base.starts_with('/');
    let mut output = String::new();
    for segment in base.split('/').chain(child.split('/')) {
        apply_segment(&mut output, segment, absolute)?;
    }
    finish_normalized(output, absolute)
}

fn apply_segment(output: &mut String, segment: &str, absolute: bool) -> Result<(), u32> {
    match segment {
        "" | "." => Ok(()),
        ".." => {
            if output.is_empty() {
                if !absolute {
                    append_segment(output, "..")?;
                }
                return Ok(());
            }
            let final_segment = output.rsplit('/').next().unwrap_or_default();
            if final_segment == ".." {
                append_segment(output, "..")?;
            } else if let Some(position) = output.rfind('/') {
                output.truncate(position);
            } else {
                output.clear();
            }
            Ok(())
        }
        segment => append_segment(output, segment),
    }
}

fn append_segment(output: &mut String, segment: &str) -> Result<(), u32> {
    let separator = usize::from(!output.is_empty());
    let required = output
        .len()
        .checked_add(separator)
        .and_then(|length| length.checked_add(segment.len()))
        .ok_or(PATH_ERROR_TOO_LONG)?;
    if required > PATH_MAX_BYTES {
        return Err(PATH_ERROR_TOO_LONG);
    }
    if separator == 1 {
        output.push('/');
    }
    output.push_str(segment);
    Ok(())
}

fn finish_normalized(output: String, absolute: bool) -> Result<String, u32> {
    if absolute {
        let required = output.len().checked_add(1).ok_or(PATH_ERROR_TOO_LONG)?;
        if required > PATH_MAX_BYTES {
            return Err(PATH_ERROR_TOO_LONG);
        }
        let mut normalized = String::with_capacity(required);
        normalized.push('/');
        normalized.push_str(&output);
        Ok(normalized)
    } else if output.is_empty() {
        Ok(".".to_owned())
    } else {
        Ok(output)
    }
}

fn parent(text: &str) -> Result<Option<String>, u32> {
    let normalized = normalize(text)?;
    if normalized == "/" || normalized == "." {
        return Ok(None);
    }
    let final_segment = normalized.rsplit('/').next().unwrap_or_default();
    if final_segment == ".." {
        return Ok(None);
    }
    match normalized.rsplit_once('/') {
        Some(("", _)) => Ok(Some("/".to_owned())),
        Some((parent, _)) => Ok(Some(parent.to_owned())),
        None => Ok(Some(".".to_owned())),
    }
}

fn file_name(text: &str) -> Result<Option<String>, u32> {
    let normalized = normalize(text)?;
    if normalized == "/" || normalized == "." {
        return Ok(None);
    }
    let final_segment = normalized.rsplit('/').next().unwrap_or_default();
    if final_segment == ".." {
        return Ok(None);
    }
    Ok(Some(final_segment.to_owned()))
}

fn extension(text: &str) -> Result<Option<String>, u32> {
    let Some(name) = file_name(text)? else {
        return Ok(None);
    };
    let Some(position) = name.rfind('.') else {
        return Ok(None);
    };
    if position == 0 {
        return Ok(None);
    }
    Ok(Some(name[position + 1..].to_owned()))
}

fn stem(text: &str) -> Result<Option<String>, u32> {
    let Some(name) = file_name(text)? else {
        return Ok(None);
    };
    let Some(position) = name.rfind('.') else {
        return Ok(Some(name));
    };
    if position == 0 {
        return Ok(Some(name));
    }
    Ok(Some(name[..position].to_owned()))
}

fn write_path_string_result(output: *mut u8, result: Result<String, u32>) {
    match result {
        Ok(value) => {
            let value = alloc_text(OBJECT_KIND_STRING, value.as_bytes());
            write_text_result(output as usize, Some(value), None);
        }
        Err(error) => write_text_result(output as usize, None, Some(error)),
    }
}

fn write_path_option_result(output: *mut u8, result: Result<Option<String>, u32>) {
    if output.is_null() {
        runtime_failure("scatto runtime: null path result storage\n");
    }
    unsafe {
        ptr::write_bytes(output, 0, PATH_OPTION_RESULT_SIZE);
        match result {
            Ok(value) => {
                ptr::write_unaligned(output as *mut u32, PATH_RESULT_OK);
                match value {
                    Some(value) => {
                        let value = alloc_text(OBJECT_KIND_STRING, value.as_bytes());
                        ptr::write_unaligned(output.add(8) as *mut u32, PATH_OPTION_SOME);
                        ptr::write_unaligned(output.add(16) as *mut usize, value);
                    }
                    None => ptr::write_unaligned(output.add(8) as *mut u32, PATH_OPTION_NONE),
                }
            }
            Err(error) => {
                ptr::write_unaligned(output as *mut u32, 0);
                ptr::write_unaligned(output.add(8) as *mut u32, error);
            }
        }
    }
}

fn write_path_bool_result(output: *mut u8, result: Result<bool, u32>) {
    if output.is_null() {
        runtime_failure("scatto runtime: null path result storage\n");
    }
    unsafe {
        ptr::write_bytes(output, 0, PATH_BOOL_RESULT_SIZE);
        match result {
            Ok(value) => {
                ptr::write_unaligned(output as *mut u32, PATH_RESULT_OK);
                ptr::write_unaligned(output.add(4), u8::from(value));
            }
            Err(error) => {
                ptr::write_unaligned(output as *mut u32, 0);
                ptr::write_unaligned(output.add(4) as *mut u32, error);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization_covers_posix_relative_and_absolute_cases() {
        for (input, expected) in [
            ("a//b/./c", "a/b/c"),
            ("a/b/..", "a"),
            ("a/..", "."),
            (".", "."),
            ("..", ".."),
            ("../a/..", ".."),
            ("/", "/"),
            ("//", "/"),
            ("/a//b/./c/..", "/a/b"),
            ("/..", "/"),
            ("/../../a", "/a"),
        ] {
            assert_eq!(normalize(input), Ok(expected.to_owned()), "{input}");
        }
    }

    #[test]
    fn join_uses_an_absolute_child_instead_of_the_base() {
        assert_eq!(join("a/b", "../c"), Ok("a/c".to_owned()));
        assert_eq!(join("/a/b", "c/.."), Ok("/a/b".to_owned()));
        assert_eq!(
            join("ignored", "/absolute/./path"),
            Ok("/absolute/path".to_owned())
        );
    }

    #[test]
    fn decomposition_uses_the_normalized_path() {
        assert_eq!(parent("/a/b"), Ok(Some("/a".to_owned())));
        assert_eq!(parent("/a"), Ok(Some("/".to_owned())));
        assert_eq!(parent("a"), Ok(Some(".".to_owned())));
        assert_eq!(parent("/"), Ok(None));
        assert_eq!(parent(".."), Ok(None));

        assert_eq!(file_name("/a/b.txt"), Ok(Some("b.txt".to_owned())));
        assert_eq!(file_name("/a/.."), Ok(None));
        assert_eq!(extension("archive.tar.gz"), Ok(Some("gz".to_owned())));
        assert_eq!(extension(".hidden"), Ok(None));
        assert_eq!(extension("name."), Ok(Some(String::new())));
        assert_eq!(stem("archive.tar.gz"), Ok(Some("archive.tar".to_owned())));
        assert_eq!(stem(".hidden"), Ok(Some(".hidden".to_owned())));
        assert_eq!(stem("name."), Ok(Some("name".to_owned())));
    }

    #[test]
    fn invalid_and_oversized_inputs_are_distinct() {
        assert_eq!(normalize(""), Err(PATH_ERROR_INVALID));
        assert_eq!(normalize("a\0b"), Err(PATH_ERROR_INVALID));
        let too_long = "a".repeat(PATH_MAX_BYTES + 1);
        assert_eq!(normalize(&too_long), Err(PATH_ERROR_TOO_LONG));
        let child = "b".repeat(PATH_MAX_BYTES);
        assert_eq!(join("a", &child), Err(PATH_ERROR_TOO_LONG));
    }
}
