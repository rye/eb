use eb::backoff::Jitter;
use std::ffi::OsString;
use std::process::Command;
use std::time::Duration;

pub(crate) fn app() -> clap::Command {
	use clap::{value_parser, Arg, Command};

	Command::new(env!("CARGO_PKG_NAME"))
		.about(env!("CARGO_PKG_DESCRIPTION"))
		.version(env!("CARGO_PKG_VERSION"))
		.author(env!("CARGO_PKG_AUTHORS"))
		.arg(
			Arg::new("max")
				.short('x')
				.num_args(1)
				.allow_negative_numbers(true)
				.help("limits the number of times command is executed"),
		)
		.arg(
			Arg::new("slot-time")
				.short('i')
				.long("slot-time")
				.value_name("duration")
				.value_parser(parse_duration)
				.help("uses a fixed slot, such as 500ms, 1.5s or 1m, instead of a measured one"),
		)
		.arg(
			Arg::new("sync-slots")
				.long("sync-slots")
				.action(clap::ArgAction::SetTrue)
				.help("measures each wait from the start of the failed attempt, not its end"),
		)
		.arg(
			Arg::new("discrete")
				.long("discrete")
				.action(clap::ArgAction::SetTrue)
				.help(
					"waits a whole number of slots, as Ethernet does, instead of any fraction of the window",
				),
		)
		.arg(
			Arg::new("stop-on")
				.long("stop-on")
				.value_name("code")
				.value_delimiter(',')
				.action(clap::ArgAction::Append)
				.value_parser(value_parser!(i32).range(0..))
				.help("stops retrying on this exit status (repeatable or comma-separated)"),
		)
		.arg(
			// Once the program is seen, every remaining token belongs to it.
			Arg::new("command")
				.num_args(1..)
				.trailing_var_arg(true)
				.allow_hyphen_values(true)
				.value_parser(value_parser!(OsString)),
		)
}

pub(crate) fn command(arg_matches: &clap::ArgMatches) -> Option<Command> {
	let mut argv = arg_matches.get_many::<OsString>("command")?;
	let mut command = Command::new(argv.next()?);
	command.args(argv);
	Some(command)
}

/// The fixed slot given with `-i`, if any. Without one, the slot is measured from the command's runtimes.
pub(crate) fn slot_time(arg_matches: &clap::ArgMatches) -> Option<Duration> {
	arg_matches.get_one::<Duration>("slot-time").copied()
}

/// Whether `--sync-slots` was given: subtract each failed attempt's runtime from the wait that follows it.
pub(crate) fn sync_slots(arg_matches: &clap::ArgMatches) -> bool {
	arg_matches.get_flag("sync-slots")
}

/// The jitter to use: [`Jitter::Discrete`] with `--discrete`, otherwise the library's default, [`Jitter::Continuous`].
pub(crate) fn jitter(arg_matches: &clap::ArgMatches) -> Jitter {
	if arg_matches.get_flag("discrete") {
		Jitter::Discrete
	} else {
		Jitter::Continuous
	}
}

/// The exit statuses given with `--stop-on`, in the order given. A command that exits with one of them is not retried.
pub(crate) fn stop_on(arg_matches: &clap::ArgMatches) -> Vec<i32> {
	arg_matches
		.get_many::<i32>("stop-on")
		.into_iter()
		.flatten()
		.copied()
		.collect()
}

/// Parses a duration such as `500ms`, `1.5s` or `1m`. A bare number is seconds.
///
/// The units are `ns`, `us`, `ms`, `s`, `m` and `h`. The number may have up to nine decimal places, but must come to a
/// whole number of nanoseconds and fit in a [`Duration`]. The arithmetic is done in integers, so `0.1s` is exactly 100
/// milliseconds rather than the nearest `f64`, and values too large for a `Duration` are rejected instead of rounded.
fn parse_duration(input: &str) -> Result<Duration, String> {
	let invalid = || {
		"expected a nonnegative duration, such as 500ms, 1.5s or 1m; a bare number is seconds"
			.to_owned()
	};
	let split = input
		.find(|c: char| !c.is_ascii_digit() && c != '.')
		.unwrap_or(input.len());
	let (number, unit) = input.split_at(split);
	let nanos: u128 = match unit {
		"ns" => 1,
		"us" => 1_000,
		"ms" => 1_000_000,
		"" | "s" => 1_000_000_000,
		"m" => 60_000_000_000,
		"h" => 3_600_000_000_000,
		_ => return Err(invalid()),
	};
	let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
	if whole.is_empty() || fraction.len() > 9 || (number.contains('.') && fraction.is_empty()) {
		return Err(invalid());
	}
	let scale = 10_u128.pow(u32::try_from(fraction.len()).map_err(|_| invalid())?);
	let whole = whole.parse::<u128>().map_err(|_| invalid())?;
	let fraction = if fraction.is_empty() {
		0
	} else {
		fraction.parse::<u128>().map_err(|_| invalid())?
	};
	let value = whole
		.checked_mul(scale)
		.and_then(|v| v.checked_add(fraction))
		.and_then(|v| v.checked_mul(nanos))
		.ok_or_else(invalid)?;
	if value % scale != 0 {
		return Err(invalid());
	}
	let value = value / scale;
	Ok(Duration::new(
		u64::try_from(value / 1_000_000_000).map_err(|_| invalid())?,
		u32::try_from(value % 1_000_000_000).map_err(|_| invalid())?,
	))
}

pub(crate) fn max(arg_matches: &clap::ArgMatches) -> crate::Result<Option<u32>> {
	match arg_matches.get_one::<String>("max") {
		None => Ok(None),
		Some(arg) => match arg.parse() {
			Ok(max) => Ok(Some(max)),
			Err(e) => Err(crate::Error::InvalidMaxValue(e.to_string())),
		},
	}
}

#[cfg(test)]
fn t_matches_from(argv: &[&str]) -> clap::ArgMatches {
	let app = app();
	app.get_matches_from(argv)
}

#[cfg(test)]
mod max {
	use super::{max, t_matches_from};

	#[test]
	fn not_specified() {
		let argv = ["eb", "cmd"];
		let matches = t_matches_from(&argv);
		let max = max(&matches);

		assert_eq!(max, Ok(None));
	}

	#[test]
	fn short_valid() {
		let argv = ["eb", "-x", "10", "cmd"];
		let matches = t_matches_from(&argv);
		let max = max(&matches);

		assert_eq!(max, Ok(Some(10_u32)));
	}

	#[test]
	fn short_invalid() {
		let argv = ["eb", "-x", "notanumber", "cmd"];
		let matches = t_matches_from(&argv);
		let max = max(&matches);

		assert_eq!(
			max,
			Err(crate::Error::InvalidMaxValue(
				"invalid digit found in string".to_string()
			))
		);
	}
}

#[cfg(test)]
mod durations {
	use super::parse_duration;
	use std::time::Duration;

	#[test]
	fn valid() {
		for (input, expected) in [
			("500ms", Duration::from_millis(500)),
			("2s", Duration::from_secs(2)),
			("1.5s", Duration::from_millis(1500)),
			("0.1s", Duration::from_millis(100)),
			("1m", Duration::from_secs(60)),
			("1h", Duration::from_secs(3600)),
			("2", Duration::from_secs(2)),
			("250us", Duration::from_micros(250)),
			("7ns", Duration::from_nanos(7)),
			("0s", Duration::ZERO),
		] {
			assert_eq!(parse_duration(input), Ok(expected), "{input}");
		}
	}

	#[test]
	fn invalid() {
		for input in [
			"",
			"s",
			"-1s",
			"NaN",
			"inf",
			"1.2.3s",
			"1fortnight",
			"1 s",
			"1.s",
			".5s",
			"0.1ns",
			"1.0000000001s",
			"18446744073709551616s",
		] {
			assert!(parse_duration(input).is_err(), "{input}");
		}
	}
}

#[cfg(test)]
mod slot_time {
	use super::{slot_time, t_matches_from};
	use std::time::Duration;

	#[test]
	fn not_specified() {
		assert_eq!(slot_time(&t_matches_from(&["eb", "cmd"])), None);
	}

	#[test]
	fn short_and_long() {
		for flag in ["-i", "--slot-time"] {
			let matches = t_matches_from(&["eb", flag, "250ms", "cmd"]);
			assert_eq!(slot_time(&matches), Some(Duration::from_millis(250)));
		}
	}

	#[test]
	fn after_the_command_belongs_to_the_command() {
		let matches = t_matches_from(&["eb", "cmd", "-i", "5"]);
		assert_eq!(slot_time(&matches), None);
		let command = super::command(&matches).unwrap();
		assert_eq!(command.get_args().collect::<Vec<_>>(), ["-i", "5"]);
	}
}

#[cfg(test)]
mod sync_slots {
	use super::{sync_slots, t_matches_from};

	#[test]
	fn off_by_default() {
		assert!(!sync_slots(&t_matches_from(&["eb", "cmd"])));
	}

	#[test]
	fn on_before_the_command_only() {
		assert!(sync_slots(&t_matches_from(&["eb", "--sync-slots", "cmd"])));
		assert!(!sync_slots(&t_matches_from(&["eb", "cmd", "--sync-slots"])));
	}
}

#[cfg(test)]
mod jitter {
	use super::{jitter, t_matches_from};
	use eb::backoff::Jitter;

	#[test]
	fn continuous_by_default() {
		assert_eq!(jitter(&t_matches_from(&["eb", "cmd"])), Jitter::Continuous);
	}

	#[test]
	fn discrete_before_the_command_only() {
		assert_eq!(
			jitter(&t_matches_from(&["eb", "--discrete", "cmd"])),
			Jitter::Discrete
		);
		assert_eq!(
			jitter(&t_matches_from(&["eb", "cmd", "--discrete"])),
			Jitter::Continuous
		);
	}
}

#[cfg(test)]
mod stop_on {
	use super::{app, stop_on, t_matches_from};

	#[test]
	fn none_by_default() {
		assert_eq!(stop_on(&t_matches_from(&["eb", "cmd"])), Vec::<i32>::new());
	}

	#[test]
	fn repeated_and_comma_separated() {
		let matches = t_matches_from(&["eb", "--stop-on", "2,7", "--stop-on", "126", "cmd"]);
		assert_eq!(stop_on(&matches), [2, 7, 126]);
	}

	#[test]
	fn after_the_command_belongs_to_the_command() {
		let matches = t_matches_from(&["eb", "cmd", "--stop-on", "7"]);
		assert_eq!(stop_on(&matches), Vec::<i32>::new());
	}

	#[test]
	fn invalid_codes_are_usage_errors() {
		for code in ["-1", "text", "2147483648", "1,,7", ""] {
			let error = app()
				.try_get_matches_from(["eb", "--stop-on", code, "cmd"])
				.unwrap_err();
			assert_eq!(
				error.kind(),
				clap::error::ErrorKind::ValueValidation,
				"{code}"
			);
		}
	}
}

#[cfg(test)]
mod command {
	use super::{command, t_matches_from};

	#[test]
	fn not_specified() {
		let argv = ["eb"];
		let matches = t_matches_from(&argv);
		let command = command(&matches);

		assert!(command.is_none());
	}

	#[test]
	fn no_other_args_some() {
		let argv = ["eb", "cmd"];
		let matches = t_matches_from(&argv);
		let command = command(&matches);

		assert!(command.is_some());

		let command = command.unwrap();
		assert_eq!(command.get_program(), "cmd");

		let mut child_args = command.get_args();
		assert_eq!(child_args.next(), None);
	}

	#[test]
	fn some_max_pre() {
		let argv = ["eb", "-x", "10", "cmd"];
		let matches = t_matches_from(&argv);
		let command = command(&matches);
		let max = super::max(&matches);

		assert_eq!(max, Ok(Some(10_u32)));
		assert!(command.is_some());

		let command = command.unwrap();
		assert_eq!(command.get_program(), "cmd");

		let mut child_args = command.get_args();
		assert_eq!(child_args.next(), None);
	}

	#[test]
	fn some_max_post_none() {
		let argv = ["eb", "cmd", "-x", "10"];
		let matches = t_matches_from(&argv);
		let command = command(&matches);
		let max = super::max(&matches);

		assert_eq!(max, Ok(None));
		assert!(command.is_some());

		let command = command.unwrap();
		assert_eq!(command.get_program(), "cmd");

		let mut child_args = command.get_args();
		assert_eq!(child_args.next(), Some("-x".as_ref()));
		assert_eq!(child_args.next(), Some("10".as_ref()));
		assert_eq!(child_args.next(), None);
	}
}

#[cfg(test)]
mod trailing_args {
	use super::{app, command, max, t_matches_from};

	#[test]
	fn child_help_and_version_are_passed_through() {
		for flag in ["--help", "-h", "--version"] {
			let matches = t_matches_from(&["eb", "cmd", flag]);
			let command = command(&matches).unwrap();
			assert_eq!(command.get_program(), "cmd");
			assert_eq!(command.get_args().collect::<Vec<_>>(), [flag]);
		}
	}

	#[test]
	fn separator_before_command_is_consumed() {
		let matches = t_matches_from(&["eb", "--", "cmd", "--flag"]);
		let command = command(&matches).unwrap();
		assert_eq!(command.get_program(), "cmd");
		assert_eq!(command.get_args().collect::<Vec<_>>(), ["--flag"]);
	}

	#[test]
	fn hyphenated_program_after_separator() {
		let matches = t_matches_from(&["eb", "-x", "3", "--", "-weird-program-name"]);
		assert_eq!(max(&matches), Ok(Some(3)));
		let command = command(&matches).unwrap();
		assert_eq!(command.get_program(), "-weird-program-name");
		assert_eq!(command.get_args().count(), 0);
	}

	#[test]
	fn separator_after_command_is_preserved() {
		let matches = t_matches_from(&["eb", "cmd", "--", "--flag"]);
		let command = command(&matches).unwrap();
		assert_eq!(command.get_args().collect::<Vec<_>>(), ["--", "--flag"]);
	}

	#[cfg(unix)]
	#[test]
	fn non_utf8_program_and_arguments_are_preserved() {
		use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

		let program = OsStr::from_bytes(b"cmd\xff");
		let argument = OsStr::from_bytes(b"arg\xfe");
		let matches = app()
			.try_get_matches_from([OsStr::new("eb"), program, argument])
			.unwrap();
		let command = command(&matches).unwrap();
		assert_eq!(command.get_program(), program);
		assert_eq!(command.get_args().collect::<Vec<_>>(), [argument]);
	}

	#[test]
	fn wrapper_help_is_available() {
		let error = app().try_get_matches_from(["eb", "--help"]).unwrap_err();
		assert_eq!(error.kind(), clap::error::ErrorKind::DisplayHelp);
		let help = error.to_string();
		assert!(help.contains("Usage:"));
		assert!(help.contains("-x <max>"));
		assert!(help.contains("[command]..."));
	}

	#[test]
	fn missing_max_value_has_context() {
		let error = app().try_get_matches_from(["eb", "-x"]).unwrap_err();
		let message = error.to_string();
		assert!(message.contains("-x <max>"));
		assert!(message.contains("none was supplied"));
		assert!(message.contains("--help"));
	}
}
