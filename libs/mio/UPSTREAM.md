# Mio

This is mio 1.0.3 as crates.io publishes it. The SHA-256 of its archive is
`2886843bf800fba2e3377cff24abf6379b4c4d5c6681eaf9ea5b0d15090450bd`. The examples, the change log and what only upstream's tests need are
left out. `[patch.crates-io]` in the workspace puts it under tokio; rdev uses mio 0.8, which this does not touch.

Two corrections, both in `src/sys/windows/named_pipe.rs`:

- `read_overlapped` and `write_overlapped` return an error only if Windows has refused the operation. Before, they also did so when an
  accepted operation had failed by the time of the next look. Then nobody took the reference that the completion packet gives back: the
  packet used memory that was free already, or met a state that it calls unreachable and ended the process. Upstream corrected it in 1.2.4.
- `connect` takes the reference for the completion before it issues the attempt, not after, because another thread can handle the
  completion in between. Upstream corrected it in 1.2.1.

Not taken over from 1.2.4: its case for `ERROR_MORE_DATA`. Only pipes that keep messages apart give it, and we have none.

The copy goes as soon as the lock has mio 1.2.4 or newer.
