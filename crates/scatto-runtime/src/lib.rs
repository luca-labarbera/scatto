use std::io::{self, Write};
use std::panic::{self, AssertUnwindSafe};

fn format_i64_line(value: i64) -> String {
    format!("{value}\n")
}

fn print_i64(value: i64) -> io::Result<()> {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    output.write_all(format_i64_line(value).as_bytes())
}

/// Writes one decimal integer and a newline using the bootstrap runtime ABI.
///
/// Panics never unwind into generated code. Console failures are fatal traps
/// until the staged fallible writer API exists.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_console_print_i64(value: i64) {
    let result = panic::catch_unwind(AssertUnwindSafe(|| print_i64(value)));
    match result {
        Ok(Ok(())) => {}
        Ok(Err(_)) | Err(_) => std::process::abort(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_line_has_decimal_text_and_one_newline() {
        assert_eq!(format_i64_line(0), "0\n");
        assert_eq!(format_i64_line(-42), "-42\n");
        assert_eq!(format_i64_line(i64::MIN), "-9223372036854775808\n");
        assert_eq!(format_i64_line(i64::MAX), "9223372036854775807\n");
    }
}
