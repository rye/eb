//! Backoff strategies: how long to wait between attempts.

use core::{fmt, time::Duration};
use rand::{rngs::SmallRng, Rng, RngExt, SeedableRng};

/// What happened during one attempt.
///
/// The code that runs the attempts builds an `Attempt` after each failure and passes it to [`Backoff::next_delay`]. All
/// three fields are meant to be measured with [`std::time::Instant`], not estimated.
///
/// The struct is `#[non_exhaustive]`: read its fields directly, but build one with [`Attempt::new`], which is mainly
/// useful for unit testing a custom [`Backoff`] without running a real operation.
///
/// # Example
///
/// ```
/// use eb::backoff::Attempt;
/// use core::time::Duration;
///
/// // The second attempt failed after 250 ms; 1.5 s have passed since the first attempt started, including the wait
/// // between them.
/// let failed = Attempt::new(2, Duration::from_millis(250), Duration::from_millis(1500));
/// assert_eq!(failed.number, 2);
/// ```
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Attempt {
	/// Which attempt this was, counting from one for the initial attempt.
	///
	/// After a failure, this is also the number of failures so far in the run, so a strategy can use it directly as the
	/// backoff exponent.
	pub number: u32,
	/// How long this attempt ran: from just before the operation was called until it returned. For an async operation,
	/// this includes all time spent awaiting its future. It never includes a wait between attempts.
	pub runtime: Duration,
	/// Wall-clock time from the start of the first attempt to the end of this one, including every earlier attempt and
	/// wait.
	pub elapsed: Duration,
}

impl Attempt {
	/// Describe an attempt.
	///
	/// See the field documentation for what each argument means. No relationship between the arguments is checked, so a
	/// test can describe any situation, even an impossible one, such as attempt number zero.
	#[must_use]
	pub const fn new(number: u32, runtime: Duration, elapsed: Duration) -> Self {
		Self {
			number,
			runtime,
			elapsed,
		}
	}
}

/// A source of random numbers for backoff strategies.
///
/// The code that runs the attempts owns one `Random` and lends it to [`Backoff::next_delay`] after every failure. A
/// strategy draws its jitter from it instead of from a random number generator of its own, so seeding it with
/// [`Random::seeded`] makes the strategy's delays reproducible as well.
///
/// The generator is fast and statistically sound for jitter, but it is **not** cryptographically secure. Do not use it
/// for secrets, tokens or anything an attacker should not be able to predict.
///
/// # Reproducibility
///
/// [`Random::seeded`] gives the same sequence every time within one version of `eb`. The algorithm behind it is an
/// implementation detail and may change in any release, including a patch release, so do not store expected values that
/// must survive an upgrade.
///
/// # Example
///
/// ```
/// use eb::backoff::Random;
///
/// let mut a = Random::seeded(7);
/// let mut b = Random::seeded(7);
/// assert_eq!(a.next_u64(), b.next_u64());
///
/// let fraction = a.unit();
/// assert!((0.0..1.0).contains(&fraction));
/// assert!(a.up_to(3) <= 3);
/// ```
#[derive(Clone)]
pub struct Random(SmallRng);

impl Random {
	/// Create a generator seeded from the operating system's entropy source.
	///
	/// # Panics
	///
	/// Panics if the operating system cannot provide entropy, which on mainstream platforms indicates a broken system
	/// rather than a recoverable error.
	#[must_use]
	pub fn new() -> Self {
		Self(SmallRng::from_rng(&mut rand::rng()))
	}

	/// Create a generator whose sequence is fully determined by `seed`.
	///
	/// Use it for tests and simulations. See [Reproducibility](Random#reproducibility) for how stable the sequence is.
	#[must_use]
	pub fn seeded(seed: u64) -> Self {
		Self(SmallRng::seed_from_u64(seed))
	}

	/// Return 64 uniformly distributed random bits.
	pub fn next_u64(&mut self) -> u64 {
		self.0.next_u64()
	}

	/// Return a number drawn uniformly from the half-open interval `[0, 1)`.
	///
	/// Multiply it by a window length to get continuous jitter.
	pub fn unit(&mut self) -> f64 {
		self.0.random()
	}

	/// Return an integer drawn uniformly from `0..=max`, **including** `max`.
	///
	/// Every value in the range is equally likely; there is no modulo bias. Use it to pick a whole number of slots.
	pub fn up_to(&mut self, max: u64) -> u64 {
		self.0.random_range(0..=max)
	}
}

impl Default for Random {
	/// Same as [`Random::new`].
	fn default() -> Self {
		Self::new()
	}
}

impl fmt::Debug for Random {
	// The generator state is deliberately not printed.
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("Random").finish_non_exhaustive()
	}
}

/// A strategy that decides how long to wait before each retry, or that no retry should happen.
///
/// The code that runs the attempts calls [`next_delay`](Backoff::next_delay) once for each failed attempt it would
/// otherwise retry, waits for the delay it returns, and stops retrying when it returns `None`. Limits on the number of
/// attempts or the total time are its business, so a strategy does not need to know about them.
///
/// Implementations provided by `eb`:
///
/// - [`Duration`]: the same delay every time; never stops on its own.
///
/// # State
///
/// A strategy may keep state between calls, for example to measure the operation. To start over for a new operation,
/// clone a fresh strategy rather than reusing one that has seen failures. That only works if `Clone` makes an
/// independent copy: a strategy that keeps its history behind an `Arc<Mutex<_>>` would share it across every clone.
///
/// # Randomness
///
/// Use the provided [`Random`] for any jitter, rather than a generator of your own, so that seeding it makes your
/// strategy reproducible.
///
/// # Examples
///
/// A [`Duration`] is a strategy on its own:
///
/// ```
/// use eb::backoff::{Attempt, Backoff, Random};
/// use core::time::Duration;
///
/// let mut strategy = Duration::from_millis(100);
/// let failed = Attempt::new(1, Duration::from_millis(5), Duration::from_millis(5));
/// assert_eq!(strategy.next_delay(&failed, &mut Random::new()), Some(Duration::from_millis(100)));
/// ```
///
/// A custom strategy that waits a random 0–100 ms and stops after the third failure:
///
/// ```
/// use eb::backoff::{Attempt, Backoff, Random};
/// use core::time::Duration;
///
/// #[derive(Clone)]
/// struct UpToThreeFailures;
///
/// impl Backoff for UpToThreeFailures {
///     fn next_delay(&mut self, failed: &Attempt, random: &mut Random) -> Option<Duration> {
///         (failed.number < 3).then(|| Duration::from_millis(random.up_to(100)))
///     }
/// }
///
/// let mut random = Random::seeded(1);
/// let failure = |number| Attempt::new(number, Duration::ZERO, Duration::ZERO);
/// assert!(UpToThreeFailures.next_delay(&failure(2), &mut random).is_some());
/// assert_eq!(UpToThreeFailures.next_delay(&failure(3), &mut random), None);
/// ```
pub trait Backoff {
	/// Return how long to wait after `failed` before the next attempt, or `None` to stop retrying.
	///
	/// Returning `None` stops retrying, keeping the failed attempt's error. `Some(Duration::ZERO)` retries immediately.
	fn next_delay(&mut self, failed: &Attempt, random: &mut Random) -> Option<Duration>;
}

/// Wait the same amount of time after every failure, and never stop.
///
/// Pair it with an attempt or time limit, or it retries forever. A zero duration retries immediately, which is handy in
/// tests.
impl Backoff for Duration {
	fn next_delay(&mut self, _: &Attempt, _: &mut Random) -> Option<Duration> {
		Some(*self)
	}
}

/// Compute the delay in accordance with the exponential backoff algorithm.
///
/// Uses the `distribution` and `attempts_so_far` values to compute the number of `slot_time`'s
/// that should be delayed for, and returns a new `Duration` with that value.
///
/// This is _not_ the "truncated" version.  If `attempts_so_far` is particularly large, the
/// resulting duration can be _very_ long.  For example, for `attempts_so_far == 20`, a maximum of
/// `2^20 - 1` times the `slot_time` would be taken.  Note that the practical limit of `i32::MAX`
/// is used as a stopping point.
///
/// It is recommended, if the algorithm should be biased towards retrying sooner, to use a
/// left-skewed distribution.
pub fn wait_size<D: rand::distr::Distribution<f32>, R: rand::Rng>(
	slot_time: &Duration,
	attempts_so_far: u32,
	rng: &mut R,
	distribution: &D,
) -> Duration {
	wait_size_truncated(
		slot_time,
		attempts_so_far,
		i32::MAX as u32,
		rng,
		distribution,
	)
}

/// Compute the delay in accordance with the exponential backoff algorithm.
///
/// Uses the `distribution` and `attempts_so_far` values to compute the number of `slot_time`'s
/// that should be delayed for, and returns a new `Duration` with that value.
///
/// This is the "truncated" version of the exponential backoff computation function, and prevents
/// the exponentiation from continuing to a very large number.  A constant like `10` would prevent
/// more than `1023` instances of the `slot_time` from being used.
///
/// It is recommended, if the algorithm should be biased towards retrying sooner, to use a
/// left-skewed distribution.
pub fn wait_size_truncated<D: rand::distr::Distribution<f32>, R: rand::Rng>(
	slot_time: &Duration,
	attempts_so_far: u32,
	exponent_max: u32,
	rng: &mut R,
	distribution: &D,
) -> Duration {
	let attempts_so_far: i32 = attempts_so_far.clamp(0_u32, exponent_max) as i32;
	let position = distribution.sample(rng);
	let max = 2_f32.powi(attempts_so_far) - 1.0_f32;
	slot_time.mul_f32(position * max)
}

#[cfg(test)]
mod tests {
	use super::*;

	mod test_distribution {
		pub(super) struct Always1 {}

		impl rand::distr::Distribution<f32> for Always1 {
			fn sample<R: rand::Rng + ?Sized>(&self, _: &mut R) -> f32 {
				1.0
			}
		}
	}

	#[test]
	fn attempts_0_wait_size_0() {
		let distribution = test_distribution::Always1 {};
		let mut rng = rand::rng();

		let slot_time = Duration::new(1, 0);

		assert_eq!(
			wait_size(&slot_time, 0_u32, &mut rng, &distribution),
			Duration::new(0, 0)
		);
	}

	#[test]
	fn attempts_1_wait_size_1() {
		let distribution = test_distribution::Always1 {};
		let mut rng = rand::rng();

		let slot_time = Duration::new(1, 0);

		assert_eq!(
			wait_size(&slot_time, 1_u32, &mut rng, &distribution),
			Duration::new(1, 0)
		);
	}

	#[test]
	fn attempts_2_wait_size_3() {
		let distribution = test_distribution::Always1 {};
		let mut rng = rand::rng();

		let slot_time = Duration::new(1, 0);

		assert_eq!(
			wait_size(&slot_time, 2_u32, &mut rng, &distribution),
			Duration::new(3, 0)
		);
	}

	#[test]
	fn attempts_3_wait_size_7() {
		let distribution = test_distribution::Always1 {};
		let mut rng = rand::rng();

		let slot_time = Duration::new(1, 0);

		assert_eq!(
			wait_size(&slot_time, 3_u32, &mut rng, &distribution),
			Duration::new(7, 0)
		);
	}

	#[test]
	fn seeded_random_is_reproducible_and_in_range() {
		let (mut a, mut b) = (Random::seeded(5), Random::seeded(5));
		for _ in 0..100 {
			assert_eq!(a.next_u64(), b.next_u64());
			let unit = a.unit();
			assert!((0.0..1.0).contains(&unit));
			assert_eq!(unit.to_bits(), b.unit().to_bits());
			let slots = a.up_to(2);
			assert!(slots <= 2);
			assert_eq!(slots, b.up_to(2));
		}
		assert_eq!(Random::seeded(0).up_to(0), 0);
		assert_eq!(format!("{a:?}"), "Random { .. }");
	}
}
