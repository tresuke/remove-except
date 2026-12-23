//! Coordinates CLI startup and returns typed outcomes and errors to the process entry.

mod args;
mod completion;
mod confirmation;
mod datetime;
mod deletion;
mod display;
mod error;
mod help;
mod input;
mod json;
mod pager;
mod paths;
mod plan_verify;
mod run;
mod safety;
mod selection;

use std::io;

use clap::CommandFactory;
use remove_except::ValidationError;

use self::error::InputError;
pub(crate) use self::run::Outcome;

pub(crate) fn sanitize_clap_error(error: clap::Error) -> clap::Error {
    error::sanitize_clap_error(error)
}

pub(crate) fn format_anyhow_diagnostic(error: &anyhow::Error) -> String {
    error::format_anyhow_diagnostic(error)
}

#[derive(Debug)]
pub(crate) enum CliError {
    Clap(clap::Error),
    Completion(io::Error),
    InvalidInput(anyhow::Error),
    Runtime(anyhow::Error),
}

pub(crate) fn entry() -> Result<Outcome, CliError> {
    let args = args::parse().map_err(CliError::Clap)?;
    if let Some(shell) = args.generate_completion {
        completion::write_script(shell, args::Args::command(), &mut io::stdout().lock())
            .map_err(CliError::Completion)?;
        return Ok(Outcome::Completed);
    }
    args::validate_option_combinations(&args).map_err(CliError::Clap)?;

    run::run(args).map_err(classify_run_error)
}

fn classify_run_error(error: anyhow::Error) -> CliError {
    if error.downcast_ref::<ValidationError>().is_some()
        || error.downcast_ref::<InputError>().is_some()
    {
        CliError::InvalidInput(error)
    } else {
        CliError::Runtime(error)
    }
}
