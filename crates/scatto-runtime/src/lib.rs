use std::io::{self, Write};
use std::panic::{self, AssertUnwindSafe};
use std::process;

// These values are mirrored in `scatto-abi`; native trap fixtures verify the
// stable symbol and code contract end to end.
const TRAP_EXIT_CODE: i32 = 70;
const TRAP_INTEGER_OVERFLOW: u32 = 1;
const TRAP_DIVIDE_BY_ZERO: u32 = 2;
const TRAP_MIN_DIV_NEG_ONE: u32 = 3;
const TEST_FAILURE_EXIT_CODE: i32 = 1;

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

fn assert_eq_i64(expected: i64, actual: i64) {
    if expected != actual {
        let message =
            format!("scatto test assertion failed: expected {expected}, found {actual}\n");
        let _ = io::stderr().write_all(message.as_bytes());
        process::exit(TEST_FAILURE_EXIT_CODE);
    }
}

fn assert_bool(value: bool) {
    if !value {
        let _ = io::stderr().write_all(b"scatto test assertion failed: condition is false\n");
        process::exit(TEST_FAILURE_EXIT_CODE);
    }
}

/// Fails the current isolated test process when two integers differ.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_test_assert_eq_i64(expected: i64, actual: i64) {
    let result = panic::catch_unwind(AssertUnwindSafe(|| assert_eq_i64(expected, actual)));
    if result.is_err() {
        std::process::abort();
    }
}

/// Fails the current isolated test process when a boolean condition is false.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_test_assert_bool(value: u8) {
    let result = panic::catch_unwind(AssertUnwindSafe(|| assert_bool(value != 0)));
    if result.is_err() {
        std::process::abort();
    }
}

fn trap_message(code: u32) -> &'static str {
    match code {
        TRAP_INTEGER_OVERFLOW | TRAP_MIN_DIV_NEG_ONE => "scatto trap: integer overflow\n",
        TRAP_DIVIDE_BY_ZERO => "scatto trap: integer division by zero\n",
        _ => "scatto trap: internal runtime failure\n",
    }
}

fn trap(code: u32) -> ! {
    let message = trap_message(code);
    let _ = io::stderr().write_all(message.as_bytes());
    process::exit(TRAP_EXIT_CODE);
}

/// Terminates the process with the stable M1 trap code contract.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_trap(code: u32) -> ! {
    trap(code)
}

/// Checked signed integer addition for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_add(left: i64, right: i64) -> i64 {
    left.checked_add(right)
        .unwrap_or_else(|| trap(TRAP_INTEGER_OVERFLOW))
}

/// Checked signed integer subtraction for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_sub(left: i64, right: i64) -> i64 {
    left.checked_sub(right)
        .unwrap_or_else(|| trap(TRAP_INTEGER_OVERFLOW))
}

/// Checked signed integer multiplication for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_mul(left: i64, right: i64) -> i64 {
    left.checked_mul(right)
        .unwrap_or_else(|| trap(TRAP_INTEGER_OVERFLOW))
}

/// Checked signed integer division for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_div(left: i64, right: i64) -> i64 {
    if right == 0 {
        trap(TRAP_DIVIDE_BY_ZERO);
    }
    if left == i64::MIN && right == -1 {
        trap(TRAP_MIN_DIV_NEG_ONE);
    }
    left / right
}

/// Checked signed integer remainder for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_rem(left: i64, right: i64) -> i64 {
    if right == 0 {
        trap(TRAP_DIVIDE_BY_ZERO);
    }
    if left == i64::MIN && right == -1 {
        trap(TRAP_MIN_DIV_NEG_ONE);
    }
    left % right
}

/// Checked signed integer negation for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_neg(value: i64) -> i64 {
    value
        .checked_neg()
        .unwrap_or_else(|| trap(TRAP_INTEGER_OVERFLOW))
}

/// Copies one complete aggregate value between non-overlapping stack objects.
///
/// # Safety
///
/// `destination` must be writable for `length` bytes, `source` must be readable
/// for the same length, and the two ranges must not overlap. Generated code
/// upholds this with distinct frame slots and caller-provided result storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_copy_bytes(
    destination: *mut u8,
    source: *const u8,
    length: usize,
) {
    if length == 0 {
        return;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(source, destination, length);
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

    #[test]
    fn checked_helpers_return_valid_values() {
        assert_eq!(scatto_rt_int_add(20, 22), 42);
        assert_eq!(scatto_rt_int_sub(20, 22), -2);
        assert_eq!(scatto_rt_int_mul(-6, 7), -42);
        assert_eq!(scatto_rt_int_div(-7, 2), -3);
        assert_eq!(scatto_rt_int_rem(-7, 2), -1);
        assert_eq!(scatto_rt_int_neg(41), -41);
        assert_eq!(scatto_rt_int_add(i64::MAX - 1, 1), i64::MAX);
        assert_eq!(scatto_rt_int_sub(i64::MIN + 1, 1), i64::MIN);
    }

    #[test]
    fn passing_test_assertions_return_normally() {
        scatto_rt_test_assert_eq_i64(42, 42);
        scatto_rt_test_assert_bool(1);
    }

    #[test]
    fn aggregate_copy_preserves_all_bytes() {
        let source = [0_u8, 1, 2, 3, 4, 5, 6, 7];
        let mut destination = [0xff_u8; 8];
        unsafe {
            scatto_rt_copy_bytes(destination.as_mut_ptr(), source.as_ptr(), source.len());
        }
        assert_eq!(destination, source);
    }

    #[test]
    fn trap_codes_have_stable_bounded_messages() {
        assert_eq!(
            trap_message(TRAP_INTEGER_OVERFLOW),
            "scatto trap: integer overflow\n"
        );
        assert_eq!(
            trap_message(TRAP_DIVIDE_BY_ZERO),
            "scatto trap: integer division by zero\n"
        );
        assert_eq!(
            trap_message(TRAP_MIN_DIV_NEG_ONE),
            "scatto trap: integer overflow\n"
        );
        assert_eq!(
            trap_message(u32::MAX),
            "scatto trap: internal runtime failure\n"
        );
    }
}
