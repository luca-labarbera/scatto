use std::io;
use std::process::ExitCode;

use scatto_cli::{EXIT_INTERNAL, run};

fn main() -> ExitCode {
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();

    match run(std::env::args_os(), &mut stdout, &mut stderr) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            use std::io::Write;

            let _ = writeln!(stderr, "scatto: output error: {error}");
            ExitCode::from(EXIT_INTERNAL)
        }
    }
}
