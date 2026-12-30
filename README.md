# wavesnap

Snapshot testing for waveforms: signals over time, as `insta` does for values. A test records
its signals into a waveform and compares it with the accepted snapshot, a text file next to
the test (`.wave`, diffable in review) with an SVG image beside it. On a difference the test
fails with a drawing of the accepted and the new waveform, and `cargo wavesnap review`
accepts or rejects the change.

Made for cyclic control logic (scan cycles, timers, motors, sensors), but nothing in it is
domain specific.

```rust
use wavesnap::{Recorder, Timebase, assert_snapshot};

#[test]
fn startup() {
    let mut rec = Recorder::new(Timebase::ticks());
    let on = rec.bool("pump.on");
    for t in 0..8 {
        rec.tick(t);
        rec.set(on, t >= 3);
    }
    assert_snapshot("startup", &rec.finish());
}
```

## Getting started

```sh
cargo add --dev wavesnap
cargo install cargo-wavesnap
```

1. Write a test like the one above and run `cargo test`. It fails, as there is no accepted
   snapshot yet, and writes one for review.
2. `cargo wavesnap review` shows it; press `a` to accept.
3. Commit the `.wave` and `.svg` files in `snapshots/`. Add the files that only exist while a
   snapshot waits for review to `.gitignore`:

   ```gitignore
   *.wave.new
   *.svg.new
   *.diff.svg
   ```

On CI (`CI` is set) nothing is written: a missing or different snapshot just fails the test.

## Crates

- [`wavesnap`](wavesnap): recording, the `.wave` format, comparison, terminal and SVG
  rendering, `assert_snapshot`.
- [`cargo-wavesnap`](cargo-wavesnap): `cargo wavesnap pending | review | accept | reject |
  report | show | diff`.

The design, and why it is as it is: [`docs/design.md`](docs/design.md).

## Minimum supported Rust version

1.85 for `wavesnap`, 1.88 for `cargo-wavesnap`.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
