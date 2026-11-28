//! Retry fallible operations with exponential backoff.
//!
//! `eb` is both a command-line tool, which reruns a command until it succeeds, and the library that tool is built on,
//! which is documented here. The library retries any operation that returns a [`Result`], async or blocking, with any
//! error type. It works with Tokio out of the box, and with any other async runtime if you tell it how to wait.
//!
//! **Exponential backoff** means waiting longer after each failure. By default, `eb` waits a random time of up to 1
//! second after the first failure, up to 3 seconds after the second, up to 7 after the third, and so on. The growing
//! waits give a struggling service time to recover. The randomness, called **jitter**, keeps clients that failed at the
//! same moment from all retrying at the same moment, too.
//!
//! # Quick start
//!
//! Add `eb` without the command-line tool's dependencies. If you use Tokio, also enable the `tokio` feature, so that
//! `eb` can wait between attempts with Tokio's timer:
//!
//! ```toml
//! [dependencies]
//! eb = { version = "0.6", default-features = false, features = ["tokio"] }
//! ```
//!
//! Then retry your async operation. Here, `client.fetch(url)` stands for any async call that returns a `Result`, such
//! as an HTTP request or a database query:
//!
//! ```
//! use eb::{RetryError, RetryPolicy};
//! use core::{num::NonZero, time::Duration};
//!
//! # #[derive(Debug)] struct Error;
//! # struct Client;
//! # impl Client { async fn fetch(&self, _: &str) -> Result<String, Error> { Ok("body".into()) } }
//! # #[cfg(feature = "tokio")]
//! async fn fetch_with_retries(client: &Client, url: &str) -> Result<String, RetryError<Error>> {
//!     RetryPolicy::new()
//!         // Make at most five attempts in total, and stop retrying after a minute.
//!         .max_attempts(NonZero::new(5).unwrap())
//!         .max_elapsed(Duration::from_secs(60))
//!         // Note the `||`: `eb` calls this closure to get a new future for every attempt.
//!         .retry_async(|| client.fetch(url))
//!         .run()
//!         .await
//! }
//! # #[cfg(feature = "tokio")]
//! # tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap().block_on(async {
//! #     assert_eq!(fetch_with_retries(&Client, "https://example.com").await.unwrap(), "body");
//! # });
//! ```
//!
//! Awaiting `run` gives you the first successful result. If every allowed attempt fails, you get a [`RetryError`]
//! instead, holding the last attempt's error. As with any future, nothing happens until you `.await` it.
//!
//! [`max_attempts`](RetryPolicy::max_attempts) takes a [`NonZero`](core::num::NonZero) number rather than a plain one,
//! so that a policy that never tries at all cannot be written. `NonZero::new(5).unwrap()` makes one.
//!
//! Without Tokio, see [Waiting between attempts](#waiting-between-attempts). For blocking code, use
//! [`retry_blocking`](RetryPolicy::retry_blocking), and call `run` without `.await`:
//!
//! ```
//! use eb::RetryPolicy;
//! use core::{num::NonZero, time::Duration};
//! use std::io;
//!
//! # let mut failures = 2;
//! # let mut connect = || -> io::Result<&str> {
//! #     if failures > 0 { failures -= 1; Err(io::ErrorKind::ConnectionRefused.into()) } else { Ok("connection") }
//! # };
//! let policy = RetryPolicy::new()
//!     .max_attempts(NonZero::new(5).unwrap())
//!     .max_elapsed(Duration::from_secs(60));
//! # let policy = policy.constant_wait(Duration::ZERO);
//!
//! let connection = policy
//!     .retry_blocking(|| connect())
//!     // Only retry errors that might go away on their own.
//!     .retry_while(|error| error.kind() == io::ErrorKind::ConnectionRefused)
//!     // Report each failure before waiting.
//!     .before_wait(|error, _, delay| eprintln!("{error}; retrying in {delay:?}"))
//!     .run()?;
//! # assert_eq!(connection, "connection");
//! # Ok::<_, eb::RetryError<io::Error>>(())
//! ```
//!
//! # Retrying a future
//!
//! A Rust future runs only once. Awaiting it uses it up, and once it has produced an error, there is nothing left to
//! retry. So `eb` does not take a future. It takes a closure that _creates_ the future, and calls that closure once for
//! each attempt to get a fresh one. Such a closure is sometimes called a **future factory**.
//!
//! In practice, this means putting `||` in front of the call that creates the future:
//!
//! ```
//! # use eb::RetryPolicy;
//! # #[derive(Debug)] struct Error;
//! # struct Client;
//! # impl Client { async fn fetch(&self, _: &str) -> Result<String, Error> { Ok("body".into()) } }
//! # async fn f(client: &Client, url: &str) {
//! // Not this: `fetch` has already created its future, which can only run once.
//! let future = client.fetch(url);
//!
//! // This: a closure that `eb` can call again and again.
//! let result = RetryPolicy::new()
//!     .retry_async(|| client.fetch(url))
//! #   .sleep_with(|_| core::future::ready(()))
//!     .run()
//!     .await;
//! # let _ = (future, result);
//! # }
//! ```
//!
//! The closure can take a few common forms:
//!
//! - A closure that calls an async function or method: `|| client.fetch(url)`.
//!
//! - A closure that returns an `async` block, for an attempt with several steps:
//!   `|| async { client.connect().await?.query(sql).await }`.
//!
//! - The name of an `async fn` that takes no arguments, such as `load_config`.
//!
//! If the compiler rejects the closure with "async closure does not implement `FnMut` because it captures state from
//! its environment", it means that the attempt changes one of the closure's variables after an `.await`. See [Async
//! operations](retry#async-operations) for what that means and how to handle it.
//!
//! Some other things that may surprise you about async retries:
//!
//! - `eb` does not limit how long a single attempt can take. A request that never completes keeps the retry waiting
//!   forever, even with a time limit, because `eb` only checks the limit between attempts. Give each attempt its own
//!   timeout, as shown in [Time limits and timeouts](retry#time-limits-and-timeouts).
//!
//! - Dropping the future returned by `run` cancels the retry, for example when a timeout or `tokio::select!` stops
//!   waiting for it. The attempt or wait in progress is dropped, and nothing further runs.
//!
//! # How it fits together
//!
//! - A [`RetryPolicy`] describes _how_ to retry: a backoff strategy, a limit on the number of attempts, and an optional
//!   limit on the total time. It doesn't know what it will retry, so one policy can be reused for any number of
//!   operations, whatever their success and error types.
//!
//! - A **retry** is the object that does the retrying: one operation bound to a policy. It is a [`BlockingRetry`],
//!   [`AsyncRetry`] or [`AsyncBorrowingRetry`], depending on the kind of operation. You get one from the policy,
//!   optionally say which errors to retry ([`retry_while`](BlockingRetry::retry_while)) and what to do at each step
//!   (the [hooks](#hooks)). Then, you run it.
//!
//! - A [backoff strategy](backoff::Backoff) decides **how long to wait** after each failure, or that retrying should
//!   stop. The default, [`Exponential`](backoff::Exponential), picks a random wait from a window that roughly doubles
//!   in length after each failure.
//!
//! The first attempt starts immediately. After a failure, `eb` checks, in order, the error, the attempt limit, the
//! strategy and the time limit, and then either waits and tries again, or stops and returns the last error. It never
//! waits after the final attempt. The [`retry`] module documents every step precisely.
//!
//! [`RetryPolicy::new`] allows three attempts, with the exponential backoff described at the top of this page. Most
//! programs should consider adjusting at least one of these limits:
//!
//! - [`max_attempts`](RetryPolicy::max_attempts) sets the largest number of attempts, counting the first.
//!   [`unlimited`](RetryPolicy::unlimited) removes that limit.
//!
//! - [`max_elapsed`](RetryPolicy::max_elapsed) sets the longest time a run may keep retrying.
//!
//! # Choosing how to run
//!
//! Pick the method that matches the operation:
//!
//! | Operation | Create the retry with | Type | Run it with |
//! | --- | --- | --- | --- |
//! | Blocking closure that returns a `Result` | [`RetryPolicy::retry_blocking`] | [`BlockingRetry`] | `.run()` |
//! | Closure that returns a future, such as `\|\| fetch(url)` | [`RetryPolicy::retry_async`] | [`AsyncRetry`] | `.run().await` |
//! | `async` closure that changes its variables after an `.await` (rare) | [`RetryPolicy::retry_async_borrowing`] | [`AsyncBorrowingRetry`] | `.run().await` |
//!
//! All three have the same builder methods, listed in [Configuring a retry](retry#configuring-a-retry).
//!
//! The [`Retryable`] trait offers the first two starting from the operation instead, as in
//! `op.retry_blocking(&policy)`.
//!
//! # Waiting between attempts
//!
//! An async retry needs a way to wait between attempts without blocking the thread, and that depends on the async
//! runtime. With the `tokio` feature, `eb` uses Tokio's timer, so `run` needs nothing more. Without it, `eb` depends on
//! no async runtime, and you pass your runtime's sleep function to [`sleep_with`](AsyncRetry::sleep_with):
//!
//! ```
//! use eb::{RetryError, RetryPolicy};
//!
//! # #[derive(Debug)] struct Error;
//! # struct Client;
//! # impl Client { async fn fetch(&self, _: &str) -> Result<String, Error> { Ok("body".into()) } }
//! async fn fetch_with_retries(client: &Client, url: &str) -> Result<String, RetryError<Error>> {
//!     RetryPolicy::new()
//!         .retry_async(|| client.fetch(url))
//!         .sleep_with(tokio::time::sleep) // Not needed with the `tokio` feature.
//!         .run()
//!         .await
//! }
//! # let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
//! # assert_eq!(rt.block_on(fetch_with_retries(&Client, "https://example.com")).unwrap(), "body");
//! ```
//!
//! With neither, calling `run` is a compile error, and the message names both fixes. See [Waiting between
//! attempts](retry#waiting-between-attempts) in the `retry` module for timers whose futures return a value.
//!
//! # `Send` futures
//!
//! A future is `Send` when it can move to another thread while it waits. Multi-threaded runtimes rely on this:
//! [`tokio::spawn`](https://docs.rs/tokio/latest/tokio/task/fn.spawn.html) requires it, and so do many web frameworks
//! for their request handlers. When a future is not `Send`, the compiler reports that it "cannot be sent between
//! threads safely", or that an "implementation of `Send` is not general enough".
//!
//! The future returned by [`AsyncRetry::run`] is `Send` whenever everything it holds is: the closure and its futures,
//! the hooks, and the success and error types. [`AsyncBorrowingRetry::run`] is more limited. [Async
//! operations](retry#async-operations) covers both, with examples.
//!
//! # Errors
//!
//! When retrying stops, `run` returns a [`RetryError`]. It holds the last attempt's error, how many attempts ran, how
//! long they took, and the [`StopReason`]. Use [`RetryError::into_inner`] to get the operation's own error back:
//!
//! ```
//! use eb::{RetryPolicy, StopReason};
//! use core::time::Duration;
//!
//! let error = RetryPolicy::new()
//!     .constant_wait(Duration::from_millis(1))
//!     .retry_blocking(|| Err::<(), _>("unavailable"))
//!     .run()
//!     .unwrap_err();
//! assert_eq!(error.attempts, 3);
//! assert_eq!(error.reason, StopReason::MaxAttempts);
//! assert_eq!(error.into_inner(), "unavailable");
//! ```
//!
//! # Hooks
//!
//! A retry can call your code at each step of the retry loop, for example to log failures or record metrics. All four
//! hooks are optional:
//!
//! - [`before_attempt`](BlockingRetry::before_attempt) runs before every attempt, including the first.
//!
//! - [`after_attempt`](BlockingRetry::after_attempt) runs after every attempt, successful or not, with its result and
//!   what `eb` decided to do next. It is the place for logging, metrics, or collecting a history of attempts.
//!
//! - [`before_wait`](BlockingRetry::before_wait) runs before each wait, with the delay that follows.
//!
//! - [`before_retry`](BlockingRetry::before_retry) runs after each wait, just before the retry starts.
//!
//! Hooks are ordinary closures, not async ones, even in an async retry. Keep them quick, and don't block in them.
//!
//! # Choosing a backoff
//!
//! The default suits most uses. To change it, pass any [`Backoff`](backoff::Backoff) strategy to
//! [`RetryPolicy::backoff`]. The [`backoff`] module provides:
//!
//! - [`Exponential`](backoff::Exponential), the default. Its _slot_, one second by default, is the unit its waits are
//!   measured in: the wait after the `n`th failure is up to `2ⁿ − 1` slots, until `n` reaches 10. You can fix the slot,
//!   or make it [adaptive](backoff::Exponential::adaptive) so it follows how long the operation takes to fail. You can
//!   also choose [continuous or discrete jitter](backoff::Jitter), a largest exponent, and a largest delay. Its
//!   documentation gives the exact formula and compares it with Ethernet, AWS and gRPC backoff.
//!
//! - [`Duration`](core::time::Duration), for the same wait every time. [`RetryPolicy::constant_wait`] is a shorthand.
//!
//! - [`from_fn`](backoff::from_fn), for a strategy written as a closure.
//!
//! - [`between_starts`](backoff::BackoffExt::between_starts), which spaces out the _starts_ of attempts rather than the
//!   gaps between them.
//!
//! You can also implement [`Backoff`](backoff::Backoff) yourself.
//!
//! # Testing code that retries
//!
//! [`sleep_with(|_| {})`](BlockingRetry::sleep_with) skips the waits, so tests stay fast without changing the policy,
//! and [`seed`](BlockingRetry::seed) makes the random delays reproducible:
//!
//! ```
//! use eb::RetryPolicy;
//!
//! let mut calls = 0;
//! let mut delays = Vec::new();
//! let result = RetryPolicy::new()
//!     .retry_blocking(|| {
//!         calls += 1;
//!         if calls < 3 { Err("flaky") } else { Ok(calls) }
//!     })
//!     .sleep_with(|delay| delays.push(delay))
//!     .seed(1)
//!     .run();
//! assert_eq!(result.unwrap(), 3);
//! assert_eq!(delays.len(), 2);
//! ```
//!
//! In an async test, `.sleep_with(|_| core::future::ready(()))` does the same.
//!
//! # Cargo features
//!
//! | Feature | Default | Effect |
//! | --- | --- | --- |
//! | `cli` | yes | Builds the `eb` binary and its dependencies. Library users can turn it off with `default-features = false`. |
//! | `simple_logger` | no | Lets the `eb` binary print its log messages, such as each retry and its delay. Implies `cli`. |
//! | `tokio` | no | Makes async retries wait with Tokio's timer, so they need no [`sleep_with`](AsyncRetry::sleep_with). |
//!
//! With `default-features = false`, `eb` depends only on `rand` (and Tokio, if the `tokio` feature is on). It uses
//! `rand` internally for jitter and does not expose it, so your code does not need to use the same version of `rand`,
//! or use `rand` at all. Custom strategies get their randomness from [`Random`](backoff::Random) instead.
//!
//! # Minimum supported Rust version
//!
//! `eb` requires Rust 1.88 or newer.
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

// Compile the README's Rust examples as doctests so they stay correct. They assume the `tokio` feature, as the README
// tells library users to enable it.
#[doc = include_str!("../README.md")]
#[cfg(all(doctest, feature = "tokio"))]
pub struct ReadmeDoctests;
