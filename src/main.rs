#![deny(clippy::all)]
#![warn(clippy::cargo, clippy::pedantic, clippy::cognitive_complexity)]

mod cli;

use cli::command::{CommandRunner, Outcome};
use eb::backoff::{Attempt, Backoff, Exponential, Random};

use log::{debug, error, info, trace};

use core::time::Duration;
use std::{
	process::{Command, ExitCode},
	thread::sleep,
	time::Instant,
};

fn main() -> anyhow::Result<ExitCode> {
	#[cfg(feature = "simple_logger")]
	simple_logger::SimpleLogger::new().init().unwrap();

	let matches = cli::argv::app().get_matches();

	let command: Command = cli::argv::command(&matches).ok_or(Error::NoCommandGiven)?;
	let mut runner = CommandRunner::new(command);

	let mut iterations: u32 = 0;
	let mut last_code = ExitCode::SUCCESS;
	// The slot is the mean runtime of the failed attempts so far.
	let mut backoff = Exponential::adaptive();
	let mut random = Random::new();

	let max: Option<u32> = cli::argv::max(&matches)?;

	trace!("Beginning iteration...");
	let first_start = Instant::now();

	loop {
		if max.is_some_and(|max| iterations >= max) {
			break Ok(last_code);
		}
		trace!("Starting iteration {iterations}");

		let start: Instant = Instant::now();
		let outcome: Outcome = runner.attempt();
		let elapsed: Duration = start.elapsed();

		iterations += 1;

		match outcome {
			Outcome::Complete(_) => {
				info!("Child exited with status 0; finished.");
				break Ok(ExitCode::SUCCESS);
			}
			Outcome::Retry(status) => {
				let code = status
					.code()
					.expect("a Retry outcome always carries a status code");
				info!("Child exited with status {code}");
				last_code = exit_code(code);
			}
			Outcome::Fatal => {
				error!("Child terminated by signal");
				break Err(Error::ChildProcessTerminatedWithSignal.into());
			}
		}

		let failed = Attempt::new(iterations, elapsed, first_start.elapsed());
		let delay: Duration = backoff
			.next_delay(&failed, &mut random)
			.expect("exponential backoff never stops retrying");

		debug!("Sleeping for {}s", delay.as_secs_f64());

		sleep(delay);
	}
}

/// Converts a child's exit code into this process's exit code. Codes that do
/// not fit in a `u8` (possible only on Windows) become a generic failure.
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
