//! yap — Yet Another Postman: a small HTTP client in the terminal.
//!
//! The binary is the command-line front-end; the behaviour it drives lives in
//! the `yap` library (`src/lib.rs`), which the terminal UI uses too.

mod cli;

use clap::Parser;

fn main() -> std::process::ExitCode {
    let cli = cli::Cli::parse();
    match cli.run() {
        Ok(code) => code,
        Err(err) => {
            // one clean error with its cause chain, no backtrace noise
            eprintln!("error: {err}");
            for cause in err.chain().skip(1) {
                eprintln!("  caused by: {cause}");
            }
            std::process::ExitCode::FAILURE
        }
    }
}
