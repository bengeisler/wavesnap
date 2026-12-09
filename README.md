# wavesnap

Snapshot testing for waveforms: signals over time, as `insta` does for values. A test records
its signals into a waveform and compares it with the accepted snapshot, a text file next to
the test (`.wave`, diffable in review) with an SVG image beside it. On a difference the test
fails with a drawing of the accepted and the new waveform, and `cargo wavesnap review`
accepts or rejects the change.

Made for cyclic control logic (scan cycles, timers, motors, sensors), but nothing in it is
domain specific.

```rust
use wavesnap::{Recorder, Timebase, assert_waveform};

#[test]
fn startup() {
    let mut rec = Recorder::new(Timebase::ticks());
    let on = rec.bool("pump.on");
    for t in 0..8 {
        rec.tick(t);
        rec.set(on, t >= 3);
    }
    assert_waveform("startup", &rec.finish());
}
```

## Crates

- [`wavesnap`](wavesnap): recording, the `.wave` format, comparison, terminal and SVG
  rendering, `assert_waveform`.
- [`cargo-wavesnap`](cargo-wavesnap): `cargo wavesnap pending | review | accept | reject |
  report | show | diff`. Install with
  `cargo install --git https://github.com/bengeisler/wavesnap cargo-wavesnap`.

The design, and why it is as it is: [`docs/design.md`](docs/design.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
