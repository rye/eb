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
	/// Multiply it by a window length to get continuous jitter, as [`Jitter::Continuous`] does.
	pub fn unit(&mut self) -> f64 {
		self.0.random()
	}

	/// Return an integer drawn uniformly from `0..=max`, **including** `max`.
	///
	/// Every value in the range is equally likely; there is no modulo bias. [`Jitter::Discrete`] uses it to pick a
	/// whole number of slots.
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
/// - [`Exponential`]: randomized exponential backoff.
///
/// - [`Duration`]: the same delay every time; never stops on its own.
///
/// - [`FromFn`]: any closure, made with [`from_fn`].
///
/// - [`BetweenStarts`]: an adapter, made with [`BackoffExt::between_starts`], that measures delays from the start of
///   the failed attempt instead of its end.
///
/// # State
///
/// A strategy may keep state between calls; [`Exponential::adaptive`] does when it measures its slot. To start over for
/// a new operation, clone a fresh strategy rather than reusing one that has seen failures. That only works if `Clone`
/// makes an independent copy: a strategy that keeps its history behind an `Arc<Mutex<_>>` would share it across every
/// clone.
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
///
/// For one-off strategies, [`from_fn`] avoids writing a type.
pub trait Backoff {
	/// Return how long to wait after `failed` before the next attempt, or `None` to stop retrying.
	///
	/// Returning `None` stops retrying, keeping the failed attempt's error. `Some(Duration::ZERO)` retries immediately.
	fn next_delay(&mut self, failed: &Attempt, random: &mut Random) -> Option<Duration>;
}

// Where an `Exponential` gets its slot from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
	Fixed(Duration),
	Adaptive,
}

/// How [`Exponential`] picks a delay inside its window.
///
/// After failure `n`, the window is `W = slot * (2^k - 1)`, where `k = min(n, max_exponent)`. Both modes have the same
/// mean, `W / 2`, so they spread retries out equally on average. They differ in shape: continuous jitter can choose any
/// delay in the window, while discrete jitter chooses a whole number of slots.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Jitter {
	/// Any delay in `[0, W)`, uniformly, rounded to the nearest nanosecond.
	///
	/// This is the default. It spreads competing clients out most evenly.
	#[default]
	Continuous,
	/// A whole number of slots chosen uniformly from `0..=2^k - 1`, so the delay is one of `0, slot, 2 * slot, ..., W`.
	///
	/// This is the rule from IEEE 802.3 (Ethernet). Note that it can wait exactly zero: after the first failure, there
	/// is a one-in-two chance of retrying immediately.
	Discrete,
}

/// Exponential backoff with random jitter.
///
/// After failure `n`, it picks a random delay from a window of `slot * (2^k - 1)`, where `k = min(n, max_exponent)`, so
/// the window roughly doubles with every failure, until the exponent `k` reaches `max_exponent` (10 by default). With
/// the defaults and a one-second slot, the window is 1 s after the first failure, 3 s after the second, 7 s after the
/// third, and so on up to 1023 s (about 17 minutes) from the tenth failure onward. The average delay is half the
/// window.
///
/// The _slot_ is the unit of time the window is measured in. It comes from one of two places:
///
/// - [`Exponential::new`] uses a fixed slot. Pick a duration on the scale of how long the failing resource usually
///   takes to recover.
///
/// - [`Exponential::adaptive`] measures it: the slot is the mean runtime of every failed attempt so far. A command
///   that fails after a minute then waits on the scale of minutes, while one that fails in a millisecond retries
///   quickly.
///
/// # Configuration
///
/// | Setting | Default | Builder |
/// | --- | --- | --- |
/// | Slot | fixed, one second | [`new`](Self::new), [`adaptive`](Self::adaptive) |
/// | Smallest slot | none | [`min_slot`](Self::min_slot) |
/// | Jitter | [`Jitter::Continuous`] | [`jitter`](Self::jitter) |
/// | Largest exponent | 10 | [`max_exponent`](Self::max_exponent) |
/// | Largest delay | none | [`max_delay`](Self::max_delay) |
///
/// The exponent cap stops the window from growing, but the window is still proportional to the slot. With an
/// [adaptive](Self::adaptive) slot that grows, the delay keeps growing too; consider setting
/// [`max_delay`](Self::max_delay) if you need a firm bound on any one wait.
///
/// This strategy never stops on its own. Pair it with a limit on the number of attempts or on the total time.
///
/// # Example
///
/// ```
/// use eb::backoff::{Attempt, Backoff, Exponential, Random};
/// use core::time::Duration;
///
/// // 100 ms slots; windows stop growing after 6 failures (6.3 s), and no single wait is longer than 2 s.
/// let mut strategy = Exponential::new(Duration::from_millis(100))
///     .max_exponent(6)
///     .max_delay(Duration::from_secs(2));
///
/// let third = Attempt::new(3, Duration::ZERO, Duration::ZERO);
/// let delay = strategy.next_delay(&third, &mut Random::new()).unwrap();
/// assert!(delay < Duration::from_millis(700));
/// ```
#[derive(Clone, Debug)]
#[must_use]
pub struct Exponential {
	slot: Slot,
	min_slot: Duration,
	max_exponent: u32,
	jitter: Jitter,
	max_delay: Option<Duration>,
	mean: f64,
	samples: f64,
}

impl Default for Exponential {
	/// One-second fixed slots with all other settings at their defaults.
	fn default() -> Self {
		Self::new(Duration::from_secs(1))
	}
}

impl Exponential {
	fn with_slot(slot: Slot) -> Self {
		Self {
			slot,
			min_slot: Duration::ZERO,
			max_exponent: 10,
			jitter: Jitter::Continuous,
			max_delay: None,
			mean: 0.0,
			samples: 0.0,
		}
	}

	/// Create a strategy with a fixed `slot`, continuous jitter, a largest exponent of 10 and no largest delay.
	///
	/// A zero slot makes every delay zero.
	pub fn new(slot: Duration) -> Self {
		Self::with_slot(Slot::Fixed(slot))
	}

	/// Create a strategy whose slot is measured: the mean runtime of every failed attempt so far, including the one
	/// that just failed.
	///
	/// Waits are not counted. The measurements live in the strategy, so start each new operation from a fresh clone.
	/// Very fast failures make for a very small slot, and so very frequent retries; set [`min_slot`](Self::min_slot)
	/// to prevent that.
	///
	/// ```
	/// use eb::backoff::{Attempt, Backoff, Exponential, Random};
	/// use core::time::Duration;
	///
	/// // Scale waits to the operation, but never use a slot shorter than 50 ms.
	/// let mut strategy = Exponential::adaptive().min_slot(Duration::from_millis(50));
	///
	/// // A failure after 2 ms would make a 2 ms slot; the floor raises it to 50 ms.
	/// let fast = Attempt::new(1, Duration::from_millis(2), Duration::from_millis(2));
	/// assert!(strategy.next_delay(&fast, &mut Random::new()).unwrap() < Duration::from_millis(50));
	/// ```
	pub fn adaptive() -> Self {
		Self::with_slot(Slot::Adaptive)
	}

	/// Never use a slot shorter than `min`.
	///
	/// This matters mostly for [adaptive](Self::adaptive) slots, which would otherwise shrink with fast failures. With
	/// a fixed slot, the larger of the two is used. It bounds the slot, not the delay: with jitter, a delay can still
	/// be anything from zero up to the window.
	pub fn min_slot(mut self, min: Duration) -> Self {
		self.min_slot = min;
		self
	}

	/// Stop growing the window after `max` failures.
	///
	/// From failure `max` onward, the window stays at `slot * (2^max - 1)`. The default is 10, as in Ethernet. Zero
	/// makes every delay zero.
	///
	/// Values above 52 are treated as 52, the largest exponent for which `2^max - 1` is exact in an `f64`. Even then, a
	/// window too large for [`Duration`] saturates at [`Duration::MAX`] instead of panicking.
	pub fn max_exponent(mut self, max: u32) -> Self {
		self.max_exponent = max.min(52);
		self
	}

	/// Choose how a delay is picked within the window. The default is [`Jitter::Continuous`].
	pub fn jitter(mut self, jitter: Jitter) -> Self {
		self.jitter = jitter;
		self
	}

	/// Never wait longer than `delay` at once.
	///
	/// The limit applies to the delay **after** jitter: a random draw longer than `delay` becomes exactly `delay`. When
	/// the window is much larger than the limit, most delays will therefore equal the limit, rather than being spread
	/// uniformly below it.
	pub fn max_delay(mut self, delay: Duration) -> Self {
		self.max_delay = Some(delay);
		self
	}

	/// The Ethernet (IEEE 802.3) backoff rule with the given fixed slot: discrete jitter and a largest exponent of 10.
	///
	/// Ethernet also gives up after sixteen attempts in total. That limit is not part of the strategy, so enforce it
	/// wherever attempts are counted.
	///
	/// ```
	/// use eb::backoff::{Attempt, Backoff, Exponential, Random};
	/// use core::time::Duration;
	///
	/// let slot = Duration::from_nanos(51_200);
	/// let mut strategy = Exponential::ieee_802_3(slot);
	/// let first = Attempt::new(1, Duration::ZERO, Duration::ZERO);
	/// let delay = strategy.next_delay(&first, &mut Random::new()).unwrap();
	/// assert!(delay == Duration::ZERO || delay == slot);
	/// ```
	pub fn ieee_802_3(slot: Duration) -> Self {
		Self::new(slot).jitter(Jitter::Discrete)
	}
}

impl Backoff for Exponential {
	// Both integer casts are exact because the exponent is clamped to 52.
	#[allow(clippy::cast_precision_loss)]
	fn next_delay(&mut self, failed: &Attempt, random: &mut Random) -> Option<Duration> {
		let slot = match self.slot {
			Slot::Fixed(slot) => slot.as_secs_f64(),
			Slot::Adaptive => {
				self.samples += 1.0;
				self.mean += (failed.runtime.as_secs_f64() - self.mean) / self.samples;
				self.mean
			}
		}
		.max(self.min_slot.as_secs_f64());
		let k = failed.number.min(self.max_exponent);
		let slots = (1_u64 << k) - 1;
		let multiplier = match self.jitter {
			Jitter::Continuous => random.unit() * slots as f64,
			Jitter::Discrete => random.up_to(slots) as f64,
		};
		let cap = self.max_delay.unwrap_or(Duration::MAX);
		let seconds = slot * multiplier;
		Some(if seconds >= cap.as_secs_f64() {
			cap
		} else {
			Duration::try_from_secs_f64(seconds).unwrap_or(cap).min(cap)
		})
	}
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

/// Make a strategy from a closure.
///
/// The closure receives the failed [`Attempt`] and the [`Random`] generator, and returns the delay or `None` to stop,
/// exactly like [`Backoff::next_delay`]. This is the closure counterpart of implementing [`Backoff`] for a type, in the
/// same spirit as [`core::iter::from_fn`].
///
/// [`FromFn`] is `Clone` when the closure is, which closures are when everything they capture is. Each clone then has
/// its own copy of any state captured by value (`move`).
///
/// ```
/// use eb::backoff::{self, Attempt, Backoff, Random};
/// use core::time::Duration;
///
/// // 10 ms, 20 ms, 30 ms, ..., giving up after the fifth failure.
/// let mut linear = backoff::from_fn(|failed, _random| {
///     (failed.number < 5).then(|| Duration::from_millis(10) * failed.number)
/// });
///
/// let failure = |number| Attempt::new(number, Duration::ZERO, Duration::ZERO);
/// assert_eq!(linear.next_delay(&failure(2), &mut Random::new()), Some(Duration::from_millis(20)));
/// assert_eq!(linear.next_delay(&failure(5), &mut Random::new()), None);
/// ```
pub fn from_fn<F>(next_delay: F) -> FromFn<F>
where
	F: FnMut(&Attempt, &mut Random) -> Option<Duration>,
{
	FromFn(next_delay)
}

/// A strategy made from a closure by [`from_fn`].
#[derive(Clone)]
pub struct FromFn<F>(F);

impl<F> fmt::Debug for FromFn<F> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("FromFn").finish_non_exhaustive()
	}
}

impl<F> Backoff for FromFn<F>
where
	F: FnMut(&Attempt, &mut Random) -> Option<Duration>,
{
	fn next_delay(&mut self, failed: &Attempt, random: &mut Random) -> Option<Duration> {
		(self.0)(failed, random)
	}
}

/// A strategy adapter that measures each delay from the start of the failed attempt rather than its end.
///
/// Made with [`BackoffExt::between_starts`] or [`BackoffExt::between_starts_if`]. When enabled, it subtracts the failed
/// attempt's [runtime](Attempt::runtime) from the inner strategy's delay, stopping at zero. An attempt that ran longer
/// than the delay is followed immediately by the next one. When the inner strategy returns `None`, so does this
/// adapter.
#[derive(Clone, Debug)]
pub struct BetweenStarts<B> {
	inner: B,
	enabled: bool,
}

/// Adapters available on every [`Backoff`] strategy.
///
/// This trait is implemented for every sized `Backoff`; import it to use its methods.
pub trait BackoffExt: Backoff + Sized {
	/// Measure delays from the start of each failed attempt, so that attempts _start_ at roughly the chosen interval.
	///
	/// For example, with a constant 10-second delay and an operation that takes 3 seconds to fail, `eb` waits 7
	/// seconds, so attempts start 10 seconds apart:
	///
	/// ```
	/// use eb::backoff::{Attempt, Backoff, BackoffExt, Random};
	/// use core::time::Duration;
	///
	/// let mut strategy = Duration::from_secs(10).between_starts();
	/// let failed = Attempt::new(1, Duration::from_secs(3), Duration::from_secs(3));
	/// assert_eq!(strategy.next_delay(&failed, &mut Random::seeded(0)), Some(Duration::from_secs(7)));
	/// ```
	fn between_starts(self) -> BetweenStarts<Self> {
		self.between_starts_if(true)
	}

	/// Like [`between_starts`](Self::between_starts), but only when `enabled` is true; otherwise, the inner strategy's
	/// delays pass through unchanged.
	///
	/// This keeps the strategy's type the same either way, which is convenient when the choice comes from configuration
	/// or a command-line flag.
	fn between_starts_if(self, enabled: bool) -> BetweenStarts<Self> {
		BetweenStarts {
			inner: self,
			enabled,
		}
	}
}

impl<B: Backoff> BackoffExt for B {}

impl<B: Backoff> Backoff for BetweenStarts<B> {
	fn next_delay(&mut self, failed: &Attempt, random: &mut Random) -> Option<Duration> {
		self.inner.next_delay(failed, random).map(|d| {
			if self.enabled {
				d.saturating_sub(failed.runtime)
			} else {
				d
			}
		})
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
	fn attempt(number: u32, seconds: u64) -> Attempt {
		Attempt::new(number, Duration::from_secs(seconds), Duration::ZERO)
	}
	#[test]
	fn continuous_matches_seeded_uniform_window() {
		let mut random = Random::seeded(42);
		let mut expected_random = random.clone();
		let mut b = Exponential::new(Duration::from_secs(2));
		for n in 1..20 {
			let expected =
				Duration::from_secs_f64(expected_random.unit() * 2.0 * f64::from((1_u32 << n.min(10)) - 1));
			assert_eq!(b.next_delay(&attempt(n, 0), &mut random), Some(expected));
		}
	}
	#[test]
	fn discrete_is_uniform_integer_slots_including_endpoints() {
		let mut random = Random::seeded(7);
		let mut expected_random = random.clone();
		let mut b = Exponential::ieee_802_3(Duration::from_secs(2));
		let mut counts = [0; 4];
		for _ in 0..4000 {
			let slots = expected_random.up_to(3);
			let delay = b.next_delay(&attempt(2, 0), &mut random).unwrap();
			assert_eq!(delay, Duration::from_secs(slots * 2));
			counts[usize::try_from(slots).unwrap()] += 1;
		}
		assert!(counts.into_iter().all(|count| (850..1150).contains(&count)));
	}
	#[test]
	fn adaptive_average_and_floor() {
		let mut random = Random::seeded(3);
		let mut b = Exponential::adaptive().min_slot(Duration::from_secs(3));
		for (n, runtime, expected_slot) in [(1, 2, 3.0), (2, 6, 4.0), (3, 1, 3.0)] {
			let mut reference = random.clone();
			let multiplier = reference.unit() * f64::from((1_u32 << n) - 1);
			assert_eq!(
				b.next_delay(&attempt(n, runtime), &mut random),
				Some(Duration::from_secs_f64(expected_slot * multiplier))
			);
		}
	}
	#[test]
	fn min_slot_raises_a_smaller_fixed_slot() {
		let mut random = Random::seeded(9);
		let mut reference = random.clone();
		let mut b = Exponential::new(Duration::from_secs(1)).min_slot(Duration::from_secs(4));
		let expected = Duration::from_secs_f64(reference.unit() * 4.0);
		assert_eq!(b.next_delay(&attempt(1, 0), &mut random), Some(expected));
	}
	#[test]
	fn attempt_zero_has_an_empty_window() {
		let mut b = Exponential::new(Duration::from_secs(1));
		assert_eq!(
			b.next_delay(&attempt(0, 0), &mut Random::seeded(1)),
			Some(Duration::ZERO)
		);
	}
	#[test]
	fn between_starts_saturates() {
		let mut b = Duration::from_secs(3).between_starts();
		let mut random = Random::seeded(1);
		for (runtime, delay) in [(1, 2), (3, 0), (9, 0)] {
			assert_eq!(
				b.next_delay(&attempt(1, runtime), &mut random),
				Some(Duration::from_secs(delay))
			);
		}
	}
	#[test]
	fn disabled_between_starts_preserves_delay() {
		let mut b = Duration::from_secs(3).between_starts_if(false);
		assert_eq!(
			b.next_delay(&attempt(1, 9), &mut Random::seeded(1)),
			Some(Duration::from_secs(3))
		);
	}
	#[test]
	fn from_fn_passes_attempt_and_random_through() {
		let mut b = from_fn(|failed, random| {
			Some(Duration::from_secs(
				u64::from(failed.number) + random.up_to(0),
			))
		});
		assert_eq!(
			b.next_delay(&attempt(4, 0), &mut Random::seeded(1)),
			Some(Duration::from_secs(4))
		);
		assert_eq!(format!("{b:?}"), "FromFn { .. }");
	}
	#[test]
	fn caps_and_extreme_slots_never_overflow() {
		let mut random = Random::seeded(1);
		for jitter in [Jitter::Continuous, Jitter::Discrete] {
			let mut b = Exponential::new(Duration::MAX)
				.max_exponent(u32::MAX)
				.jitter(jitter);
			assert_eq!(b.max_exponent, 52);
			assert_eq!(
				b.next_delay(&attempt(u32::MAX, 0), &mut random),
				Some(Duration::MAX)
			);
			let mut b = b.max_delay(Duration::from_millis(5));
			assert_eq!(
				b.next_delay(&attempt(u32::MAX, 0), &mut random),
				Some(Duration::from_millis(5))
			);
			let mut b = b.max_exponent(0);
			assert_eq!(
				b.next_delay(&attempt(u32::MAX, 0), &mut random),
				Some(Duration::ZERO)
			);
		}
	}
	#[test]
	fn hard_cap_is_after_jitter() {
		let mut random = Random::seeded(11);
		let mut reference = random.clone();
		let mut b = Exponential::new(Duration::from_secs(4)).max_delay(Duration::from_secs(1));
		for _ in 0..100 {
			let raw = Duration::from_secs_f64(reference.unit() * 4.0);
			assert_eq!(
				b.next_delay(&attempt(1, 0), &mut random),
				Some(raw.min(Duration::from_secs(1)))
			);
		}
	}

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
