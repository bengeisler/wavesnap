# wavesnap

wavesnap tests how a system behaves over time, for example a motor, a valve or a protocol.

A test runs the system cycle by cycle and records some of its signals. The first time, you look at the picture and accept
it. After that, the test compares every new recording with the accepted one. If something has changed, it fails and draws
both.

Here, the brake of a servo axis opens before the motor holds the load. The accepted recording is red, the new one is
green, and you can see how the axis sags:

![](examples/servo/changes/power_on.svg)

## A test

This boiler keeps its water between 60 and 65 °C. The test lets it run for three minutes and records both of its fields:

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

![](wavesnap/src/snapshots/doc__boiler.svg)

The boiler itself is in the [documentation](https://docs.rs/wavesnap), where you can also read how to record something that
isn't a struct.

## Getting started

```sh
cargo add --dev wavesnap
cargo install cargo-wavesnap
```

1. Write a test like the one above and run `cargo test`. It fails, because nothing has been accepted yet.
2. Run `cargo wavesnap review`. It shows the recording, and you accept it with `a`.
3. Commit the new files in `snapshots/`. The `.wave` file is the recording, and the `.svg` or `.md` file is its picture.

When a later change makes the test fail, run `cargo wavesnap review` again. Either you have found a mistake, or you accept
the new recording:

![](docs/media/review.gif)

While a recording waits for your review, there are some more files. Add them to your `.gitignore`:

```gitignore
*.wave.new
*.svg.new
*.md.new
*.diff.svg
*.diff.html
*.review
```

## What else it can do

The [servo example](examples/servo) goes through all of this, with pictures:

- measure the time between two events
- allow small differences, and only in some parts of a recording if you like
- draw messages as a sequence diagram, and steps as a table
- draw a value together with its setpoint or a limit
- review everything in the browser
- check in CI whether a branch has weakened a test

The [small examples](https://docs.rs/wavesnap/latest/wavesnap/examples/) show one thing each, such as timers, a PID
controller or SPI.

## More

- [Documentation of `wavesnap`](https://docs.rs/wavesnap)
- [`cargo-wavesnap`](cargo-wavesnap): all commands, the web page, and how to review a branch
- [Design](docs/design.md): how it works, and why it is made like this

wavesnap needs Rust 1.88 or newer.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
