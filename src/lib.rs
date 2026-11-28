//! Exponential backoff strategies, and the library behind the `eb` command-line tool.
#![deny(clippy::all)]
#![warn(clippy::cargo, clippy::pedantic, clippy::cognitive_complexity)]
#![warn(missing_docs)]

pub mod backoff;
