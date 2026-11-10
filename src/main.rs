//! yap — Yet Another Postman: a small HTTP client in the terminal.

mod cli;
mod engine;
mod history;
mod model;
mod output;
mod store;
mod template;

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
