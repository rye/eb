//! Retry fallible operations with exponential backoff.
//!
//! This is the library behind the `eb` command-line tool. A [`RetryPolicy`] retries blocking and async operations,
//! waiting between attempts as one of the [`backoff`] strategies decides.
#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(clippy::all)]
#![warn(clippy::cargo, clippy::pedantic, clippy::cognitive_complexity)]
#![warn(missing_docs)]

pub mod backoff;
pub mod retry;
pub use retry::{
	AsyncBorrowingRetry, AsyncRetry, BlockingRetry, Decision, RetryError, RetryPolicy, Retryable,
	StopReason,
};
