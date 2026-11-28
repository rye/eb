# `eb`

`eb` runs a command again and again, with exponential backoff, until it succeeds. It is also a Rust library for retrying
any fallible operation the same way.

```console
$ eb -- ssh -oConnectTimeout=5 host
```

This keeps trying to connect until `ssh` exits successfully, waiting longer and longer between attempts so that a host
that is down is not hammered.

## Installing

```console
$ cargo install eb
```

Run the same command to update. `eb` requires Rust 1.88 or newer.

## Using the command-line tool

```text
eb [<option>...] [--] <command> [<argument>...]
```

`eb` runs `command` with its arguments. If the command exits with status 0, `eb` exits with status 0 too. If it exits
with any other status, `eb` waits and runs it again.

- **`-x <max>`** limits the number of times the command runs, counting the first. When the last attempt fails, `eb`
  exits with that attempt's exit status. `-x 0` exits successfully without running anything. Without `-x`, `eb` keeps
  retrying until the command succeeds or `eb` is interrupted, for example with <kbd>Ctrl</kbd>+<kbd>C</kbd>.

- **`-i <duration>`**, **`--slot-time <duration>`** sets the _slot_, the unit that `eb`'s waits are measured in,
  instead of learning it from the command; see [Timing](#timing). A duration is a number and an optional unit, `ns`,
  `us`, `ms`, `s`, `m` or `h`, such as `500ms`, `1.5s` or `1m`. A bare number is seconds, and `-i 0` never waits.

- **`--sync-slots`** counts the time the failed attempt took towards the wait after it, so that attempts _start_ about
  one wait apart. An attempt that took longer than the wait is followed by the next one immediately.

- **`--discrete`** waits a whole number of slots, as Ethernet does, instead of any time in the window.

- **`--stop-on <code>`** stops retrying when the command exits with status `code`, and exits with that status, for
  failures that trying again will not fix. List several statuses with commas, repeat the option, or both:
  `--stop-on 2,64 --stop-on 126`.

- **`--`** ends `eb`'s own options. It is only needed when the command's name starts with `-`. All of `eb`'s options
  go before the command: everything after the command's name is passed to it unchanged, so `eb make -i 5` passes
  `-i 5` to `make`, and `eb make --help` shows `make`'s help, not `eb`'s.

The command's standard input, output and error are those of `eb` itself.

### Exit status

| Situation | `eb`'s exit status |
| --- | --- |
| The command succeeded | 0 |
| `-x` attempts ran and the last one failed | the last attempt's exit status |
| The command exited with a `--stop-on` status | that status |
| The command was killed by a signal | 1, with an error message; `eb` does not retry |
| No command, or an invalid `-x` | 1, with an error message |
| An invalid `-i` or `--stop-on` value | 2, with an error message |
| The command could not be started, for example because it does not exist | 101 (`eb` panics) |

On Windows, an exit status that does not fit in 0–255 is reported as 1.

### Timing

`eb` learns how long the command takes to fail and scales its waiting to match. It keeps the average runtime of the
failed attempts so far, called the _slot_, and after the `n`th failure waits a random time between zero and
`slot × (2ⁿ − 1)`:

| After failure | Waits between | On average |
| --- | --- | --- |
| 1 | 0 and 1 slot | ½ slot |
| 2 | 0 and 3 slots | 1½ slots |
| 3 | 0 and 7 slots | 3½ slots |
| 10 and later | 0 and 1023 slots | about 512 slots |

The window stops growing after the tenth failure. A command that fails in 100 milliseconds therefore waits at most about
1.7 minutes between attempts, while one that takes 10 seconds to fail can wait up to about 2.8 hours. `eb` suits
commands that fail quickly; for slow ones, consider `-x`, a fixed slot, or wrapping the command in a timeout, such as
`eb -- timeout 5 some-command`.

`-i` fixes the slot, so that the waits no longer depend on how long the command takes. With `-i 1s`, `eb` waits up to 1
second after the first failure, up to 3 seconds after the second, and so on, until the window reaches 1023 seconds
(about 17 minutes) at the tenth failure.

Normally, `eb` waits the whole time after an attempt fails, so the time between the starts of two attempts is the
first one's runtime plus the wait. With `--sync-slots`, `eb` subtracts the runtime from the wait instead, stopping at
zero. With the learned slot, this makes the first retry immediate: the window after one failure is one slot, which is
that failure's runtime, so every possible wait is used up by the time the attempt ends.

The random choice spreads out retries from many machines, so that they do not all retry at the same moment. The scheme
is adapted from the collision backoff in Ethernet (IEEE 802.3). Ethernet waits a whole number of slots, chosen from 0,
1, 2 and so on up to the end of the window; `eb` does the same with `--discrete`. The average wait is the same either
way, but whole slots can mean waiting no time at all: after the first failure, there is an even chance of retrying
immediately.

### Logging

`eb` can log each retry and how long it will wait. Logging is compiled in only with the `simple_logger` feature:

```console
$ cargo install eb --features simple_logger
```

## Using the library

The library retries any async or blocking operation that returns a `Result`, with any error type. Add it without the
command-line tool's dependencies. If you use Tokio, also enable the `tokio` feature, so that `eb` can wait between
attempts with Tokio's timer:

```toml
[dependencies]
eb = { version = "0.6", default-features = false, features = ["tokio"] }
```

```rust
use eb::{RetryError, RetryPolicy};
use core::{num::NonZero, time::Duration};
use std::io;

// Stands in for any async operation that can fail, such as an HTTP request.
async fn fetch(url: &str) -> io::Result<String> {
    Ok(format!("the contents of {url}"))
}

async fn fetch_with_retries(url: &str) -> Result<String, RetryError<io::Error>> {
    RetryPolicy::new()
        // Make at most five attempts in total, and stop retrying after a minute.
        .max_attempts(NonZero::new(5).unwrap())
        .max_elapsed(Duration::from_secs(60))
        // Note the `||`: `eb` calls this closure to get a new future for every attempt.
        .retry_async(|| fetch(url))
        .run()
        .await
}
```

`eb` takes a closure, `|| fetch(url)`, rather than the future that `fetch(url)` returns. A future runs only once, so to
retry, `eb` needs a way to make a new one for each attempt. The result is the first successful value, or, once `eb`
gives up, a `RetryError` holding the last attempt's error.

By default, a policy allows three attempts, waiting a random time of up to 1 second after the first failure and up to 3
seconds after the second. Without the `tokio` feature, pass your runtime's sleep function to `.sleep_with(..)`.

Blocking operations work the same way, with `retry_blocking` and a `run` that needs no `.await`:

```rust
use eb::{RetryError, RetryPolicy};
use std::{io, net::TcpStream};

fn connect() -> Result<TcpStream, RetryError<io::Error>> {
    RetryPolicy::new()
        .retry_blocking(|| TcpStream::connect("example.com:80"))
        // Only retry errors that might go away on their own.
        .retry_while(|error| error.kind() == io::ErrorKind::ConnectionRefused)
        // Report each failure before waiting.
        .before_wait(|error, _, delay| eprintln!("{error}; retrying in {delay:?}"))
        .run()
}
```

You can also change how long `eb` waits: a different time scale, waits that follow how long the operation takes to
fail, a largest delay, the same wait every time, or a strategy of your own. Hooks let you run code, such as logging,
before and after each attempt, before each wait, and before each retry.

The [API documentation](https://docs.rs/eb) explains every option, states the exact retry rules and backoff formula, and
compares `eb`'s backoff with those of Ethernet, AWS and gRPC.

## Cargo features

| Feature | Default | Effect |
| --- | --- | --- |
| `cli` | yes | Builds the `eb` command-line tool. Library users can turn it off with `default-features = false`. |
| `simple_logger` | no | Makes the `eb` tool log each retry. Implies `cli`. |
| `tokio` | no | Makes the library wait between async attempts with Tokio's timer, so no sleep function is needed. |

## License

```text
eb: A command executor exercising exponential backoff
Copyright (C) 2019-2021 Kristofer J. Rye

This program is free software: you can redistribute it and/or modify
it under the terms of the GNU General Public License as published by
the Free Software Foundation, either version 3 of the License, or
(at your option) any later version.

This program is distributed in the hope that it will be useful,
but WITHOUT ANY WARRANTY; without even the implied warranty of
MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
GNU General Public License for more details.

You should have received a copy of the GNU General Public License
along with this program.  If not, see <https://www.gnu.org/licenses/>.
```
