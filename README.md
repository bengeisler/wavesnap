# wavesnap

Snapshot tests for systems that change over time, such as controllers, drives and protocols.

## The idea

1. **What a system does can be written down as signals.** A signal is a value over time: a temperature, a state, an output.
2. **A test records these signals.** It runs the system cycle by cycle and notes their values. The result is a recording. It is
   plain data, in a text file next to the test.
3. **A person accepts the recording once.** From then on, the test compares each new recording with the accepted one, and fails
   if a value differs.
4. **People look at pictures, not at numbers.** So wavesnap draws the recording. The picture is made from the data, and is
   never compared itself.

Data and picture are separate, and this gives you two guarantees:

> **If only the picture changes, no test fails.** You can choose another view at any time: curves, a table, a sequence diagram,
> or your own.
>
> **If the data changes, you always see it.** The change is drawn in the picture, enlarged if it is too small. What can't be
> drawn is written below it, also for signals that the picture leaves out.

So if you accept the picture, you accept the data.

## Compared with other tools

- **Assertions** only check what somebody has thought of.
- **Snapshots of text or images** check everything, but they compare what they show. Another look makes tests fail, and a change
  that you can't make out gets accepted.

For single values without time, [`insta`](https://insta.rs) is a good choice.

## Example

A boiler keeps its water between 60 and 65 °C. The test records both of its fields for three minutes:

```rust
use std::time::Duration;
use wavesnap::{Recorder, Timebase, View, assert_snapshot, sample};

#[test]
fn keeps_the_water_warm() {
    let mut boiler = Boiler { heater: false, temperature: 62.0 };
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(1)));
    for t in 0..180 {
        boiler.cycle();
        rec.tick(t);
        rec.sample_with("", &boiler, |s, boiler| {
            sample!(s, boiler => { heater, temperature: prec(1).unit("°C") });
        });
    }
    let view = View::default().title("The heater keeps the water between 60 and 65 °C");
    assert_snapshot("boiler", &rec.finish(), &view);
}
```

Now somebody changes the boiler, and the heater turns off at 67 instead of 65 °C. The test fails, and draws the accepted
recording in red and the new one in green:

![](wavesnap/src/snapshots/diff__boiler.svg)

## Two systems instead of one

A test can also make two recordings and compare them with each other: a machine and its simulation, or an old and a new controller.
Then nobody has to accept anything, and the picture shows where the two don't agree. Here, the simulation of a tank runs empty too
slowly:

![](wavesnap/src/snapshots/diff__tank.svg)

The [example with a motor](examples/simulation) explains how this works, from a CSV file with a measurement to the picture.

## Get started

```sh
cargo add --dev wavesnap
cargo install cargo-wavesnap
```

1. **Run the test.** It fails, because nothing has been accepted yet.
2. **Review the recording** with `cargo wavesnap review`. `a` accepts it.
3. **Commit the new files** in `snapshots/`. The `.wave` file is the recording, and the `.svg` file is its picture.

If the test fails later on, review it again. Either you have found a mistake, or you accept the new recording:

![](docs/media/review.gif)

Recordings that wait for a review don't belong into the repository. Add this to your `.gitignore`:

```gitignore
*.wave.new
*.svg.new
*.diff.svg
*.review
*.agree.new
```

Rust compiles tests without optimization. With long recordings, such as a measurement with many thousand values, a test can take
some seconds then. If you add this to the `Cargo.toml` of your workspace, wavesnap alone is compiled with optimization, and is
several times as fast:

```toml
[profile.dev.package.wavesnap]
opt-level = 3
```

## Documentation

| | |
|---|---|
| [Concepts and API](https://docs.rs/wavesnap) | from a signal to a review, step by step |
| [Control technology](examples/control) | eight chapters teaching Pole-Zero, Root Locus, Bode, Nyquist and custom `Representation`s |
| [Servo axis](examples/servo) | everything that wavesnap can do, with the tests of one machine |
| [Press, cam, gantry and Bode plot](examples/over) | comparing over a position, an angle, a path or a frequency instead of over time |
| [Motor and its simulation](examples/simulation) | comparing two recordings with each other, such as a measurement from a CSV file and a simulation |
| [Small examples](https://docs.rs/wavesnap/latest/wavesnap/examples/) | timers, a PID controller, SPI and others, on one page each |
| [`cargo-wavesnap`](cargo-wavesnap) | all commands, and how to review a branch |
| [Design](docs/design.md) | how wavesnap works inside, and why |

wavesnap needs Rust 1.88 or newer. The library has no dependencies, and the code that you test doesn't have to know it.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
