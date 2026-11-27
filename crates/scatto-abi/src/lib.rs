pub const ABI_VERSION: &str = "0.2.0";

pub const ENTRYPOINT_SYMBOL: &str = "main";
pub const RUNTIME_CONSOLE_PRINT_I64_SYMBOL: &str = "scatto_rt_console_print_i64";
pub const RUNTIME_TEST_ASSERT_EQ_I64_SYMBOL: &str = "scatto_rt_test_assert_eq_i64";
pub const RUNTIME_TEST_ASSERT_BOOL_SYMBOL: &str = "scatto_rt_test_assert_bool";
pub const RUNTIME_TRAP_SYMBOL: &str = "scatto_rt_trap";
pub const RUNTIME_INT_ADD_SYMBOL: &str = "scatto_rt_int_add";
pub const RUNTIME_INT_SUB_SYMBOL: &str = "scatto_rt_int_sub";
pub const RUNTIME_INT_MUL_SYMBOL: &str = "scatto_rt_int_mul";
pub const RUNTIME_INT_DIV_SYMBOL: &str = "scatto_rt_int_div";
pub const RUNTIME_INT_REM_SYMBOL: &str = "scatto_rt_int_rem";
pub const RUNTIME_INT_NEG_SYMBOL: &str = "scatto_rt_int_neg";
pub const RUNTIME_COPY_BYTES_SYMBOL: &str = "scatto_rt_copy_bytes";
pub const RUNTIME_ARCHIVE_BASENAME: &str = "libscatto_runtime.a";

pub const TRAP_EXIT_CODE: i32 = 70;
pub const TRAP_INTEGER_OVERFLOW: u32 = 1;
pub const TRAP_DIVIDE_BY_ZERO: u32 = 2;
pub const TRAP_MIN_DIV_NEG_ONE: u32 = 3;
pub const TEST_FAILURE_EXIT_CODE: i32 = 1;

pub const BOOTSTRAP_RUNTIME_SYMBOLS: &[&str] = &[RUNTIME_CONSOLE_PRINT_I64_SYMBOL];
pub const M1_RUNTIME_SYMBOLS: &[&str] = &[
    RUNTIME_CONSOLE_PRINT_I64_SYMBOL,
    RUNTIME_TEST_ASSERT_EQ_I64_SYMBOL,
    RUNTIME_TEST_ASSERT_BOOL_SYMBOL,
    RUNTIME_TRAP_SYMBOL,
    RUNTIME_INT_ADD_SYMBOL,
    RUNTIME_INT_SUB_SYMBOL,
    RUNTIME_INT_MUL_SYMBOL,
    RUNTIME_INT_DIV_SYMBOL,
    RUNTIME_INT_REM_SYMBOL,
    RUNTIME_INT_NEG_SYMBOL,
];
pub const M2_RUNTIME_SYMBOLS: &[&str] = &[
    RUNTIME_CONSOLE_PRINT_I64_SYMBOL,
    RUNTIME_TEST_ASSERT_EQ_I64_SYMBOL,
    RUNTIME_TEST_ASSERT_BOOL_SYMBOL,
    RUNTIME_TRAP_SYMBOL,
    RUNTIME_INT_ADD_SYMBOL,
    RUNTIME_INT_SUB_SYMBOL,
    RUNTIME_INT_MUL_SYMBOL,
    RUNTIME_INT_DIV_SYMBOL,
    RUNTIME_INT_REM_SYMBOL,
    RUNTIME_INT_NEG_SYMBOL,
    RUNTIME_COPY_BYTES_SYMBOL,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_symbols_are_ascii_and_unique() {
        let mut symbols = M2_RUNTIME_SYMBOLS.to_vec();
        symbols.sort_unstable();
        symbols.dedup();

        assert_eq!(symbols.len(), M2_RUNTIME_SYMBOLS.len());
        assert!(
            M2_RUNTIME_SYMBOLS
                .iter()
                .all(|symbol| symbol.is_ascii() && !symbol.is_empty())
        );
        assert!(ENTRYPOINT_SYMBOL.is_ascii());
        assert!(M2_RUNTIME_SYMBOLS.contains(&RUNTIME_COPY_BYTES_SYMBOL));
        assert_eq!(TRAP_EXIT_CODE, 70);
    }
}
