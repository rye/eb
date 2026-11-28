//! Retry policies, retries and their results.
//!
//! The [crate documentation](crate) introduces the pieces; this module states exactly how they behave. The types you
//! use directly are also re-exported at the crate root. The other types here, [`Hooks`], [`DefaultSleep`],
//! [`BlockingSleep`] and [`AsyncSleep`], appear in the retry types and their methods' bounds, but you rarely need to
//! name them.
//!
//! # Retries
//!
//! A [`RetryPolicy`] creates a _retry_: the object that does the retrying, made of one operation bound to the policy,
//! ready to be configured and run. Its type depends on the kind of operation:
//!
//! | Operation | Create with | Type | Run with |
//! | --- | --- | --- | --- |
//! | Blocking closure that returns a `Result` | [`RetryPolicy::retry_blocking`] | [`BlockingRetry`] | `.run()` |
//! | Closure that returns a new future each call, such as `\|\| fetch(url)` | [`RetryPolicy::retry_async`] | [`AsyncRetry`] | `.run().await` |
//! | `async` closure that changes its variables after an `.await` | [`RetryPolicy::retry_async_borrowing`] | [`AsyncBorrowingRetry`] | `.run().await` |
//!
//! Each `run` takes the retry by value and returns `Result<T, RetryError<E>>`, so a retry can only run once. To retry
//! the same operation again later, create another retry from the policy. In these docs, a _run_ is one call to `run`:
//! the first attempt, any retries, and the waits between them.
//!
//! The word _retry_ also keeps its everyday meaning, an attempt after the first, as in the
//! [`before_retry`](BlockingRetry::before_retry) hook.
//!
//! ## Configuring a retry
//!
//! All three types have the same builder methods. Each returns the retry with one setting changed, and calling one
//! again replaces the earlier setting.
//!
//! | Method | Sets | Default |
//! | --- | --- | --- |
//! | [`retry_while`](BlockingRetry::retry_while) | which errors to retry | every error |
//! | [`before_attempt`](BlockingRetry::before_attempt), [`after_attempt`](BlockingRetry::after_attempt), [`before_wait`](BlockingRetry::before_wait), [`before_retry`](BlockingRetry::before_retry) | hooks | none |
//! | [`sleep_with`](BlockingRetry::sleep_with) | how to wait | `std::thread::sleep`, or Tokio's timer with the `tokio` feature |
//! | [`seed`](BlockingRetry::seed) | the seed for jitter | seeded from the operating system |
//!
//! ## Type parameters
//!
//! You rarely need to write a retry's type out, and usually cannot, because `F` is a closure. The parameters are the
//! same for all three types:
//!
//! - `B`: the backoff strategy, from the policy.
//!
//! - `F`: the operation.
//!
//! - `T` and `E`: the operation's success and error types.
//!
//! - `S`: the sleep function, from [`sleep_with`](BlockingRetry::sleep_with), or [`DefaultSleep`].
//!
//! - `P`: the retry predicate, from [`retry_while`](BlockingRetry::retry_while).
//!
//! - `H`: the [`Hooks`].
//!
//! # The retry loop
//!
//! Running a retry performs these steps:
//!
//! 1. Call the [`before_attempt`](BlockingRetry::before_attempt) hook with the attempt number, then start the attempt.
//!    The first attempt starts immediately; there is no initial wait.
//!
//! 2. If the attempt succeeds, call [`after_attempt`](BlockingRetry::after_attempt) with [`Decision::Succeeded`] and
//!    return the value.
//!
//! 3. If it fails, decide whether to retry. The first rule that applies stops retrying with the given [`StopReason`]:
//!
//!    1. The [retry predicate](BlockingRetry::retry_while) returns `false`: [`NotRetryable`](StopReason::NotRetryable).
//!
//!    2. This was the last allowed attempt ([`RetryPolicy::max_attempts`]): [`MaxAttempts`](StopReason::MaxAttempts).
//!
//!    3. The [strategy](crate::backoff::Backoff) returns no delay: [`BackoffStopped`](StopReason::BackoffStopped).
//!
//!    4. The [time limit](RetryPolicy::max_elapsed) has been reached, or the delay is longer than what is left of it:
//!       [`MaxElapsed`](StopReason::MaxElapsed).
//!
//! 4. Call [`after_attempt`](BlockingRetry::after_attempt) with the error, the attempt and the decision: either
//!    [`Decision::Retry`] with the delay, or [`Decision::Stop`] with the reason. When stopping, return the error now.
//!
//! 5. Check the time limit again, since the hook may have taken a while. Then call
//!    [`before_wait`](BlockingRetry::before_wait), and check it once more.
//!
//! 6. Wait for the delay.
//!
//! 7. Check the time limit one last time. Stop if it has run out, rather than starting an attempt after the deadline.
//!
//! 8. Call [`before_retry`](BlockingRetry::before_retry) with the previous error and the number of the next attempt,
//!    then go back to step 1.
//!
//! When retrying stops, `run` returns a [`RetryError`] holding the error from the last attempt, how many attempts ran
//! and why it stopped.
//!
//! Some consequences worth spelling out:
//!
//! - `eb` never waits after the final attempt, so a run that fails three times waits twice.
//!
//! - In steps 3.1 and 3.2, the strategy is not consulted, so an [adaptive](crate::backoff::Exponential::adaptive) slot
//!   does not include the runtime of an attempt that will not be retried.
//!
//! - `after_attempt` sees every attempt, including the last; it is the hook for logging and metrics. `before_wait` and
//!   `before_retry` only run when there will be another attempt.
//!
//! - The checks in steps 5 and 7 can stop retrying _after_ `after_attempt` was told [`Decision::Retry`], if the hooks
//!   or the wait took too long. The [`RetryError::reason`] is then [`MaxElapsed`](StopReason::MaxElapsed).
//!
//! - Everything except the attempts and the waits happens synchronously, on the thread or task that calls `run`.
//!   Predicates and hooks are plain functions that cannot `.await`. In async code, keep them quick, and never block in
//!   them.
//!
//! # Counting attempts
//!
//! Attempts are numbered from one, and every count includes the first attempt. `max_attempts(3)` therefore means one
//! attempt and at most two retries, and a [`RetryError::attempts`] of 1 means the operation was never retried. The
//! limit is a [`NonZeroU32`], so a policy that never tries at all cannot be written.
//!
//! Without a limit ([`RetryPolicy::unlimited`]), retrying stops anyway after the 4,294,967,295th (`u32::MAX`th)
//! failure, with [`MaxAttempts`](StopReason::MaxAttempts), so that attempt numbers never overflow. With any realistic
//! delay, that is far beyond the lifetime of the program.
//!
//! # Time limits and timeouts
//!
//! A [time limit](RetryPolicy::max_elapsed) bounds the wall-clock time of the whole run: attempts, hooks and waits
//! together, measured from the start of the first attempt. `eb` checks it only between attempts. It never interrupts an
//! attempt that is running, and it does not shorten a delay to fit: when the delay is longer than the time left, `eb`
//! stops right away, instead of waiting until the deadline and failing then. The first attempt always runs, even with a
//! zero limit.
//!
//! Because a running attempt is never interrupted, a run can overrun its time limit by up to one attempt's runtime. An
//! attempt that never finishes, such as a request to a server that stopped responding, keeps the run waiting forever.
//! To bound each attempt, give the operation its own timeout, for example with `tokio::time::timeout`:
//!
//! ```
//! use eb::RetryPolicy;
//! use core::{future::ready, num::NonZero, time::Duration};
//! # let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
//! # rt.block_on(async {
//! # let fetch = || ready(Ok::<_, &str>("response"));
//! let response = RetryPolicy::new()
//!     .max_attempts(NonZero::new(5).unwrap())
//!     .max_elapsed(Duration::from_secs(60))
//!     .retry_async(|| async {
//!         // Each attempt gets at most ten seconds; a timeout counts as a failure.
//!         tokio::time::timeout(Duration::from_secs(10), fetch()).await.unwrap_or(Err("timed out"))
//!     })
//!     .sleep_with(tokio::time::sleep)
//!     .run()
//!     .await;
//! assert_eq!(response.unwrap(), "response");
//! # });
//! ```
//!
//! # Waiting between attempts
//!
//! A blocking retry waits with [`std::thread::sleep`]. An async retry waits with Tokio's timer when `eb`'s `tokio`
//! feature is enabled. Without that feature, `eb` does not depend on any async runtime, and you tell it how to wait
//! with [`sleep_with`](AsyncRetry::sleep_with). It accepts any function from a [`Duration`] to a future that outputs
//! `()`, such as `tokio::time::sleep`. For a timer whose future outputs something else, wrap it in an `async` block:
//!
//! ```
//! use eb::RetryPolicy;
//! use core::{future::ready, time::Duration};
//! use std::time::Instant;
//! # let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
//! # rt.block_on(async {
//! // Stands in for a timer whose future outputs the time it fired.
//! async fn timer(delay: Duration) -> Instant {
//!     tokio::time::sleep(delay).await;
//!     Instant::now()
//! }
//!
//! let result = RetryPolicy::new()
//!     .retry_async(|| ready(Ok::<_, ()>(1)))
//!     .sleep_with(|delay| async move {
//!         timer(delay).await;
//!     })
//!     .run()
//!     .await;
//! assert_eq!(result.unwrap(), 1);
//! # });
//! ```
//!
//! A blocking retry can also be given a different sleep function, which is useful for tests and simulations;
//! `.sleep_with(|_| {})` skips the waits entirely.
//!
//! Without the `tokio` feature, calling `run` on an async retry that has no sleep function is a compile error that
//! names both fixes.
//!
//! # Async operations
//!
//! A future can only run once, so neither async method takes a future. Each takes a closure that `eb` calls once per
//! attempt to create a new future, and then awaits that future.
//!
//! Like any future, the one returned by an async `run` does nothing until it is awaited. Dropping it cancels the retry:
//! the attempt or wait in progress is dropped, and nothing further runs.
//!
//! There are two such methods, [`RetryPolicy::retry_async`] and [`RetryPolicy::retry_async_borrowing`], because Rust
//! treats two kinds of closure differently. The question is whether each attempt's future _borrows from the closure
//! itself_: whether it keeps using one of the closure's variables, such as a counter or a `Vec`, after an `.await`.
//! Most async code does not, and `retry_async` is for that code. In short:
//!
//! | | [`retry_async`](RetryPolicy::retry_async) | [`retry_async_borrowing`](RetryPolicy::retry_async_borrowing) |
//! | --- | --- | --- |
//! | Takes | a closure that returns a new future each call | an `async` closure, `async \|\| { ... }` |
//! | An attempt can change the closure's variables after an `.await` | no | yes |
//! | The future returned by `run` is `Send` | when everything it holds is | only when the closure owns everything it uses |
//! | Also available through [`Retryable`] | yes | no |
//!
//! Use `retry_async` unless the compiler rejects your closure, and switch to `retry_async_borrowing` only then.
//!
//! A future is `Send` when it can move to another thread while it waits. Multi-threaded runtimes rely on this:
//! `tokio::spawn` requires it, and so do many web frameworks for their request handlers. If your code doesn't need
//! `Send`, you can ignore that row of the table.
//!
//! ## Future factories: `retry_async`
//!
//! [`retry_async`](RetryPolicy::retry_async) takes a _future factory_: a closure or function that returns a new future
//! on each call, where that future does not borrow from the closure itself. It may borrow other things, such as a
//! client or a URL from the surrounding function. Most async code fits:
//!
//! - a closure that calls an async function or method, `|| client.fetch(url)`;
//!
//! - a closure that returns an `async move` block, `|| async move { ... }`;
//!
//! - an `async fn` passed by name, such as `fetch_config`;
//!
//! - an `async` closure that only reads the variables it uses, `async || fetch(&url).await`.
//!
//! A future factory can still change its own variables between attempts, as long as it does so before creating the
//! future, and gives the future copies of what it needs:
//!
//! ```
//! use eb::RetryPolicy;
//! use core::future::ready;
//! # let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
//! # rt.block_on(async {
//! let mut attempt = 0;
//! let result = RetryPolicy::new()
//!     .retry_async(|| {
//!         attempt += 1; // Runs before the future is created...
//!         let this_attempt = attempt;
//!         async move {
//!             // ...so the future only needs a copy.
//!             if this_attempt < 3 { Err("not yet") } else { Ok(this_attempt) }
//!         }
//!     })
//!     .sleep_with(|_| ready(()))
//!     .run()
//!     .await;
//! assert_eq!(result.unwrap(), 3);
//! # });
//! ```
//!
//! The future returned by `run` is `Send` when the operation, its futures, the sleep function and its futures, the
//! predicate, the hooks and the success and error types are all `Send`. That holds even when the operation borrows from
//! the surrounding function, so a retry can run inside any future that must be `Send`, such as a web request handler.
//! (`tokio::spawn` asks for more: the future must also own everything it uses, so the closure cannot borrow local
//! variables. Move or clone what it needs into it instead.)
//!
//! ```
//! use eb::{RetryError, RetryPolicy};
//! use core::future::Future;
//!
//! # #[derive(Debug)] struct Error;
//! # struct Client;
//! # impl Client { async fn fetch(&self, _: &str) -> Result<String, Error> { Ok("body".into()) } }
//! fn require_send<F: Future + Send>(future: F) -> F {
//!     future
//! }
//!
//! async fn fetch_with_retries(client: &Client, url: &str) -> Result<String, RetryError<Error>> {
//!     RetryPolicy::new()
//!         .retry_async(|| client.fetch(url)) // Borrows `client` and `url`.
//!         .sleep_with(tokio::time::sleep)
//!         .run()
//!         .await
//! }
//!
//! # let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
//! # rt.block_on(async {
//! let client = Client;
//! let body = require_send(fetch_with_retries(&client, "https://example.com")).await;
//! assert_eq!(body.unwrap(), "body");
//! # });
//! ```
//!
//! ## Borrowing async closures: `retry_async_borrowing`
//!
//! Sometimes an attempt has to change one of the closure's variables _after_ an `.await`, for example to push each
//! response it receives into a `Vec` from the surrounding function. Its future then has to borrow the closure itself,
//! to reach that `Vec` after it resumes. Such a closure cannot hand out a new, independent future for every call, so it
//! is not a future factory. (In Rust's terms, it implements `AsyncFnMut() -> Result<T, E>`, but not
//! `FnMut() -> impl Future`.) `retry_async` rejects it, with the error "async closure does not implement `FnMut`
//! because it captures state from its environment":
//!
//! ```compile_fail
//! use eb::RetryPolicy;
//! use core::future::ready;
//!
//! # #[derive(Debug)] struct Error;
//! # struct Client;
//! # impl Client { async fn fetch(&self, _: &str) -> Result<String, Error> { Ok("body".into()) } }
//! # async fn f(client: &Client) {
//! let mut bodies = Vec::new();
//! let result = RetryPolicy::new()
//!     .retry_async(async || {
//!         let body = client.fetch("https://example.com").await?;
//!         bodies.push(body); // Uses `bodies` after an `.await`.
//!         if bodies.len() < 2 { Err(Error) } else { Ok(()) }
//!     })
//!     .sleep_with(|_| ready(()))
//!     .run()
//!     .await;
//! # }
//! ```
//!
//! [`retry_async_borrowing`](RetryPolicy::retry_async_borrowing) accepts it. The same code, with only the method name
//! changed, compiles and runs:
//!
//! ```
//! use eb::RetryPolicy;
//! use core::future::ready;
//!
//! # #[derive(Debug)] struct Error;
//! # struct Client;
//! # impl Client { async fn fetch(&self, _: &str) -> Result<String, Error> { Ok("body".into()) } }
//! # let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
//! # rt.block_on(async {
//! # let client = Client;
//! let mut bodies = Vec::new();
//! let result = RetryPolicy::new()
//!     .retry_async_borrowing(async || {
//!         let body = client.fetch("https://example.com").await?;
//!         bodies.push(body);
//!         if bodies.len() < 2 { Err(Error) } else { Ok(()) }
//!     })
//!     .sleep_with(|_| ready(()))
//!     .run()
//!     .await;
//! assert!(result.is_ok());
//! assert_eq!(bodies.len(), 2);
//! # });
//! ```
//!
//! The price is `Send`. Rust does not yet have a way for `eb` to require that every future such a closure returns is
//! `Send`, so the compiler can only prove that `run`'s future is `Send` when the closure owns everything it uses, as an
//! `async move` closure does. That is enough for `tokio::spawn`, which requires a future that owns everything anyway:
//!
//! ```
//! use eb::RetryPolicy;
//!
//! # #[derive(Debug)] struct Error;
//! # struct Client;
//! # impl Client { async fn fetch(&self, _: &str) -> Result<String, Error> { Ok("body".into()) } }
//! # let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
//! # rt.block_on(async {
//! let client = Client;
//! let mut bodies = Vec::new();
//! let task = tokio::spawn(
//!     RetryPolicy::new()
//!         // Owns `client` and `bodies`, so the future is `Send`.
//!         .retry_async_borrowing(async move || {
//!             bodies.push(client.fetch("https://example.com").await?);
//!             Ok::<_, Error>(bodies.len())
//!         })
//!         .sleep_with(tokio::time::sleep)
//!         .run(),
//! );
//! assert_eq!(task.await.unwrap().unwrap(), 1);
//! # });
//! ```
//!
//! When the closure borrows from the surrounding function, `run`'s future is not `Send`, even if everything it borrows
//! is.
//! Awaiting it inside a future that must be `Send` fails with "implementation of `Send` is not general enough":
//!
//! ```compile_fail
//! use eb::{RetryError, RetryPolicy};
//! use core::future::Future;
//!
//! # #[derive(Debug)] struct Error;
//! # struct Client;
//! # impl Client { async fn fetch(&self, _: &str) -> Result<String, Error> { Ok("body".into()) } }
//! fn require_send<F: Future + Send>(future: F) -> F {
//!     future
//! }
//!
//! async fn fetch_all(client: &Client, url: &str) -> Result<Vec<String>, RetryError<Error>> {
//!     let mut bodies = Vec::new();
//!     RetryPolicy::new()
//!         .retry_async_borrowing(async || {
//!             bodies.push(client.fetch(url).await?); // Borrows `client`, `url` and `bodies`.
//!             Ok(())
//!         })
//!         .sleep_with(tokio::time::sleep)
//!         .run()
//!         .await?;
//!     Ok(bodies)
//! }
//!
//! let client = Client;
//! let _ = require_send(fetch_all(&client, "https://example.com"));
//! ```
//!
//! In that situation, go back to `retry_async`, and keep the changing state somewhere that can be changed through a
//! shared reference, such as a [`Mutex`](std::sync::Mutex). The futures then only borrow the `Mutex`, not the closure:
//!
//! ```
//! use eb::{RetryError, RetryPolicy};
//! use core::future::Future;
//! use std::sync::Mutex;
//!
//! # #[derive(Debug)] struct Error;
//! # struct Client;
//! # impl Client { async fn fetch(&self, _: &str) -> Result<String, Error> { Ok("body".into()) } }
//! # fn require_send<F: Future + Send>(future: F) -> F { future }
//! async fn fetch_all(client: &Client, url: &str) -> Result<Vec<String>, RetryError<Error>> {
//!     let bodies = Mutex::new(Vec::new());
//!     RetryPolicy::new()
//!         .retry_async(async || {
//!             let body = client.fetch(url).await?;
//!             bodies.lock().unwrap().push(body); // Only a shared borrow of `bodies`.
//!             Ok(())
//!         })
//!         .sleep_with(tokio::time::sleep)
//!         .run()
//!         .await?;
//!     Ok(bodies.into_inner().unwrap())
//! }
//!
//! # let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
//! # rt.block_on(async {
//! let client = Client;
//! let bodies = require_send(fetch_all(&client, "https://example.com")).await;
//! assert_eq!(bodies.unwrap(), ["body"]);
//! # });
//! ```
//!
//! # Panics
//!
//! `eb` does not catch panics. A panic in the operation, predicate, hooks, strategy or sleep function propagates out of
//! `run` and ends the run.

use crate::backoff::{Attempt, Backoff, Exponential, Random};
use core::{
	error::Error, fmt, future::Future, marker::PhantomData, num::NonZeroU32, time::Duration,
};
use std::time::Instant;

/// A reusable retry policy: a backoff strategy plus limits on how long to keep trying.
///
/// A policy says nothing about the operation it will retry, so one policy can serve many operations with different
/// success and error types. It is cheap to clone, can be shared between threads (when `B` is `Send + Sync`), and can be
/// kept in a configuration struct or built for each call.
///
/// To retry an operation, turn the policy into a retry with [`retry_blocking`](Self::retry_blocking),
/// [`retry_async`](Self::retry_async) or [`retry_async_borrowing`](Self::retry_async_borrowing), then call the retry's
/// `run`. Each retry clones the policy, so the policy itself never changes and can be dropped while retries are still
/// running.
///
/// # Defaults
///
/// | Setting | [`RetryPolicy::new`] | Builder |
/// | --- | --- | --- |
/// | Strategy | [`Exponential`] with one-second slots | [`backoff`](Self::backoff), [`constant_wait`](Self::constant_wait) |
/// | Attempt limit | 3 | [`max_attempts`](Self::max_attempts), [`unlimited`](Self::unlimited) |
/// | Time limit | none | [`max_elapsed`](Self::max_elapsed) |
///
/// With these defaults, a failing operation is tried three times, waiting up to 1 s after the first failure and up to 3
/// s after the second: at most 4 s of waiting, and 2 s on average.
///
/// The type parameter `B` is the strategy's type. You only need to write it when storing a policy in a struct or
/// returning one from a function, for example `RetryPolicy<Duration>`, or plain `RetryPolicy`, which means
/// `RetryPolicy<Exponential>`.
///
/// # Example
///
/// ```
/// use eb::{backoff::Exponential, RetryPolicy};
/// use core::{num::NonZero, time::Duration};
///
/// // Defined once, used for every request.
/// let policy = RetryPolicy::new()
///     .backoff(Exponential::new(Duration::from_millis(200)))
///     .max_attempts(NonZero::new(5).unwrap())
///     .max_elapsed(Duration::from_secs(30));
///
/// let parsed: Result<u16, _> = policy.retry_blocking(|| "8080".parse()).run();
/// assert_eq!(parsed.unwrap(), 8080);
///
/// let read = policy
///     .retry_blocking(|| std::fs::read_to_string("/nonexistent"))
///     .retry_while(|error| error.kind() != std::io::ErrorKind::NotFound)
///     .run();
/// assert!(read.is_err());
/// ```
#[derive(Clone, Debug)]
#[must_use]
pub struct RetryPolicy<B = Exponential> {
	backoff: B,
	max_attempts: Option<NonZeroU32>,
	max_elapsed: Option<Duration>,
}

impl Default for RetryPolicy {
	/// Same as [`RetryPolicy::new`].
	fn default() -> Self {
		Self::new()
	}
}

impl RetryPolicy {
	/// Create the default policy: at most three attempts, with [`Exponential`] backoff from one-second slots, and no
	/// time limit.
	///
	/// See [Defaults](RetryPolicy#defaults).
	pub fn new() -> Self {
		Self {
			backoff: Exponential::default(),
			max_attempts: NonZeroU32::new(3),
			max_elapsed: None,
		}
	}
}

impl<B> RetryPolicy<B> {
	/// Use a different backoff strategy, keeping the attempt and time limits.
	///
	/// Any [`Backoff`] that is also `Clone` can be used to retry operations. See the [`backoff`](crate::backoff) module
	/// for the strategies `eb` provides.
	///
	/// ```
	/// use eb::{backoff::{BackoffExt, Exponential}, RetryPolicy};
	/// use core::time::Duration;
	///
	/// let quick = RetryPolicy::new().backoff(Exponential::new(Duration::from_millis(50)));
	/// let starts_a_second_apart = RetryPolicy::new().backoff(Duration::from_secs(1).between_starts());
	/// # let _ = (quick, starts_a_second_apart);
	/// ```
	pub fn backoff<B2>(self, backoff: B2) -> RetryPolicy<B2> {
		RetryPolicy {
			backoff,
			max_attempts: self.max_attempts,
			max_elapsed: self.max_elapsed,
		}
	}

	/// Wait the same `delay` after every failure, instead of backing off.
	///
	/// This is a shorthand for `.backoff(delay)`; a [`Duration`] is itself a [`Backoff`] strategy. A zero delay retries
	/// immediately.
	///
	/// ```
	/// use eb::RetryPolicy;
	/// use core::time::Duration;
	///
	/// let policy = RetryPolicy::new().constant_wait(Duration::from_millis(200));
	/// # let _ = policy;
	/// ```
	pub fn constant_wait(self, delay: Duration) -> RetryPolicy<Duration> {
		self.backoff(delay)
	}

	/// Allow at most `n` attempts in total, counting the first.
	///
	/// `n = 1` disables retrying; `n = 3`, the default, allows two retries. When the limit is reached, retrying stops
	/// with [`StopReason::MaxAttempts`].
	///
	/// The limit is a [`NonZeroU32`], because a policy has to try at least once. `NonZero::new(n).unwrap()` builds one
	/// from a number; wrapping that in `const { ... }` turns a zero into a compile error instead of a panic.
	///
	/// ```
	/// use eb::RetryPolicy;
	/// use core::{num::NonZero, time::Duration};
	///
	/// let mut calls = 0;
	/// let result = RetryPolicy::new()
	///     .constant_wait(Duration::ZERO)
	///     .max_attempts(const { NonZero::new(5).unwrap() })
	///     .retry_blocking(|| {
	///         calls += 1;
	///         Err::<(), _>("unavailable")
	///     })
	///     .run();
	/// assert!(result.is_err());
	/// assert_eq!(calls, 5);
	/// ```
	pub fn max_attempts(mut self, n: NonZeroU32) -> Self {
		self.max_attempts = Some(n);
		self
	}

	/// Remove the attempt limit, keeping any time limit.
	///
	/// The policy then retries until the operation succeeds, the predicate rejects an error, the strategy stops, or the
	/// [time limit](Self::max_elapsed) runs out. The `eb` command-line tool works this way unless given `-x`.
	pub fn unlimited(mut self) -> Self {
		self.max_attempts = None;
		self
	}

	/// Stop retrying once `total` wall-clock time has passed since the first attempt started.
	///
	/// The time limit covers attempts, hooks and waits. It is checked between attempts, never during one:
	///
	/// - The first attempt always runs, even with a zero limit.
	///
	/// - If the next delay is longer than the time left, retrying stops immediately, rather than waiting until the
	///   deadline.
	///
	/// - The limit is checked again after the hooks and after the wait, so slow hooks or an oversleeping timer cannot
	///   start an attempt after the deadline.
	///
	/// When the limit stops retrying, the result is the error from the last attempt that ran, with
	/// [`StopReason::MaxElapsed`]. A running attempt can still take the run past its limit; see [Time limits and
	/// timeouts](self#time-limits-and-timeouts) for how to bound each attempt.
	///
	/// ```
	/// use eb::{RetryPolicy, StopReason};
	/// use core::time::Duration;
	///
	/// // A 10 ms limit cannot fit a one-second delay, so `eb` stops without waiting.
	/// let error = RetryPolicy::new()
	///     .constant_wait(Duration::from_secs(1))
	///     .max_elapsed(Duration::from_millis(10))
	///     .retry_blocking(|| Err::<(), _>("unavailable"))
	///     .run()
	///     .unwrap_err();
	/// assert_eq!(error.reason, StopReason::MaxElapsed);
	/// assert_eq!(error.attempts, 1);
	/// ```
	pub fn max_elapsed(mut self, total: Duration) -> Self {
		self.max_elapsed = Some(total);
		self
	}
}

impl<B: Backoff + Clone> RetryPolicy<B> {
	/// Prepare to retry a blocking operation: a closure or function that returns a `Result`.
	///
	/// The returned [`BlockingRetry`]'s [`run`](BlockingRetry::run) waits between attempts with [`std::thread::sleep`],
	/// blocking the thread. Don't use it inside async code; use [`retry_async`](Self::retry_async) there instead.
	///
	/// ```
	/// use eb::RetryPolicy;
	/// use std::io;
	///
	/// let policy = RetryPolicy::new();
	/// let op = || Err::<(), _>(io::Error::other("x"));
	///
	/// // The error type is known here, so the closures below need no annotations.
	/// let _ = policy
	///     .retry_blocking(op)
	///     .retry_while(|e| e.kind() == io::ErrorKind::Interrupted)
	///     .before_wait(|e, _, delay| eprintln!("{e}; retrying in {delay:?}"))
	///     .run();
	/// ```
	pub fn retry_blocking<T, E, F>(&self, op: F) -> BlockingRetry<B, F, T, E>
	where
		F: FnMut() -> Result<T, E>,
	{
		BlockingRetry {
			op,
			core: self.core(),
		}
	}

	/// Prepare to retry an async operation given as a future factory: a closure that returns a new future on each call,
	/// such as `|| client.fetch(url)`.
	///
	/// `eb` calls the closure once per attempt and awaits the future it returns; a future itself can only run once, so
	/// it cannot be retried directly. Run the returned [`AsyncRetry`] with `.run().await`.
	///
	/// This is the method to use for async code, unless the compiler rejects the closure because its future borrows the
	/// closure's own variables; then use [`retry_async_borrowing`](Self::retry_async_borrowing). See [Async
	/// operations](self#async-operations) for the difference, with examples of both.
	///
	/// ```
	/// use eb::RetryPolicy;
	/// use core::future::ready;
	/// use std::io;
	/// # let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
	/// # rt.block_on(async {
	/// let policy = RetryPolicy::new();
	/// let op = || ready(Err::<(), _>(io::Error::other("x")));
	///
	/// let _ = policy
	///     .retry_async(op)
	///     .retry_while(|e| e.kind() == io::ErrorKind::Interrupted)
	///     .before_wait(|e, _, delay| eprintln!("{e}; retrying in {delay:?}"))
	///     .sleep_with(|_| ready(()))
	///     .run()
	///     .await;
	/// # });
	/// ```
	pub fn retry_async<T, E, F, Fut>(&self, op: F) -> AsyncRetry<B, F, T, E>
	where
		F: FnMut() -> Fut,
		Fut: Future<Output = Result<T, E>>,
	{
		AsyncRetry {
			op,
			core: self.core(),
		}
	}

	/// Prepare to retry an async closure, `async || { ... }`, whose futures may borrow the closure's own variables.
	///
	/// Use this when an attempt has to change one of the closure's variables after an `.await`, such as pushing each
	/// response into a `Vec`. [`retry_async`](Self::retry_async) rejects such closures, because their futures borrow
	/// the closure itself. Run the returned [`AsyncBorrowingRetry`] with `.run().await`.
	///
	/// The future returned by `run` is only `Send` when the closure owns everything it uses. See [Async
	/// operations](self#async-operations) for the difference from `retry_async`, with examples of both.
	///
	/// ```
	/// use eb::RetryPolicy;
	/// use core::{future::ready, time::Duration};
	/// use std::io;
	/// # let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
	/// # rt.block_on(async {
	/// let mut calls = 0;
	/// let result = RetryPolicy::new()
	///     .constant_wait(Duration::ZERO)
	///     .retry_async_borrowing(async || {
	///         ready(()).await;
	///         calls += 1; // Mutates a capture after an `.await`.
	///         if calls < 3 { Err(io::Error::other("busy")) } else { Ok(calls) }
	///     })
	///     .retry_while(|e| e.kind() == io::ErrorKind::Other)
	///     .sleep_with(|_| ready(()))
	///     .run()
	///     .await;
	/// assert_eq!(result.unwrap(), 3);
	/// # });
	/// ```
	pub fn retry_async_borrowing<T, E, F>(&self, op: F) -> AsyncBorrowingRetry<B, F, T, E>
	where
		F: AsyncFnMut() -> Result<T, E>,
	{
		AsyncBorrowingRetry {
			op,
			core: self.core(),
		}
	}

	fn core<T, E>(&self) -> Core<B, T, E> {
		Core {
			policy: self.clone(),
			sleep: DefaultSleep,
			predicate: |_| true,
			hooks: Hooks::new(),
			random: Random::new(),
			types: PhantomData,
		}
	}
}

/// The sleep function a retry uses until [`sleep_with`](BlockingRetry::sleep_with) replaces it.
///
/// For a [`BlockingRetry`], it waits with [`std::thread::sleep`]. For an [`AsyncRetry`] or [`AsyncBorrowingRetry`], it
/// waits with `tokio::time::sleep` when `eb`'s `tokio` feature is enabled, and cannot be used otherwise.
#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultSleep;

/// A way for a [`BlockingRetry`] to wait between attempts.
///
/// Implemented for [`DefaultSleep`], which calls [`std::thread::sleep`], and for every `FnMut(Duration)`, so any
/// function or closure that blocks for the given time can be passed to [`sleep_with`](BlockingRetry::sleep_with).
#[diagnostic::on_unimplemented(
	message = "`{Self}` cannot be used to wait between blocking attempts",
	note = "a blocking retry needs a function that blocks for the given duration, such as `std::thread::sleep`"
)]
pub trait BlockingSleep {
	/// Block the current thread for `delay`.
	fn sleep(&mut self, delay: Duration);
}

impl<F: FnMut(Duration)> BlockingSleep for F {
	fn sleep(&mut self, delay: Duration) {
		self(delay);
	}
}

impl BlockingSleep for DefaultSleep {
	fn sleep(&mut self, delay: Duration) {
		std::thread::sleep(delay);
	}
}

/// A way for an [`AsyncRetry`] or [`AsyncBorrowingRetry`] to wait between attempts.
///
/// Implemented for every function or closure that takes a [`Duration`] and returns a future that outputs `()`, such as
/// `tokio::time::sleep`, so they can be passed to [`sleep_with`](AsyncRetry::sleep_with). With `eb`'s `tokio` feature,
/// it is also implemented for [`DefaultSleep`], so async retries need no `sleep_with`.
#[diagnostic::on_unimplemented(
	message = "`{Self}` cannot be used to wait between async attempts",
	note = "enable `eb`'s `tokio` feature to wait with Tokio's timer by default",
	note = "or pass your runtime's sleep function, which returns a future, to `.sleep_with(..)`"
)]
pub trait AsyncSleep {
	/// The future returned by [`sleep`](Self::sleep).
	type Sleep: Future<Output = ()>;
	/// Return a future that completes after `delay`.
	fn sleep(&mut self, delay: Duration) -> Self::Sleep;
}

impl<F, Fut> AsyncSleep for F
where
	F: FnMut(Duration) -> Fut,
	Fut: Future<Output = ()>,
{
	type Sleep = Fut;
	fn sleep(&mut self, delay: Duration) -> Fut {
		self(delay)
	}
}

/// Waits with `tokio::time::sleep`.
///
/// The returned future panics if it is polled outside a Tokio runtime with the time driver enabled.
#[cfg(feature = "tokio")]
impl AsyncSleep for DefaultSleep {
	type Sleep = tokio::time::Sleep;
	fn sleep(&mut self, delay: Duration) -> tokio::time::Sleep {
		tokio::time::sleep(delay)
	}
}

/// What `eb` decided to do after an attempt, as passed to the [`after_attempt`](BlockingRetry::after_attempt) hook.
///
/// This enum is `#[non_exhaustive]`, so a `match` on it needs a wildcard arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Decision {
	/// The attempt succeeded, so `run` returns its value.
	Succeeded,
	/// The attempt failed, and `eb` plans to wait for `delay` and retry.
	///
	/// The time limit is checked again before the wait and before the retry, so a retry can still be cancelled; see
	/// [The retry loop](self#the-retry-loop).
	Retry {
		/// How long `eb` will wait before the next attempt, as chosen by the strategy.
		delay: Duration,
	},
	/// The attempt failed, and retrying stops for the given reason, so `run` returns the error.
	Stop(StopReason),
}

/// Why retrying stopped and `run` returned an error.
///
/// Found in [`RetryError::reason`] and [`Decision::Stop`]. When several reasons apply at once, the one listed first in
/// [The retry loop](self#the-retry-loop) wins: the predicate, then the attempt limit, then the strategy, then the time
/// limit.
///
/// Its [`Display`](fmt::Display) form completes the sentence "retrying stopped because…", for example "the attempt
/// limit was reached".
///
/// This enum is `#[non_exhaustive]`, so a `match` on it needs a wildcard arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StopReason {
	/// The [retry predicate](BlockingRetry::retry_while) returned `false` for the error: it is not worth retrying.
	NotRetryable,
	/// The attempt that failed was the last one allowed by [`RetryPolicy::max_attempts`], or the `u32::MAX`th attempt
	/// of an [unlimited](RetryPolicy::unlimited) policy.
	MaxAttempts,
	/// The [time limit](RetryPolicy::max_elapsed) ran out, or the next delay would not have fit in what was left of it.
	MaxElapsed,
	/// The [strategy](crate::backoff::Backoff::next_delay) returned `None`.
	BackoffStopped,
}

impl fmt::Display for StopReason {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(match self {
			Self::NotRetryable => "the error was not retryable",
			Self::MaxAttempts => "the attempt limit was reached",
			Self::MaxElapsed => "the time limit was reached",
			Self::BackoffStopped => "the backoff strategy stopped retrying",
		})
	}
}

/// The error from the last attempt of a run, together with how many attempts were made and why retrying stopped.
///
/// Every `run` returns this as its error. Its fields are public; use [`into_inner`](Self::into_inner) to get just the
/// operation's error, for example with `.map_err(RetryError::into_inner)`.
///
/// For more detail, such as the runtime of every attempt, collect it in the
/// [`after_attempt`](BlockingRetry::after_attempt) hook.
///
/// # Formatting and error chains
///
/// When `E` implements [`Display`](fmt::Display), so does `RetryError<E>`, for example as "gave up after 3 attempts
/// because the attempt limit was reached: unavailable". The exact wording is not a stable interface.
///
/// When `E` implements [`Error`], so does `RetryError<E>`, with the operation's error as its
/// [`source`](core::error::Error::source). Some popular error types, such as `anyhow::Error` and `Box<dyn Error>`, do
/// not implement `Error` themselves, so a `RetryError` of them cannot be converted with `?`. Use
/// [`into_inner`](Self::into_inner) first:
///
/// ```
/// use eb::{RetryError, RetryPolicy};
/// use std::error::Error;
///
/// fn request() -> Result<(), Box<dyn Error>> {
///     RetryPolicy::new()
///         .retry_blocking(|| Ok::<_, Box<dyn Error>>(()))
///         .run()
///         .map_err(RetryError::into_inner)?;
///     Ok(())
/// }
/// request().unwrap();
/// ```
///
/// # Example
///
/// ```
/// use eb::{RetryPolicy, StopReason};
/// use core::time::Duration;
///
/// let error = RetryPolicy::new()
///     .constant_wait(Duration::ZERO)
///     .retry_blocking(|| Err::<(), _>("unavailable"))
///     .run()
///     .unwrap_err();
///
/// assert_eq!(error.error, "unavailable");
/// assert_eq!(error.attempts, 3);
/// assert_eq!(error.reason, StopReason::MaxAttempts);
/// assert_eq!(error.to_string(), "gave up after 3 attempts because the attempt limit was reached: unavailable");
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub struct RetryError<E> {
	/// The error returned by the last attempt.
	pub error: E,
	/// How many attempts ran, including the first. One means the operation was never retried.
	pub attempts: u32,
	/// Wall-clock time from the start of the first attempt until retrying stopped, including waits.
	pub elapsed: Duration,
	/// How long the last attempt ran before returning its error.
	pub last_runtime: Duration,
	/// Why retrying stopped.
	pub reason: StopReason,
}

impl<E> RetryError<E> {
	/// Return the operation's error, discarding the other details.
	pub fn into_inner(self) -> E {
		self.error
	}
}

impl<E: fmt::Display> fmt::Display for RetryError<E> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let attempts = if self.attempts == 1 {
			"attempt"
		} else {
			"attempts"
		};
		write!(
			f,
			"gave up after {} {attempts} because {}: {}",
			self.attempts, self.reason, self.error
		)
	}
}

impl<E: Error + 'static> Error for RetryError<E> {
	fn source(&self) -> Option<&(dyn Error + 'static)> {
		Some(&self.error)
	}
}

/// The hooks of a retry, bundled into one type parameter.
///
/// Set them with the `before_attempt`, `after_attempt`, `before_wait` and `before_retry` builders of [`BlockingRetry`],
/// [`AsyncRetry`] and [`AsyncBorrowingRetry`]. Each default does nothing. You never need to build or name this type
/// yourself.
pub struct Hooks<
	T,
	E,
	BeforeAttempt = fn(u32),
	AfterAttempt = fn(Result<&T, &E>, &Attempt, Decision),
	BeforeWait = fn(&E, &Attempt, Duration),
	BeforeRetry = fn(&E, u32),
> {
	before_attempt: BeforeAttempt,
	after_attempt: AfterAttempt,
	before_wait: BeforeWait,
	before_retry: BeforeRetry,
	types: PhantomData<fn() -> (T, E)>,
}

impl<T, E> Hooks<T, E> {
	fn new() -> Self {
		Self {
			before_attempt: |_| {},
			after_attempt: |_, _, _| {},
			before_wait: |_, _, _| {},
			before_retry: |_, _| {},
			types: PhantomData,
		}
	}
}

/// A blocking operation bound to a policy, ready to be configured and run.
///
/// Create one with [`RetryPolicy::retry_blocking`] or [`Retryable::retry_blocking`]. Optionally configure it, then call
/// [`run`](Self::run), which consumes it and blocks the thread until retrying ends. A retry runs once; to retry the
/// same operation again, create another.
///
/// See [Configuring a retry](self#configuring-a-retry) for the builder methods, which [`AsyncRetry`] and
/// [`AsyncBorrowingRetry`] share, and [Type parameters](self#type-parameters) for what `B`, `F`, `T`, `E`, `S`, `P` and
/// `H` stand for.
#[must_use = "a retry does nothing until its `run` method is called"]
pub struct BlockingRetry<B, F, T, E, S = DefaultSleep, P = fn(&E) -> bool, H = Hooks<T, E>> {
	op: F,
	core: Core<B, T, E, S, P, H>,
}

/// An async operation, given as a closure that returns a new future each call, bound to a policy and ready to be
/// configured and run.
///
/// Create one with [`RetryPolicy::retry_async`] or [`Retryable::retry_async`]. Optionally configure it, then call
/// [`run`](Self::run) and await the future it returns. A retry runs once; to retry the same operation again, create
/// another.
///
/// See [Configuring a retry](self#configuring-a-retry) for the builder methods, which [`BlockingRetry`] and
/// [`AsyncBorrowingRetry`] share, and [Type parameters](self#type-parameters) for what `B`, `F`, `T`, `E`, `S`, `P` and
/// `H` stand for.
#[must_use = "a retry does nothing until its `run` method is called"]
pub struct AsyncRetry<B, F, T, E, S = DefaultSleep, P = fn(&E) -> bool, H = Hooks<T, E>> {
	op: F,
	core: Core<B, T, E, S, P, H>,
}

/// An async closure bound to a policy, ready to be configured and run.
///
/// Create one with [`RetryPolicy::retry_async_borrowing`]. Optionally configure it, then call [`run`](Self::run) and
/// await the future it returns. A retry runs once; to retry the same closure again, create another.
///
/// Unlike an [`AsyncRetry`], the closure's futures may borrow the closure's own variables. In exchange, the future
/// returned by `run` is only `Send` when the closure owns everything it uses; see [Async
/// operations](self#async-operations).
///
/// See [Configuring a retry](self#configuring-a-retry) for the builder methods, which [`BlockingRetry`] and
/// [`AsyncRetry`] share, and [Type parameters](self#type-parameters) for what `B`, `F`, `T`, `E`, `S`, `P` and `H`
/// stand for.
#[must_use = "a retry does nothing until its `run` method is called"]
pub struct AsyncBorrowingRetry<B, F, T, E, S = DefaultSleep, P = fn(&E) -> bool, H = Hooks<T, E>> {
	op: F,
	core: Core<B, T, E, S, P, H>,
}

// Everything about a retry except the operation, shared by the three retry types.
struct Core<B, T, E, S = DefaultSleep, P = fn(&E) -> bool, H = Hooks<T, E>> {
	policy: RetryPolicy<B>,
	sleep: S,
	predicate: P,
	hooks: H,
	random: Random,
	types: PhantomData<fn() -> (T, E)>,
}

impl<B, T, E, S, P, H> Core<B, T, E, S, P, H> {
	fn retry_while<Q>(self, predicate: Q) -> Core<B, T, E, S, Q, H> {
		Core {
			policy: self.policy,
			sleep: self.sleep,
			predicate,
			hooks: self.hooks,
			random: self.random,
			types: PhantomData,
		}
	}

	fn sleep_with<Q>(self, sleep: Q) -> Core<B, T, E, Q, P, H> {
		Core {
			policy: self.policy,
			sleep,
			predicate: self.predicate,
			hooks: self.hooks,
			random: self.random,
			types: PhantomData,
		}
	}

	fn map_hooks<H2>(self, map: impl FnOnce(H) -> H2) -> Core<B, T, E, S, P, H2> {
		Core {
			policy: self.policy,
			sleep: self.sleep,
			predicate: self.predicate,
			hooks: map(self.hooks),
			random: self.random,
			types: PhantomData,
		}
	}
}

// The builder methods, identical on all three retry types. Each one returns the same retry type with one parameter
// changed, which is why they are generated rather than written three times.
macro_rules! builders {
	($Retry:ident) => {
		// Each builder spells out the type it returns, with one parameter changed; aliases would hide that.
		#[allow(clippy::type_complexity)]
		impl<B, F, T, E, S, P, BA, AA, BW, BR> $Retry<B, F, T, E, S, P, Hooks<T, E, BA, AA, BW, BR>> {
			/// Keep retrying only while `predicate` returns `true` for the latest error.
			///
			/// Like [`Iterator::take_while`], retrying stops at the first error for which the predicate returns
			/// `false`. The predicate sees each error once, right after the attempt fails. When it returns `false`, the
			/// retry stops with [`StopReason::NotRetryable`]: the strategy is not consulted, and there is no wait.
			/// Calling `retry_while` again replaces the previous predicate.
			///
			/// ```
			/// use eb::{RetryPolicy, StopReason};
			/// use std::io::{Error, ErrorKind};
			///
			/// let mut calls = 0;
			/// let error = RetryPolicy::new()
			///     .retry_blocking(|| {
			///         calls += 1;
			///         Err::<(), _>(Error::from(ErrorKind::PermissionDenied))
			///     })
			///     // Retrying will not fix a permissions problem.
			///     .retry_while(|e| e.kind() != ErrorKind::PermissionDenied)
			///     .run()
			///     .unwrap_err();
			/// assert_eq!(error.reason, StopReason::NotRetryable);
			/// assert_eq!(calls, 1);
			/// ```
			pub fn retry_while<Q>(
				self,
				predicate: Q,
			) -> $Retry<B, F, T, E, S, Q, Hooks<T, E, BA, AA, BW, BR>>
			where
				Q: FnMut(&E) -> bool,
			{
				$Retry {
					op: self.op,
					core: self.core.retry_while(predicate),
				}
			}

			/// Call `hook` with the attempt number just before every attempt, including the first.
			///
			/// Calling `before_attempt` again replaces the previous hook.
			///
			/// ```
			/// use eb::RetryPolicy;
			///
			/// let mut started = Vec::new();
			/// let _ = RetryPolicy::new()
			///     .retry_blocking(|| Err::<(), _>("unavailable"))
			///     .before_attempt(|number| started.push(number))
			///     .sleep_with(|_| {})
			///     .run();
			/// assert_eq!(started, [1, 2, 3]);
			/// ```
			pub fn before_attempt<Q>(
				self,
				hook: Q,
			) -> $Retry<B, F, T, E, S, P, Hooks<T, E, Q, AA, BW, BR>>
			where
				Q: FnMut(u32),
			{
				$Retry {
					op: self.op,
					core: self.core.map_hooks(|h| Hooks {
						before_attempt: hook,
						after_attempt: h.after_attempt,
						before_wait: h.before_wait,
						before_retry: h.before_retry,
						types: PhantomData,
					}),
				}
			}

			/// Call `hook` after every attempt, successful or not, with its result, the [`Attempt`] and the
			/// [`Decision`] `eb` made.
			///
			/// This is the hook for logging and metrics: unlike [`before_wait`](Self::before_wait), it also sees the
			/// final attempt, whether that succeeded or failed. To collect a full history, push the attempt into a
			/// `Vec`. Calling `after_attempt` again replaces the previous hook.
			///
			/// ```
			/// use eb::{Decision, RetryPolicy};
			///
			/// let mut calls = 0;
			/// let mut history = Vec::new();
			/// let result = RetryPolicy::new()
			///     .retry_blocking(|| {
			///         calls += 1;
			///         if calls < 2 { Err("not yet") } else { Ok(calls) }
			///     })
			///     .after_attempt(|result, attempt, decision| {
			///         history.push((attempt.number, result.is_ok(), decision));
			///     })
			///     .sleep_with(|_| {})
			///     .run();
			/// assert_eq!(result.unwrap(), 2);
			/// assert!(matches!(history[0], (1, false, Decision::Retry { .. })));
			/// assert_eq!(history[1], (2, true, Decision::Succeeded));
			/// ```
			pub fn after_attempt<Q>(self, hook: Q) -> $Retry<B, F, T, E, S, P, Hooks<T, E, BA, Q, BW, BR>>
			where
				Q: FnMut(Result<&T, &E>, &Attempt, Decision),
			{
				$Retry {
					op: self.op,
					core: self.core.map_hooks(|h| Hooks {
						before_attempt: h.before_attempt,
						after_attempt: hook,
						before_wait: h.before_wait,
						before_retry: h.before_retry,
						types: PhantomData,
					}),
				}
			}

			/// Call `hook` just before every wait, with the error, the failed [`Attempt`] and the delay that follows.
			///
			/// It runs only once `eb` has decided to retry, so it is never called for the final failure or after a
			/// success. The time limit is checked again after the hook returns, so a slow hook can still cancel the
			/// retry. Calling `before_wait` again replaces the previous hook.
			///
			/// ```
			/// use eb::RetryPolicy;
			///
			/// let mut log = Vec::new();
			/// let _ = RetryPolicy::new()
			///     .retry_blocking(|| Err::<(), _>("unavailable"))
			///     .before_wait(|error, attempt, delay| {
			///         log.push(format!("attempt {} failed: {error}; waiting {delay:?}", attempt.number));
			///     })
			///     .sleep_with(|_| {})
			///     .run();
			/// // Three attempts, but only two waits.
			/// assert_eq!(log.len(), 2);
			/// ```
			pub fn before_wait<Q>(self, hook: Q) -> $Retry<B, F, T, E, S, P, Hooks<T, E, BA, AA, Q, BR>>
			where
				Q: FnMut(&E, &Attempt, Duration),
			{
				$Retry {
					op: self.op,
					core: self.core.map_hooks(|h| Hooks {
						before_attempt: h.before_attempt,
						after_attempt: h.after_attempt,
						before_wait: hook,
						before_retry: h.before_retry,
						types: PhantomData,
					}),
				}
			}

			/// Call `hook` just before every retry, after the wait, with the previous attempt's error and the number of
			/// the attempt about to start.
			///
			/// It runs after the final time-limit check, so a retry always follows.
			/// [`before_attempt`](Self::before_attempt) is called right after it. Calling `before_retry` again replaces
			/// the previous hook.
			///
			/// ```
			/// use eb::RetryPolicy;
			///
			/// let mut retries = Vec::new();
			/// let _ = RetryPolicy::new()
			///     .retry_blocking(|| Err::<(), _>("unavailable"))
			///     .before_retry(|previous, number| retries.push(format!("retry {number} after {previous}")))
			///     .sleep_with(|_| {})
			///     .run();
			/// assert_eq!(retries, ["retry 2 after unavailable", "retry 3 after unavailable"]);
			/// ```
			pub fn before_retry<Q>(self, hook: Q) -> $Retry<B, F, T, E, S, P, Hooks<T, E, BA, AA, BW, Q>>
			where
				Q: FnMut(&E, u32),
			{
				$Retry {
					op: self.op,
					core: self.core.map_hooks(|h| Hooks {
						before_attempt: h.before_attempt,
						after_attempt: h.after_attempt,
						before_wait: h.before_wait,
						before_retry: hook,
						types: PhantomData,
					}),
				}
			}

			/// Wait between attempts with `sleep` instead of the default.
			///
			/// For a [`BlockingRetry`], `sleep` is any `FnMut(Duration)` that blocks for that long; the default is
			/// [`std::thread::sleep`]. For an [`AsyncRetry`] or [`AsyncBorrowingRetry`], it is any function returning a
			/// future that completes after that long, such as `tokio::time::sleep`; with `eb`'s `tokio` feature, that
			/// is the default, and otherwise, `sleep_with` is required. See [Waiting between
			/// attempts](self#waiting-between-attempts).
			///
			/// `sleep` is never called after the final attempt. Passing a function that returns immediately, such as
			/// `|_| {}`, skips the waits, which keeps tests fast.
			///
			/// ```
			/// use eb::RetryPolicy;
			///
			/// let mut waits = Vec::new();
			/// let _ = RetryPolicy::new()
			///     .retry_blocking(|| Err::<(), _>("unavailable"))
			///     .sleep_with(|delay| waits.push(delay))
			///     .run();
			/// assert_eq!(waits.len(), 2);
			/// ```
			pub fn sleep_with<Q>(
				self,
				sleep: Q,
			) -> $Retry<B, F, T, E, Q, P, Hooks<T, E, BA, AA, BW, BR>> {
				$Retry {
					op: self.op,
					core: self.core.sleep_with(sleep),
				}
			}

			/// Make the strategy's random choices reproducible.
			///
			/// By default, each retry seeds its [`Random`] from the operating system, so two retries jitter
			/// differently. With the same seed and the same sequence of attempt outcomes, two retries choose the same
			/// delays. Delays from an [adaptive](crate::backoff::Exponential::adaptive) slot also depend on how long
			/// each attempt took, so they are only reproducible if those runtimes are.
			///
			/// This is meant for tests and simulations. The sequence for a given seed can change between `eb` releases;
			/// see [Reproducibility](crate::backoff::Random#reproducibility).
			///
			/// ```
			/// use eb::RetryPolicy;
			///
			/// let policy = RetryPolicy::new();
			/// let delays = |seed| {
			///     let mut delays = Vec::new();
			///     let _ = policy
			///         .retry_blocking(|| Err::<(), _>(()))
			///         .sleep_with(|delay| delays.push(delay))
			///         .seed(seed)
			///         .run();
			///     delays
			/// };
			/// assert_eq!(delays(42), delays(42));
			/// ```
			pub fn seed(mut self, seed: u64) -> Self {
				self.core.random = Random::seeded(seed);
				self
			}
		}
	};
}

builders!(BlockingRetry);
builders!(AsyncRetry);
builders!(AsyncBorrowingRetry);

// The state of one running retry.
struct State {
	start: Instant,
	number: u32,
}

impl State {
	fn new() -> Self {
		Self {
			start: Instant::now(),
			number: 1,
		}
	}
}

// What a runner should do after an attempt.
enum Next<T, E> {
	Done(Result<T, RetryError<E>>),
	Wait(Pending<E>),
}

// A retry that is waiting to start. The error is kept so it can be returned if the time limit runs out first.
struct Pending<E> {
	error: E,
	delay: Duration,
	last_runtime: Duration,
}

// The decision machine shared by every runner. Only the attempt and the wait differ between them.
impl<B, T, E, S, P, BA, AA, BW, BR> Core<B, T, E, S, P, Hooks<T, E, BA, AA, BW, BR>>
where
	B: Backoff,
	P: FnMut(&E) -> bool,
	BA: FnMut(u32),
	AA: FnMut(Result<&T, &E>, &Attempt, Decision),
	BW: FnMut(&E, &Attempt, Duration),
	BR: FnMut(&E, u32),
{
	fn begin(&mut self, state: &State) -> Instant {
		(self.hooks.before_attempt)(state.number);
		Instant::now()
	}

	fn finish(&mut self, state: &State, started: Instant, result: Result<T, E>) -> Next<T, E> {
		let attempt = Attempt::new(state.number, started.elapsed(), state.start.elapsed());
		let error = match result {
			Ok(value) => {
				(self.hooks.after_attempt)(Ok(&value), &attempt, Decision::Succeeded);
				return Next::Done(Ok(value));
			}
			Err(error) => error,
		};
		let delay = match self.decide(state, &attempt, &error) {
			Ok(delay) => delay,
			Err(reason) => {
				(self.hooks.after_attempt)(Err(&error), &attempt, Decision::Stop(reason));
				return Next::Done(Err(Self::give_up(state, error, attempt.runtime, reason)));
			}
		};
		(self.hooks.after_attempt)(Err(&error), &attempt, Decision::Retry { delay });
		if !self.out_of_time(state, delay) {
			(self.hooks.before_wait)(&error, &attempt, delay);
			if !self.out_of_time(state, delay) {
				return Next::Wait(Pending {
					error,
					delay,
					last_runtime: attempt.runtime,
				});
			}
		}
		Next::Done(Err(Self::give_up(
			state,
			error,
			attempt.runtime,
			StopReason::MaxElapsed,
		)))
	}

	fn decide(
		&mut self,
		state: &State,
		attempt: &Attempt,
		error: &E,
	) -> Result<Duration, StopReason> {
		if !(self.predicate)(error) {
			return Err(StopReason::NotRetryable);
		}
		if self
			.policy
			.max_attempts
			.is_some_and(|n| state.number >= n.get())
			|| state.number == u32::MAX
		{
			return Err(StopReason::MaxAttempts);
		}
		let Some(delay) = self.policy.backoff.next_delay(attempt, &mut self.random) else {
			return Err(StopReason::BackoffStopped);
		};
		if self.out_of_time(state, delay) {
			return Err(StopReason::MaxElapsed);
		}
		Ok(delay)
	}

	// Whether waiting `delay` and then starting another attempt would break the time limit.
	fn out_of_time(&self, state: &State, delay: Duration) -> bool {
		let elapsed = state.start.elapsed();
		self
			.policy
			.max_elapsed
			.is_some_and(|limit| elapsed >= limit || delay > limit.saturating_sub(elapsed))
	}

	// After the wait: check the time limit a last time, then announce the retry.
	fn resume(&mut self, state: &mut State, pending: Pending<E>) -> Result<(), RetryError<E>> {
		if self.out_of_time(state, Duration::ZERO) {
			return Err(Self::give_up(
				state,
				pending.error,
				pending.last_runtime,
				StopReason::MaxElapsed,
			));
		}
		state.number += 1;
		(self.hooks.before_retry)(&pending.error, state.number);
		Ok(())
	}

	fn give_up(state: &State, error: E, last_runtime: Duration, reason: StopReason) -> RetryError<E> {
		RetryError {
			error,
			attempts: state.number,
			elapsed: state.start.elapsed(),
			last_runtime,
			reason,
		}
	}
}

impl<B, F, T, E, S, P, BA, AA, BW, BR>
	BlockingRetry<B, F, T, E, S, P, Hooks<T, E, BA, AA, BW, BR>>
{
	/// Retry the blocking operation until it succeeds or retrying stops, waiting between attempts by blocking the
	/// thread.
	///
	/// The wait uses [`std::thread::sleep`] unless [`sleep_with`](Self::sleep_with) gave another function. This blocks
	/// the calling thread for the whole retry, waits included, so do not call it from async code; use
	/// [`RetryPolicy::retry_async`] there. See [The retry loop](self#the-retry-loop) for exactly what `run` does.
	///
	/// ```
	/// use eb::RetryPolicy;
	/// use core::time::Duration;
	///
	/// let mut calls = 0;
	/// let result = RetryPolicy::new()
	///     .constant_wait(Duration::from_millis(1))
	///     .retry_blocking(|| {
	///         calls += 1;
	///         if calls < 3 { Err("not yet") } else { Ok(calls) }
	///     })
	///     .run();
	/// assert_eq!(result.unwrap(), 3);
	/// ```
	///
	/// # Errors
	///
	/// When retrying stops, returns a [`RetryError`] with the last attempt's error. See [`StopReason`] for when that
	/// happens.
	pub fn run(self) -> Result<T, RetryError<E>>
	where
		B: Backoff,
		F: FnMut() -> Result<T, E>,
		S: BlockingSleep,
		P: FnMut(&E) -> bool,
		BA: FnMut(u32),
		AA: FnMut(Result<&T, &E>, &Attempt, Decision),
		BW: FnMut(&E, &Attempt, Duration),
		BR: FnMut(&E, u32),
	{
		let Self { mut op, mut core } = self;
		let mut state = State::new();
		loop {
			let started = core.begin(&state);
			let result = op();
			match core.finish(&state, started, result) {
				Next::Done(result) => return result,
				Next::Wait(pending) => {
					core.sleep.sleep(pending.delay);
					core.resume(&mut state, pending)?;
				}
			}
		}
	}
}

impl<B, F, T, E, S, P, BA, AA, BW, BR> AsyncRetry<B, F, T, E, S, P, Hooks<T, E, BA, AA, BW, BR>> {
	/// Retry the operation until it succeeds or retrying stops, waiting between attempts without blocking the thread.
	///
	/// The wait uses Tokio's timer with `eb`'s `tokio` feature, or the function given to
	/// [`sleep_with`](Self::sleep_with). See [The retry loop](self#the-retry-loop) for exactly what `run` does, and
	/// [Waiting between attempts](self#waiting-between-attempts) and [Async operations](self#async-operations) for
	/// other runtimes, cancellation, and when the returned future is `Send`.
	///
	/// ```
	/// use eb::RetryPolicy;
	/// use core::{future::ready, time::Duration};
	/// # let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
	/// # rt.block_on(async {
	/// let mut calls = 0;
	/// let result = RetryPolicy::new()
	///     .constant_wait(Duration::from_millis(1))
	///     .retry_async(|| {
	///         calls += 1;
	///         ready(if calls < 3 { Err("not yet") } else { Ok(calls) })
	///     })
	///     .sleep_with(tokio::time::sleep)
	///     .run()
	///     .await;
	/// assert_eq!(result.unwrap(), 3);
	/// # });
	/// ```
	///
	/// # Errors
	///
	/// When retrying stops, returns a [`RetryError`] with the last attempt's error. See [`StopReason`] for when that
	/// happens.
	///
	/// # Panics
	///
	/// With the `tokio` feature and no [`sleep_with`](Self::sleep_with), panics if a wait happens outside a Tokio
	/// runtime with the time driver enabled. `#[tokio::main]` and `#[tokio::test]` enable it; a runtime built by hand
	/// needs `enable_time` or `enable_all`.
	pub async fn run<Fut>(self) -> Result<T, RetryError<E>>
	where
		B: Backoff,
		F: FnMut() -> Fut,
		Fut: Future<Output = Result<T, E>>,
		S: AsyncSleep,
		P: FnMut(&E) -> bool,
		BA: FnMut(u32),
		AA: FnMut(Result<&T, &E>, &Attempt, Decision),
		BW: FnMut(&E, &Attempt, Duration),
		BR: FnMut(&E, u32),
	{
		let Self { mut op, mut core } = self;
		let mut state = State::new();
		loop {
			let started = core.begin(&state);
			let result = op().await;
			match core.finish(&state, started, result) {
				Next::Done(result) => return result,
				Next::Wait(pending) => {
					core.sleep.sleep(pending.delay).await;
					core.resume(&mut state, pending)?;
				}
			}
		}
	}
}

impl<B, F, T, E, S, P, BA, AA, BW, BR>
	AsyncBorrowingRetry<B, F, T, E, S, P, Hooks<T, E, BA, AA, BW, BR>>
{
	/// Retry the async closure until it succeeds or retrying stops, waiting between attempts without blocking the
	/// thread.
	///
	/// This behaves like [`AsyncRetry::run`], except that the closure's futures may borrow the closure's own variables.
	/// The returned future is only `Send` when the closure owns everything it uses, as an `async move` closure does;
	/// see [Async operations](self#async-operations).
	///
	/// ```
	/// use eb::RetryPolicy;
	/// use core::future::ready;
	/// # let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
	/// # rt.block_on(async {
	/// let mut log = Vec::new();
	/// let result = RetryPolicy::new()
	///     .retry_async_borrowing(async || {
	///         ready(()).await;
	///         log.push("attempt"); // Borrows `log` across the `.await` above.
	///         if log.len() < 2 { Err("not yet") } else { Ok(log.len()) }
	///     })
	///     .sleep_with(|_| ready(()))
	///     .run()
	///     .await;
	/// assert_eq!(result.unwrap(), 2);
	/// # });
	/// ```
	///
	/// # Errors
	///
	/// When retrying stops, returns a [`RetryError`] with the last attempt's error. See [`StopReason`] for when that
	/// happens.
	///
	/// # Panics
	///
	/// With the `tokio` feature and no [`sleep_with`](Self::sleep_with), panics if a wait happens outside a Tokio
	/// runtime with the time driver enabled. `#[tokio::main]` and `#[tokio::test]` enable it; a runtime built by hand
	/// needs `enable_time` or `enable_all`.
	pub async fn run(self) -> Result<T, RetryError<E>>
	where
		B: Backoff,
		F: AsyncFnMut() -> Result<T, E>,
		S: AsyncSleep,
		P: FnMut(&E) -> bool,
		BA: FnMut(u32),
		AA: FnMut(Result<&T, &E>, &Attempt, Decision),
		BW: FnMut(&E, &Attempt, Duration),
		BR: FnMut(&E, u32),
	{
		let Self { mut op, mut core } = self;
		let mut state = State::new();
		loop {
			let started = core.begin(&state);
			let result = op().await;
			match core.finish(&state, started, result) {
				Next::Done(result) => return result,
				Next::Wait(pending) => {
					core.sleep.sleep(pending.delay).await;
					core.resume(&mut state, pending)?;
				}
			}
		}
	}
}

/// Start a retry from the operation instead of the policy.
///
/// `op.retry_blocking(&policy)` is the same as `policy.retry_blocking(op)`; pick whichever reads better at the call
/// site. The trait is implemented for every closure and function that takes no arguments, so it only needs to be
/// imported.
///
/// There is no method for the closures that [`RetryPolicy::retry_async_borrowing`] takes; call that method on the
/// policy instead.
///
/// ```
/// use eb::{RetryPolicy, Retryable};
///
/// fn connect() -> Result<&'static str, &'static str> {
///     Ok("connected")
/// }
///
/// let policy = RetryPolicy::new();
/// assert_eq!(connect.retry_blocking(&policy).run().unwrap(), "connected");
/// ```
pub trait Retryable: Sized {
	/// The same as [`RetryPolicy::retry_blocking`] with this operation.
	fn retry_blocking<B: Backoff + Clone, T, E>(
		self,
		policy: &RetryPolicy<B>,
	) -> BlockingRetry<B, Self, T, E>
	where
		Self: FnMut() -> Result<T, E>,
	{
		policy.retry_blocking(self)
	}

	/// The same as [`RetryPolicy::retry_async`] with this operation.
	fn retry_async<B: Backoff + Clone, T, E, Fut>(
		self,
		policy: &RetryPolicy<B>,
	) -> AsyncRetry<B, Self, T, E>
	where
		Self: FnMut() -> Fut,
		Fut: Future<Output = Result<T, E>>,
	{
		policy.retry_async(self)
	}
}

impl<F: FnMut() -> R, R> Retryable for F {}

/// Without the `tokio` feature, an async retry needs `sleep_with` before `run`:
///
/// ```compile_fail
/// # async fn f() {
/// let _ = eb::RetryPolicy::new().retry_async(|| async { Ok::<_, ()>(()) }).run().await;
/// # }
/// ```
#[cfg(all(doctest, not(feature = "tokio")))]
pub struct AsyncRunNeedsSleepWithoutTokio;

#[cfg(test)]
mod tests {
	use super::*;
	use crate::backoff::{self, Exponential};
	use core::{
		cell::{Cell, RefCell},
		future::ready,
	};

	fn runtime() -> tokio::runtime::Runtime {
		tokio::runtime::Builder::new_current_thread()
			.enable_time()
			.build()
			.unwrap()
	}
	fn n(n: u32) -> NonZeroU32 {
		NonZeroU32::new(n).unwrap()
	}
	fn quick() -> RetryPolicy<Duration> {
		RetryPolicy::new().constant_wait(Duration::ZERO)
	}
	fn never() -> impl Backoff + Clone {
		backoff::from_fn(|_, _| None)
	}

	#[test]
	fn defaults_are_three_attempts_with_one_second_slots() {
		let mut delays = Vec::new();
		let error = RetryPolicy::default()
			.retry_blocking(|| Err::<(), _>("unavailable"))
			.sleep_with(|delay| delays.push(delay))
			.run()
			.unwrap_err();
		assert_eq!(error.attempts, 3);
		assert_eq!(error.reason, StopReason::MaxAttempts);
		assert_eq!(delays.len(), 2);
		assert!(delays[0] < Duration::from_secs(1));
		assert!(delays[1] < Duration::from_secs(3));
	}

	#[test]
	fn policy_reused_with_different_errors_and_owned_retry() {
		let p = quick();
		assert_eq!(
			p.retry_blocking(|| Err::<(), _>(7))
				.run()
				.unwrap_err()
				.error,
			7
		);
		assert_eq!(
			p.retry_blocking(|| Err::<(), _>("oops"))
				.run()
				.unwrap_err()
				.error,
			"oops"
		);
		let retry = {
			let p = quick();
			p.retry_blocking(|| Ok::<_, ()>(42))
		};
		assert_eq!(retry.run().unwrap(), 42);
	}

	#[test]
	fn limits_and_constant_wait() {
		let mut waits = Vec::new();
		let error = RetryPolicy::new()
			.constant_wait(Duration::from_millis(5))
			.max_attempts(n(4))
			.retry_blocking(|| Err::<(), _>(()))
			.sleep_with(|delay| waits.push(delay))
			.run()
			.unwrap_err();
		assert_eq!(error.attempts, 4);
		assert_eq!(waits, [Duration::from_millis(5); 3]);
		let error = quick()
			.max_attempts(n(1))
			.retry_blocking(|| Err::<(), _>(()))
			.run()
			.unwrap_err();
		assert_eq!((error.attempts, error.reason), (1, StopReason::MaxAttempts));
	}

	#[test]
	fn stop_reasons_and_precedence() {
		let reason = |policy: RetryPolicy<Duration>, retryable: bool| {
			let e = policy
				.retry_blocking(|| Err::<(), _>(7))
				.retry_while(|_| retryable)
				.run()
				.unwrap_err();
			(e.attempts, e.reason)
		};
		assert_eq!(reason(quick(), true), (3, StopReason::MaxAttempts));
		assert_eq!(
			reason(
				quick().max_attempts(n(1)).max_elapsed(Duration::ZERO),
				false
			),
			(1, StopReason::NotRetryable)
		);
		assert_eq!(
			reason(quick().max_elapsed(Duration::ZERO), true),
			(1, StopReason::MaxElapsed)
		);
		let stop = |policy: RetryPolicy<_>| {
			let e = policy.retry_blocking(|| Err::<(), _>(7)).run().unwrap_err();
			(e.attempts, e.reason)
		};
		assert_eq!(
			stop(RetryPolicy::new().unlimited().backoff(never())),
			(1, StopReason::BackoffStopped)
		);
		assert_eq!(
			stop(RetryPolicy::new().backoff(never()).max_attempts(n(1))),
			(1, StopReason::MaxAttempts)
		);
		assert_eq!(
			stop(
				RetryPolicy::new()
					.unlimited()
					.backoff(never())
					.max_elapsed(Duration::ZERO)
			),
			(1, StopReason::BackoffStopped)
		);
	}

	// The events expected when an operation fails twice and then succeeds, with every hook recording itself.
	fn expected_events() -> Vec<String> {
		let mut expected = Vec::new();
		for number in 1..=3 {
			expected.extend([format!("before_attempt {number}"), "op".into()]);
			if number < 3 {
				expected.extend([
					"predicate".into(),
					format!("after_attempt {number} Err Retry"),
					format!("before_wait {number}"),
					"sleep".into(),
					format!("before_retry {} after {number}", number + 1),
				]);
			}
		}
		expected.push("after_attempt 3 Ok Succeeded".into());
		expected
	}

	macro_rules! record_hooks {
		($retry:expr, $events:expr) => {
			$retry
				.retry_while(|_| {
					$events.borrow_mut().push("predicate".to_string());
					true
				})
				.before_attempt(|number| {
					$events
						.borrow_mut()
						.push(format!("before_attempt {number}"))
				})
				.after_attempt(|result, attempt, decision| {
					let result = if result.is_ok() { "Ok" } else { "Err" };
					let decision = match decision {
						Decision::Succeeded => "Succeeded",
						Decision::Retry { .. } => "Retry",
						_ => "Stop",
					};
					$events.borrow_mut().push(format!(
						"after_attempt {} {result} {decision}",
						attempt.number
					));
				})
				.before_wait(|error: &u32, attempt, delay| {
					assert_eq!((*error, delay), (attempt.number, Duration::ZERO));
					$events
						.borrow_mut()
						.push(format!("before_wait {}", attempt.number));
				})
				.before_retry(|error, number| {
					$events
						.borrow_mut()
						.push(format!("before_retry {number} after {error}"));
				})
		};
	}

	#[test]
	fn hooks_fire_in_order_for_every_runner() {
		let events = RefCell::new(Vec::new());
		let calls = Cell::new(0);
		let op = || {
			calls.set(calls.get() + 1);
			events.borrow_mut().push("op".to_string());
			if calls.get() < 3 {
				Err(calls.get())
			} else {
				Ok(calls.get())
			}
		};

		let result = record_hooks!(quick().retry_blocking(op), events)
			.sleep_with(|_| events.borrow_mut().push("sleep".to_string()))
			.run();
		assert_eq!(result.unwrap(), 3);
		assert_eq!(*events.borrow(), expected_events());

		events.borrow_mut().clear();
		calls.set(0);
		let result = runtime().block_on(
			record_hooks!(quick().retry_async(|| ready(op())), events)
				.sleep_with(|_| {
					events.borrow_mut().push("sleep".to_string());
					ready(())
				})
				.run(),
		);
		assert_eq!(result.unwrap(), 3);
		assert_eq!(*events.borrow(), expected_events());

		events.borrow_mut().clear();
		calls.set(0);
		let mut borrowed = 0;
		let result = runtime().block_on(
			record_hooks!(
				quick().retry_async_borrowing(async || {
					ready(()).await;
					borrowed += 1;
					op()
				}),
				events
			)
			.sleep_with(|_| {
				events.borrow_mut().push("sleep".to_string());
				ready(())
			})
			.run(),
		);
		assert_eq!(result.unwrap(), 3);
		assert_eq!(borrowed, 3);
		assert_eq!(*events.borrow(), expected_events());
	}

	#[test]
	fn final_and_rejected_failures_reach_after_attempt_but_never_wait() {
		for (retryable, decisions, waits) in [
			(
				true,
				vec![
					Decision::Retry {
						delay: Duration::ZERO,
					},
					Decision::Stop(StopReason::MaxAttempts),
				],
				1,
			),
			(false, vec![Decision::Stop(StopReason::NotRetryable)], 0),
		] {
			let mut seen = Vec::new();
			let (mut before_waits, mut sleeps, mut before_retries) = (0, 0, 0);
			let error = quick()
				.max_attempts(n(2))
				.retry_blocking(|| Err::<(), _>("fatal"))
				.retry_while(|_| retryable)
				.after_attempt(|_, _, decision| seen.push(decision))
				.before_wait(|_, _, _| before_waits += 1)
				.before_retry(|_, _| before_retries += 1)
				.sleep_with(|_| sleeps += 1)
				.run()
				.unwrap_err();
			assert_eq!(error.error, "fatal");
			assert_eq!(seen, decisions);
			assert_eq!(
				(before_waits, sleeps, before_retries),
				(waits, waits, waits)
			);
		}
	}

	#[test]
	fn success_runs_no_wait_hooks() {
		let waits = Cell::new(0);
		let mut seen = Vec::new();
		let value = quick()
			.retry_blocking(|| Ok::<_, ()>(42))
			.after_attempt(|result, attempt, decision| {
				seen.push((result.ok().copied(), attempt.number, decision));
			})
			.before_wait(|(), _, _| waits.set(waits.get() + 1))
			.sleep_with(|_| waits.set(waits.get() + 1))
			.run();
		assert_eq!(value.unwrap(), 42);
		assert_eq!(seen, [(Some(42), 1, Decision::Succeeded)]);
		assert_eq!(waits.get(), 0);
	}

	#[test]
	fn time_limit_rejects_wait_and_includes_runtime() {
		let mut sleeps = Vec::new();
		let e = RetryPolicy::new()
			.constant_wait(Duration::from_secs(1))
			.max_elapsed(Duration::from_millis(1))
			.retry_blocking(|| Err::<(), _>("last"))
			.sleep_with(|d| sleeps.push(d))
			.run()
			.unwrap_err();
		assert_eq!(e.reason, StopReason::MaxElapsed);
		assert_eq!(sleeps, []);
		let e = quick()
			.max_elapsed(Duration::from_millis(1))
			.retry_blocking(|| {
				std::thread::sleep(Duration::from_millis(2));
				Err::<(), _>(())
			})
			.run()
			.unwrap_err();
		assert_eq!(e.reason, StopReason::MaxElapsed);
		assert!(e.elapsed >= Duration::from_millis(2));
		assert!(e.last_runtime >= Duration::from_millis(2));
		assert_eq!(
			quick()
				.max_elapsed(Duration::ZERO)
				.retry_blocking(|| Ok::<_, ()>(9))
				.run()
				.unwrap(),
			9
		);
	}

	#[derive(Clone, Copy, PartialEq)]
	enum Slow {
		AfterAttempt,
		BeforeWait,
		Sleep,
	}

	// Each slow step uses up the 10 ms limit, so no second attempt may start.
	fn assert_cancelled(error: &RetryError<&str>, calls: u32, sleeps: u32, retries: u32, slow: Slow) {
		assert_eq!(calls, 1);
		assert_eq!(sleeps, u32::from(slow == Slow::Sleep));
		assert_eq!(retries, 0);
		assert_eq!(
			(error.error, error.attempts, error.reason),
			("retained", 1, StopReason::MaxElapsed)
		);
	}

	fn pause(active: bool) {
		if active {
			std::thread::sleep(Duration::from_millis(30));
		}
	}

	#[test]
	fn time_limit_rechecked_after_slow_hooks_and_sleep() {
		for slow in [Slow::AfterAttempt, Slow::BeforeWait, Slow::Sleep] {
			let (mut calls, mut sleeps, mut retries) = (0, 0, 0);
			let e = quick()
				.max_elapsed(Duration::from_millis(10))
				.retry_blocking(|| {
					calls += 1;
					if calls == 1 {
						Err("retained")
					} else {
						Ok(42)
					}
				})
				.after_attempt(|_, _, _| pause(slow == Slow::AfterAttempt))
				.before_wait(|_, _, _| pause(slow == Slow::BeforeWait))
				.before_retry(|_, _| retries += 1)
				.sleep_with(|_| {
					sleeps += 1;
					pause(slow == Slow::Sleep);
				})
				.run()
				.unwrap_err();
			assert_cancelled(&e, calls, sleeps, retries, slow);

			let (mut calls, mut sleeps, mut retries) = (0, 0, 0);
			let e = runtime()
				.block_on(
					quick()
						.max_elapsed(Duration::from_millis(10))
						.retry_async(|| {
							calls += 1;
							ready(if calls == 1 { Err("retained") } else { Ok(42) })
						})
						.after_attempt(|_, _, _| pause(slow == Slow::AfterAttempt))
						.before_wait(|_, _, _| pause(slow == Slow::BeforeWait))
						.before_retry(|_, _| retries += 1)
						.sleep_with(|_| {
							sleeps += 1;
							tokio::time::sleep(Duration::from_millis(if slow == Slow::Sleep {
								30
							} else {
								0
							}))
						})
						.run(),
				)
				.unwrap_err();
			assert_cancelled(&e, calls, sleeps, retries, slow);

			let (mut calls, mut sleeps, mut retries) = (0, 0, 0);
			let e = runtime()
				.block_on(
					quick()
						.max_elapsed(Duration::from_millis(10))
						.retry_async_borrowing(async || {
							calls += 1;
							if calls == 1 {
								Err("retained")
							} else {
								Ok(42)
							}
						})
						.after_attempt(|_, _, _| pause(slow == Slow::AfterAttempt))
						.before_wait(|_, _, _| pause(slow == Slow::BeforeWait))
						.before_retry(|_, _| retries += 1)
						.sleep_with(|_| {
							sleeps += 1;
							tokio::time::sleep(Duration::from_millis(if slow == Slow::Sleep {
								30
							} else {
								0
							}))
						})
						.run(),
				)
				.unwrap_err();
			assert_cancelled(&e, calls, sleeps, retries, slow);
		}
	}

	#[test]
	fn retryable_extension_matches_policy_methods() {
		let p = quick();
		let mut calls = 0;
		let blocking = (|| {
			calls += 1;
			if calls < 3 {
				Err(())
			} else {
				Ok(42)
			}
		})
		.retry_blocking(&p)
		.run();
		assert_eq!(blocking.unwrap(), 42);
		let mut calls = 0;
		let future = (|| {
			calls += 1;
			ready(if calls < 3 { Err(()) } else { Ok(42) })
		})
		.retry_async(&p)
		.sleep_with(|_| ready(()))
		.run();
		assert_eq!(runtime().block_on(future).unwrap(), 42);
	}

	#[test]
	fn unlimited_removes_attempt_limit_and_attempt_numbers_cannot_overflow() {
		let p = quick().unlimited();
		let mut calls = 0;
		let result = p
			.retry_blocking(|| {
				calls += 1;
				if calls < 5 {
					Err(())
				} else {
					Ok(calls)
				}
			})
			.run();
		assert_eq!(result.unwrap(), 5);
		let mut retry = p.retry_blocking(|| Err::<(), _>(()));
		let state = State {
			start: Instant::now(),
			number: u32::MAX,
		};
		let Next::Done(Err(error)) = retry.core.finish(&state, Instant::now(), Err(())) else {
			panic!("expected the retry to stop");
		};
		assert_eq!(
			(error.reason, error.attempts),
			(StopReason::MaxAttempts, u32::MAX)
		);
	}

	#[test]
	fn async_future_is_send() {
		fn assert_send<T: Send>(_: &T) {}
		let future = quick()
			.retry_async(|| ready(Err::<(), _>(())))
			.sleep_with(|_| ready(()))
			.run();
		assert_send(&future);
		assert_eq!(runtime().block_on(future).unwrap_err().attempts, 3);
	}

	#[test]
	fn adaptive_state_and_seeded_random_are_per_retry() {
		let p = RetryPolicy::new().backoff(Exponential::adaptive());
		for _ in 0..2 {
			let mut delays = Vec::new();
			let e = p
				.retry_blocking(|| Err::<(), _>(7))
				.seed(42)
				.sleep_with(|d| delays.push(d))
				.run();
			assert_eq!(e.unwrap_err().error, 7);
			assert_eq!(delays.len(), 2);
		}
		// The configured policy is untouched even after both adaptive retries.
		let mut original = p.backoff.clone();
		let mut fresh = Exponential::adaptive();
		let attempt = Attempt::new(3, Duration::from_secs(2), Duration::ZERO);
		assert_eq!(
			original.next_delay(&attempt, &mut Random::seeded(1)),
			fresh.next_delay(&attempt, &mut Random::seeded(1))
		);
	}

	#[test]
	fn error_display_and_source() {
		let e = quick()
			.retry_blocking(|| Err::<(), _>(std::io::Error::other("failure")))
			.run()
			.unwrap_err();
		assert_eq!(
			e.to_string(),
			"gave up after 3 attempts because the attempt limit was reached: failure"
		);
		assert_eq!(e.source().unwrap().to_string(), "failure");
		let e = quick()
			.retry_blocking(|| Err::<(), _>("no"))
			.retry_while(|_| false)
			.run()
			.unwrap_err();
		assert_eq!(
			e.to_string(),
			"gave up after 1 attempt because the error was not retryable: no"
		);
		assert_eq!(
			StopReason::MaxElapsed.to_string(),
			"the time limit was reached"
		);
		assert_eq!(
			StopReason::BackoffStopped.to_string(),
			"the backoff strategy stopped retrying"
		);
	}

	#[cfg(feature = "tokio")]
	#[test]
	fn tokio_is_the_default_async_sleep() {
		let mut calls = 0;
		let value = runtime().block_on(
			quick()
				.retry_async_borrowing(async || {
					calls += 1;
					tokio::time::sleep(Duration::ZERO).await;
					if calls < 3 {
						Err(())
					} else {
						Ok(calls)
					}
				})
				.run(),
		);
		assert_eq!(value.unwrap(), 3);
		let error = runtime()
			.block_on(quick().retry_async(|| ready(Err::<(), _>(()))).run())
			.unwrap_err();
		assert_eq!(error.attempts, 3);
	}
}
