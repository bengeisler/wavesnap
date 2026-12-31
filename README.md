# wavesnap

Snapshot testing for what a system does over time, as `insta` does it for values. A test records
its signals and compares them with the accepted snapshot, a text file next to the test (`.wave`)
with an SVG image beside it. If something changed, the test fails and draws both, and
`cargo wavesnap review` accepts or rejects the change.

The recording decides whether a test passes. How it is shown is up to you, and never makes a test
fail.

Made for cyclic control logic (scan cycles, timers, motors, sensors), but nothing in it is
domain specific.

```rust
use wavesnap::{Plot, Recorder, Timebase, View, assert_snapshot};

#[test]
fn startup() {
    let mut rec = Recorder::new(Timebase::ticks());
    let on = rec.bool("pump.on");
    for t in 0..8 {
        rec.tick(t);
        rec.set(on, t >= 3);
    }
    let view = View::of(Plot::all()).title("The pump starts after three ticks");
    assert_snapshot("startup", &rec.finish(), &view);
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
3. Commit the `.wave`, `.svg` and `.md` files in `snapshots/`. Add the files that only exist while a
   snapshot waits for review to `.gitignore`:

   ```gitignore
   *.wave.new
   *.svg.new
   *.md.new
   *.diff.svg
   *.diff.html
   *.review
   ```

On CI (`CI` is set) nothing is written: a missing or different snapshot just fails the test.

To review a branch that someone else or an agent wrote, compare it with `main`:
`cargo wavesnap review --base main`, or `report --base main` for a page to attach to a pull request. See
[`cargo-wavesnap`](cargo-wavesnap#reviewing-a-branch).

## Example

[`examples/servo`](examples/servo) tests a servo axis from power-on to standstill, and shows what the pictures look like
when something goes wrong. The [documentation](https://docs.rs/wavesnap/latest/wavesnap/examples/) has smaller
examples, such as timers, a PID controller and SPI.

## Crates

- [`wavesnap`](wavesnap): recording, the `.wave` format, comparison, plots, tables, sequence diagrams,
  `assert_snapshot`.
- [`cargo-wavesnap`](cargo-wavesnap): `cargo wavesnap pending | review | accept | reject |
  report | show | diff`.

The design, and why it is as it is: [`docs/design.md`](docs/design.md).

## Minimum supported Rust version

1.88.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
