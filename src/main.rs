use std::process::ExitCode;

use ampline::cli::{self, Parsed};

fn main() -> ExitCode {
    match cli::parse(std::env::args_os().skip(1)) {
        Ok(Parsed::Help) => {
            println!("{}", cli::USAGE);
            ExitCode::SUCCESS
        }
        Ok(Parsed::Version) => {
            println!("ampline {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Ok(Parsed::Run(_args)) => {
            eprintln!("ampline: the player interface is not built yet");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("ampline: {error}");
            eprintln!("Try 'ampline --help'.");
            ExitCode::from(2)
        }
    }
}
