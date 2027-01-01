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

## Data and pictures

A computer compares data, but a person looks at a picture. wavesnap keeps the two apart, and this is the idea behind
everything else:

- **The recording is the data.** It alone decides whether a test passes. It is a text file, so you can also read its changes
  in a pull request.
- **The view is a picture of the data.** You choose the one that explains best what happens. It can never make a test fail.

The boiler above is drawn as curves. This is the same recording as a table, with `View::of(Table::of(["heater"]))`. You don't
see the temperature any more, but you can read how long the heater is on and off:

| @ \[s\] | for \[s\] | heater |
|---|---|---|
| 0 | 20 | 0 |
| 20 | 25 | 1 |
| 45 | 51 | 0 |
| 96 | 26 | 1 |
| 122 | 52 | 0 |
| 174 | 6 | 1 |
| 180 | ■ |  |

not shown: temperature

For this to work, you have to be able to rely on the picture:

> If you approve the picture, you approve the data.

So a view can't hide anything. What it leaves out is listed below the picture, here the temperature. If such a signal
changes, the test fails all the same and says so. You can even write your own view: it only names the signals, and wavesnap
fills in the values and marks what has changed.

For you, this means:

- **Record what matters, and leave out the rest.** Everything you record can make the test fail.
- **Improve a picture whenever you like.** A better title or another order of the signals doesn't need a new review.

## Other decisions

- **A difference always looks the same**, in the terminal, in images and in the browser: red is gone, green is new, and gray
  hasn't changed.
- **Time is exact.** If something happens one cycle later, the test fails. Only values can have a tolerance.
- **The tolerance belongs to the test.** Nobody can loosen a test by accepting a recording.
- **Your code doesn't have to know wavesnap.** Only the test does, and the library has no dependencies.
- **The same test gives the same files on every computer.** Numbers are rounded once, when they are recorded.

The [design document](docs/design.md) explains the reasons, and also what we tried and rejected.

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
- [Design](docs/design.md): how it works inside, and why it is made like this

wavesnap needs Rust 1.88 or newer.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
