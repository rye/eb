# CLI integration tests

Run `cargo test --test cli`. CI runs these tests along with the rest of `cargo test`. The Unix execution tests use `sh`
from `PATH` and a temporary directory per test. The fixture uses shell builtins to count calls, record arguments, and
succeed on a specified call or terminate itself with SIGTERM. There are no randomized outcomes, external fixture
commands, sleeps, or timing assertions. A 10-second process timeout bounds regressions that would otherwise retry
forever. Linux and macOS support these fixtures; portable CLI text tests also run elsewhere.

Most tests run `eb -i 0s`, so `eb` never waits between attempts. The tests of the measured slot and of `-i` itself use
real waits instead; the fixture fails in milliseconds, and those tests use at most a `1ms` slot, so the waits stay
short.

The tests cover no command, version text, immediate success, two failures before success, retry exhaustion, a zero
limit, invalid limits, measured and fixed slots, valid and invalid `-i` durations, synchronized slots, discrete jitter,
stop-code lists, fatal signals, and verbatim child arguments. Invocation counts and captured child output establish
execution behavior; logger messages are deliberately not asserted. Exhausting `-x 2` returns the last child exit code
without printing an error, and `-x 0` succeeds without starting the child.

`snapshots/no-command.stderr` and `snapshots/version.stdout` are plain text snapshots, compared with assert_cmd. To
update one after an intentional wording change, run `cargo test --test cli`, inspect the actual output in the assertion
failure, edit the corresponding file (preserving the final newline), and rerun. The version snapshot substitutes
`{{version}}` from Cargo package metadata so a release version bump needs no snapshot change. Help formatting is not
frozen.
