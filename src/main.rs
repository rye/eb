#![deny(clippy::all)]
#![warn(clippy::cargo, clippy::pedantic, clippy::cognitive_complexity)]

mod cli;

use cli::command::{CommandRunner, Outcome};
use eb::{
	backoff::{BackoffExt, Exponential},
	RetryPolicy,
};
use log::info;
use std::{
	num::NonZeroU32,
	process::{Command, ExitCode},
};

fn main() -> anyhow::Result<ExitCode> {
	#[cfg(feature = "simple_logger")]
	simple_logger::SimpleLogger::new().init().unwrap();

	let matches = cli::argv::app().get_matches();
	let command: Command = cli::argv::command(&matches).ok_or(Error::NoCommandGiven)?;
	let max = cli::argv::max(&matches)?;
	// `-x 0` succeeds without starting the command, as the README documents.
	if max == Some(0) {
		return Ok(ExitCode::SUCCESS);
	}
	let stop_on = cli::argv::stop_on(&matches);
	let mut runner = CommandRunner::new(command);
	// Without `-i`, the slot is the mean runtime of the failed attempts so far.
	let backoff = cli::argv::slot_time(&matches)
		.map_or_else(Exponential::adaptive, Exponential::new)
		.jitter(cli::argv::jitter(&matches));
	// With `--sync-slots`, the time spent in the failed attempt counts towards the wait after it.
	let backoff = backoff.between_starts_if(cli::argv::sync_slots(&matches));
	// Retry until the command succeeds, unless `-x` says otherwise.
	let mut policy = RetryPolicy::new().unlimited().backoff(backoff);
	if let Some(max) = max.and_then(NonZeroU32::new) {
		policy = policy.max_attempts(max);
	}
	let result = policy
		.retry_blocking(|| match runner.attempt() {
			Outcome::Complete(_) => Ok(()),
			outcome => Err(outcome),
		})
		// Signals are fatal; only ordinary non-zero exits are retried, and not those listed with `--stop-on`.
		.retry_while(|outcome| match outcome {
			Outcome::Retry(status) => !status.code().is_some_and(|code| stop_on.contains(&code)),
			_ => false,
		})
		// Only retryable outcomes reach this hook, so `outcome` is always an exit status.
		.before_wait(|outcome, _, delay| info!("Child failed ({outcome}); retrying after {delay:?}"))
		.run();
	match result.map_err(eb::RetryError::into_inner) {
		Ok(()) => Ok(ExitCode::SUCCESS),
		Err(Outcome::Retry(status)) => Ok(exit_code(
			status.code().expect("Outcome::Retry implies an exit code"),
		)),
		Err(_) => Err(Error::ChildProcessTerminatedWithSignal.into()),
	}
}

/// Converts a child's exit code into this process's exit code. Codes that do not fit in a `u8` (possible only on
/// Windows) become a generic failure.
fn exit_code(code: i32) -> ExitCode {
	u8::try_from(code).map_or(ExitCode::FAILURE, ExitCode::from)
}

#[derive(thiserror::Error, Debug, PartialEq, Eq)]
pub(crate) enum Error {
	#[error("no command given")]
	NoCommandGiven,
	#[error("child process terminated with signal")]
	ChildProcessTerminatedWithSignal,
	#[error("invalid max argument value: {0}")]
	InvalidMaxValue(String),
}
pub(crate) type Result<T> = std::result::Result<T, Error>;
