Backoff strategies: how long to wait between attempts.

Most programs don't need this module. The default strategy, [`Exponential`] with one-second slots, suits most uses,
and [`RetryPolicy::constant_wait`](crate::RetryPolicy::constant_wait) covers waiting the same time after every failure.
Come here to tune the backoff, or to write your own.

A strategy implements [`Backoff`]. After each failed attempt that the policy is willing to retry, `eb` passes the
strategy an [`Attempt`] describing the failure and a [`Random`] number generator for jitter, and gets back either a
delay or a decision to stop. (_Jitter_ is the randomness in a delay. It keeps clients that failed at the same moment
from all retrying at the same moment.) This module provides:

- [`Exponential`], the default: a randomized delay from a window that doubles after each failure. Configure it with a
  fixed or [adaptive](Exponential::adaptive) slot, a [`Jitter`] mode, a largest exponent and an optional largest delay.

- [`Duration`](core::time::Duration), a constant delay.

- [`FromFn`], made with [`from_fn`], which turns a closure into a strategy.

- [`BetweenStarts`], made with [`BackoffExt::between_starts`], which turns any strategy's delays into intervals between
  the _starts_ of attempts.

A strategy only chooses delays. The attempt limit, the retry predicate and the time limit belong to the
[`RetryPolicy`](crate::RetryPolicy) and the retry it creates, such as a [`BlockingRetry`](crate::BlockingRetry), and are
checked around the strategy as described in [The retry loop](crate::retry#the-retry-loop). In short: the first attempt
is immediate, the strategy is consulted only when a retry is otherwise allowed, and there is never a wait after the
final attempt.

The rest of this page specifies [`Exponential`] exactly, compares it with other well-known schemes, and gives advice on
choosing its parameters.

## Exact algorithm

Number failed attempts starting at `n = 1`: if the initial attempt fails, that is failure 1, and the next attempt is
attempt 2. Within one run, let `t_i` be the runtime of failed attempt `i`, excluding waits.

```text
slot_n = max(min_slot, s)                    for Exponential::new(s)
slot_n = max(min_slot, (t_1 + ... + t_n) / n) for Exponential::adaptive()
cap    = min(max_exponent, 52)
k      = min(n, cap)
W      = slot_n * (2^k - 1)

Jitter::Continuous: D = U * W, U uniform on [0, 1)
Jitter::Discrete:   D = r * slot_n,
                   r uniform integer in {0, ..., 2^k - 1}

delay = min(D, max_delay)                   if max_delay is configured
      = D                                  otherwise
```

`max_exponent` defaults to 10, `min_slot` to zero, and continuous jitter is the default. `max_delay` is an optional hard
bound **after** jitter, not a bound on the window before sampling. For example, clipping a continuous draw to a smaller
`max_delay` puts probability mass at that bound; it does not produce a uniform draw over the shortened window. The
formulas describe ideal arithmetic; see numerical behavior below for finite precision and saturation. A zero slot or a
zero largest exponent produces zero delay.

For a fixed positive slot `s`, default cap 10, no duration clipping, and ordinary scheduling, the windows and means are:

| Failure `n` | `k` | Window `W` | Continuous delay | Discrete delay | Mean, either mode |
| --- | --- | --- | --- | --- | --- |
| 1 | 1 | `s` | `[0, s)` | `{0, s}` | `0.5s` |
| 2 | 2 | `3s` | `[0, 3s)` | `{0, s, 2s, 3s}` | `1.5s` |
| 3 | 3 | `7s` | `[0, 7s)` | `{0, s, ..., 7s}` | `3.5s` |
| 4 | 4 | `15s` | `[0, 15s)` | `{0, s, ..., 15s}` | `7.5s` |
| 10 and above | 10 | `1023s` | `[0, 1023s)` | `{0, s, ..., 1023s}` | `511.5s` |

Here, `3s` means three times the slot, not necessarily three seconds. For a 100 ms slot, failure 3 gives a 700 ms window
and a 350 ms mean in either mode. Continuous delay is below the window in the ideal model; discrete delay can equal it.
With an adaptive slot, replace `s` in each row with that failure's `slot_n`.

## Relation to IEEE 802.3

IEEE 802.3's half duplex CSMA/CD backoff uses `k = min(n, 10)` after collision `n`, then a uniform integer `r` with
`0 <= r < 2^k`, waiting `r * slotTime`. Failure is reported after 16 total unsuccessful transmission attempts, not 16
retries. These rules appear in [IEEE interpretation 1-03/97][ieee-interpretation] (clause 4.2.3.2.5) and the
[IEEE-hosted P802.3as/D0.1 draft][ieee-draft] (clause 4.2.3.2.5 and Table 4-2).

| Property | IEEE 802.3 half duplex collision backoff | `eb` default strategy / driver |
| --- | --- | --- |
| Event counted | Collision of the same frame | Failed operation attempt |
| Exponent | `min(n, 10)` | `min(n, max_exponent)`, default 10 |
| Random choice | Integer `r` in `0..2^k` (upper bound excluded) | Continuous `U` in `[0, 1)` |
| Delay | `r * slotTime` | `U * slot * (2^k - 1)` |
| Slot | Fixed physical timing parameter | Fixed or adaptive; the CLI uses adaptive |
| Attempt limit | 16 total transmissions per frame | 3 total attempts by default; configurable or unlimited |
| Scheduling | Backoff after collision enforcement (jam) | After failure; optionally `between_starts()` |

For a fixed slot, the two distributions have the same mean, but different variances. These are mathematical consequences
of the distributions above, before clipping, quantization, or between-starts scheduling:

```text
mean, either mode = s * (2^k - 1) / 2
variance, continuous = s^2 * (2^k - 1)^2 / 12
variance, discrete   = s^2 * (4^k - 1) / 12
```

After the first failure, discrete jitter assigns 50% probability to exactly zero delay and 50% to one slot. Ideal
continuous jitter assigns no probability mass to exactly zero, although finite random samples and duration rounding can
yield zero in software. It does not choose just zero or one slot.

`Exponential::ieee_802_3(slot)` selects a fixed slot, discrete jitter, and a largest exponent of 10. Pair it with
`RetryPolicy::max_attempts(16)` to match the transmission attempt limit. This matches the backoff selection rule and
count limit, not the whole Ethernet MAC protocol (carrier sensing, jamming, and interframe spacing). Adding duration
clipping or `between_starts()` changes that timing rule.

```rust
use eb::{backoff::Exponential, RetryPolicy};
use core::{num::NonZero, time::Duration};

let policy = RetryPolicy::new()
    .backoff(Exponential::ieee_802_3(Duration::from_nanos(51_200)))
    .max_attempts(NonZero::new(16).unwrap());
```

The example uses the 51.2 microsecond slot for 10 Mb/s Ethernet.

Ethernet's slot exceeds worst-case round-trip propagation plus maximum jam time, rather than estimating an average
(draft clause 4.2.3.2.3). Table 4-2 gives 512 bit times at 10/100 Mb/s and 4096 at 1 Gb/s half duplex: respectively
51.2, 5.12, and 4.096 microseconds. Gigabit half duplex uses carrier extension for short frames (draft clause 4.2.3.3).
These bounds support collision detection on a conforming network; full duplex does not use collision backoff. See the
[draft][ieee-draft].

This comparison is based on the 1996 interpretation and the unapproved 2005 draft cited above, not on the text of the
current edition, [IEEE 802.3-2022][ieee-listing], whose clause numbering may differ. [Metcalfe and Boggs (1976), section
4.4][metcalfe], supplies historical context: collision history controls randomized retransmission intervals, and a slot
is related to the maximum collision-detection time. It is not the source for the later standard's exact constants.

## Other well-known variants

There is no single exponential backoff formula. In the notation below, `U[a, b)` is a continuous uniform draw, `base` is
a time scale, `cap` is a duration bound, and `prev` is the previous sampled delay. Indexing the first failure varies
between descriptions, so compare formulas as well as names.

[Brooker's AWS article (2015)][aws] distinguishes these policies:

| Policy | Delay formula |
| --- | --- |
| No jitter | `B = min(cap, base * 2^n)` |
| Full Jitter | `U[0, B)` |
| Equal Jitter | `B/2 + U[0, B/2)` |
| Decorrelated Jitter | `min(cap, U[base, 3 * prev))`, starting with `prev = base` |

With a fixed slot, `eb`'s window is `min(slot * (2^n - 1), slot * (2^max_exponent - 1))`. Its continuous mode is similar
to AWS Full Jitter, but uses `2^k - 1` rather than `2^n`. Also distinguish AWS's cap before the Full Jitter draw from
`eb`'s optional `max_delay` clipping after the draw. Equal Jitter retains a deterministic half window; Decorrelated
Jitter depends on the previous sampled delay.

The [gRPC connection backoff protocol][grpc] uses a nominal initial backoff of 1 second, multiplier 1.6, and maximum
nominal backoff of 120 seconds. Subsequent deadlines add uniform jitter of plus or minus 20% of the nominal backoff; the
jittered interval can exceed 120 seconds. Its initial deadline is unjittered, and connection attempts also have a
minimum connection timeout (20 seconds in the documented parameters). This is a deadline-based connection policy, not
`eb`'s binary full-jitter distribution.

## Choosing a slot

A fixed slot, from [`Exponential::new`], gives a stable time scale. Choose it from the operation's expected recovery or
contention time scale. It is useful when a fast failure (such as an immediate rejection) should not imply a tiny backoff
window.

An adaptive slot, from [`Exponential::adaptive`], uses the arithmetic mean of **all failed attempt runtimes so far in
this run**, including the attempt that just failed, floored at [`min_slot`](Exponential::min_slot). It excludes waits
and resets with each run. It is neither the last runtime alone nor an exponentially smoothed mean. An attempt's runtime
includes time spent awaiting that attempt.

An adaptive slot adapts delays to the workload's observed time scale. That is the extent of the analogy to Ethernet's
physically chosen slot: a mean runtime is not a worst-case bound. For contrast, [TCP RTO in RFC 6298, section
2][tcp-rto], uses smoothed RTT plus a variation allowance (`SRTT + max(G, 4 * RTTVAR)`). `eb`'s mean does not include
such a variance allowance.

Consider a positive `min_slot` if very fast failures would otherwise produce excessive retry traffic. It floors the
slot, not the sampled delay: full jitter can still choose arbitrarily short waits. Consider `max_delay` separately to
bound individual delays, especially when measured runtimes can grow. Even with a largest exponent of 10, a growing
adaptive slot gives a growing window; exponent truncation alone does **not** impose a fixed wall-clock delay bound. An
attempt limit and a time limit control overall retrying. A running operation needs its own timeout if its runtime must
be bounded.

## Between-starts scheduling

By default, `eb` waits the entire chosen delay **after** the failed attempt. The
[`between_starts()`](BackoffExt::between_starts) adapter instead subtracts that failed attempt's runtime, saturating at
zero. The command-line tool does not offer it yet; see [issue #4][issue-4].

```text
sleep = max(delay - t_n, 0)
nominal time between attempt starts = max(delay, t_n)
```

`between_starts_if(enabled)` selects the same behavior at runtime; `false` preserves the inner delay. `between_starts()`
is equivalent to `between_starts_if(true)`.

This measures the delay from the start of the failed attempt. It cannot undo time already spent running that attempt.
Scheduling and callback overhead can make actual intervals longer. It is not synchronization to a shared global clock.

With an adaptive slot, `min_slot <= t_1`, and any positive largest exponent, the first retry's window equals the first
attempt's runtime. Its synchronized sleep is therefore **always zero**, so the next attempt starts immediately. This
includes [`Exponential::adaptive()`] on its own, whose floor is zero. A `min_slot` larger than `t_1` can enlarge the
first window and permit a nonzero sleep, so the immediate retry is not guaranteed once a floor is set.

For continuous jitter, positive window `W`, no clipping, and a given runtime `t`:

```text
P(sleep = 0) = min(t / W, 1)
```

This is a point mass at zero introduced by subtracting runtime. If `W = 0`, sleep is always zero. If `max_delay <= t`,
clipping also makes sleep always zero. Discrete jitter instead counts integer choices at or below `t / slot`; the
continuous probability formula does not apply to it. Means in the earlier table are chosen delays, not sleeps after this
combinator.

## Numerical behavior

Arithmetic uses `f64`, with saturating conversion to `Duration`. The configured exponent cap is clamped to 52, the
largest exponent for which `2^k - 1` is exactly representable in `f64`, rather than allowing unbounded exponentiation.
That numerical maximum is separate from the default policy cap of 10. Oversized delays saturate at `max_delay`, if set,
or at `Duration::MAX` rather than panicking from delay arithmetic.

The distribution formulas, means, variances, and probabilities above are ideal models. Finite random samples,
floating-point rounding, nanosecond duration resolution, saturation, and optional clipping can change endpoints and
moments. In particular, `f64` does not represent every large integer or duration exactly. A duration bound limits the
computed delay, not timer overshoot or attempt runtime.

## Terminology

- **Binary exponential**: the window grows using powers of two.

- **Exponent-truncated**: the exponent stops growing at `max_exponent`.

- **Duration-capped**: a time bound limits a delay, as with `max_delay`.

- **Attempt-limited**: retrying stops after a configured total number of attempts.

These are separate controls. With a fixed slot, exponent truncation also bounds the window in time; with an adaptive
slot it need not. Terminology varies: [Google Cloud's retry guidance][google] also calls a duration-bounded policy
“truncated exponential backoff.” State the formula and the kind of limit rather than inferring behavior from “truncated”
alone.

## References

- [IEEE 802.3 interpretation 1-03/97, CSMA/CD backoff][ieee-interpretation]: clause 4.2.3.2.5 of the 1996 standard.

- [IEEE P802.3as/D0.1, March 2005][ieee-draft]: unapproved draft, clauses 4.2.3.2.3, 4.2.3.2.5, 4.2.3.3, and 4.4.2,
  Table 4-2.

- [IEEE 802.3-2022 standard listing][ieee-listing]: the current edition, not consulted directly.

- [Metcalfe and Boggs, _Ethernet: Distributed Packet Switching for Local Computer Networks_ (1976)][metcalfe]: section
  4.4.

- [Marc Brooker, _Exponential Backoff And Jitter_ (2015)][aws].

- [gRPC connection backoff protocol][grpc].

- [RFC 6298, _Computing TCP's Retransmission Timer_][tcp-rto]: section 2.

- [Google Cloud IAM retry strategy][google].

[ieee-interpretation]: https://www.ieee802.org/3/interp/interp-1-0397.pdf
[ieee-draft]: https://www.ieee802.org/3/as/public/0503/4d0_1_CMP.pdf
[ieee-listing]: https://standards.ieee.org/ieee/802.3/10422/
[metcalfe]: https://www.cl.cam.ac.uk/teaching/0708/DigiCommI/metcalfe1976ethernet.pdf
[aws]: https://aws.amazon.com/blogs/architecture/exponential-backoff-and-jitter/
[grpc]: https://github.com/grpc/grpc/blob/master/doc/connection-backoff.md
[tcp-rto]: https://www.rfc-editor.org/rfc/rfc6298
[google]: https://docs.cloud.google.com/iam/docs/retry-strategy
[issue-4]: https://github.com/rye/eb/issues/4

## Custom strategies and reproducible randomness

To write your own strategy, implement [`Backoff`] for a `Clone` type, or pass a closure to [`from_fn`]. Keep any history
in the type itself, so that each retry's clone has its own; sharing it through an `Arc<Mutex<_>>` would mix histories
from every retry created from the policy.

Draw jitter from the [`Random`] passed to [`Backoff::next_delay`]. It is seeded separately for each retry, and
[`seed`](crate::BlockingRetry::seed) makes it deterministic, which makes your strategy's delays reproducible too. `eb`
uses `rand` internally but does not expose it, so a strategy does not need to depend on any particular version of it.

To unit test a strategy, call it directly with a seeded [`Random`] and an [`Attempt`] built with [`Attempt::new`]:

```rust
use eb::backoff::{Attempt, Backoff, Random};
use core::time::Duration;

/// Waits between half and all of `base` after each failure, and gives up once `limit` has elapsed.
#[derive(Clone)]
struct HalfJitterUntil {
    base: Duration,
    limit: Duration,
}

impl Backoff for HalfJitterUntil {
    fn next_delay(&mut self, failed: &Attempt, random: &mut Random) -> Option<Duration> {
    	(failed.elapsed < self.limit).then(|| self.base.mul_f64(0.5 + random.unit() / 2.0))
    }
}

let mut strategy = HalfJitterUntil { base: Duration::from_secs(2), limit: Duration::from_secs(30) };
let mut random = Random::seeded(42);

let early = Attempt::new(1, Duration::ZERO, Duration::from_secs(1));
let delay = strategy.next_delay(&early, &mut random).unwrap();
assert!(delay >= Duration::from_secs(1) && delay <= Duration::from_secs(2));

let late = Attempt::new(9, Duration::ZERO, Duration::from_secs(31));
assert_eq!(strategy.next_delay(&late, &mut random), None);
```
