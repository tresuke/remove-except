mod cli;

use std::io::{self, Write};
use std::process::ExitCode;

const EXIT_RUNTIME_ERROR: u8 = 1;
const EXIT_INVALID_INPUT: u8 = 2;
const EXIT_NOT_EXECUTED: u8 = 3;

fn main() -> ExitCode {
    match cli::entry() {
        Ok(cli::Outcome::Completed) => ExitCode::SUCCESS,
        Ok(cli::Outcome::NotExecuted) => ExitCode::from(EXIT_NOT_EXECUTED),
        Err(cli::CliError::Clap(error)) => {
            let exit_code = error.exit_code();
            let error = cli::sanitize_clap_error(error);
            if let Err(print_error) = error.print() {
                let _ = writeln!(
                    io::stderr().lock(),
                    "Error: could not print command-line diagnostic: {print_error}"
                );
                return ExitCode::from(EXIT_RUNTIME_ERROR);
            }
            match u8::try_from(exit_code) {
                Ok(exit_code) => ExitCode::from(exit_code),
                Err(_) => {
                    eprintln!("Error: command-line parser returned invalid exit code {exit_code}");
                    ExitCode::from(EXIT_RUNTIME_ERROR)
                }
            }
        }
        Err(cli::CliError::Completion(error)) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Error: could not write completion script: {error}"
            );
            ExitCode::from(EXIT_RUNTIME_ERROR)
        }
        Err(cli::CliError::InvalidInput(error)) => report_error(&error, EXIT_INVALID_INPUT),
        Err(cli::CliError::Runtime(error)) => report_error(&error, EXIT_RUNTIME_ERROR),
    }
}

fn report_error(error: &anyhow::Error, exit_code: u8) -> ExitCode {
    let diagnostic = cli::format_anyhow_diagnostic(error);
    match writeln!(io::stderr().lock(), "Error: {diagnostic}") {
        Ok(()) => ExitCode::from(exit_code),
        Err(_) => ExitCode::from(EXIT_RUNTIME_ERROR),
    }
}
