pub const ABI_VERSION: &str = "0.1.0";

pub const ENTRYPOINT_SYMBOL: &str = "main";
pub const RUNTIME_CONSOLE_PRINT_I64_SYMBOL: &str = "scatto_rt_console_print_i64";
pub const RUNTIME_ARCHIVE_BASENAME: &str = "libscatto_runtime.a";

pub const BOOTSTRAP_RUNTIME_SYMBOLS: &[&str] = &[RUNTIME_CONSOLE_PRINT_I64_SYMBOL];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_symbols_are_ascii_and_unique() {
        let mut symbols = BOOTSTRAP_RUNTIME_SYMBOLS.to_vec();
        symbols.sort_unstable();
        symbols.dedup();

        assert_eq!(symbols.len(), BOOTSTRAP_RUNTIME_SYMBOLS.len());
        assert!(
            BOOTSTRAP_RUNTIME_SYMBOLS
                .iter()
                .all(|symbol| symbol.is_ascii() && !symbol.is_empty())
        );
        assert!(ENTRYPOINT_SYMBOL.is_ascii());
    }
}
