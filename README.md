# wavesnap

wavesnap tests how a system behaves over time, for example a motor, a valve or a protocol. It compares the data, and it shows
you a picture of what has changed.

## Why wavesnap

A vertical axis is switched on. Its brake must not open before the motor holds the load. Now somebody changes the code, and
the brake opens 40 ms too early. Would your tests notice?

**With assertions**, you only find what you have thought of. 100 ms later, the brake is open, the motor holds the load, and the
position is almost right again. A test that only looks at the end passes.

**A snapshot test** compares everything with an accepted result, so it does notice. But most tools show you text. Here, 64 of
100 lines are different, and they look like this:

```diff
-Cycle { t: 52, state: SwitchedOn, brake_opens: false, torque: 13.0, position: 0.0 }
-Cycle { t: 53, state: SwitchedOn, brake_opens: false, torque: 14.0, position: 0.0 }
+Cycle { t: 52, state: SwitchedOn, brake_opens: true, torque: 15.0, position: -0.02 }
+Cycle { t: 53, state: SwitchedOn, brake_opens: true, torque: 18.0, position: -0.03 }
```

Do you see what happens to the axis? It is easy to accept this without really reading it.

**wavesnap** shows you the same change like this. What was accepted is red, and what is new is green:

![](examples/servo/changes/power_on.svg)

The brake opens too early, the axis sags by 0.26 mm, and the motor catches it.

### What makes it different

Most snapshot tools compare what they show you, a text or an image. If you change how it looks, the tests fail, although the
system does the same as before. And if you can't make out a change, you accept it without knowing.

wavesnap keeps the two apart. It compares the recorded data, and the picture is only there for you. You can rely on two things:

> **If only the picture changes, no test fails.** You can choose another view, a better title or another order at any time.
>
> **If the data changes, you always see it.** The change is drawn in the picture, and if it is too small to see, it is drawn
> again, but larger. What can't be drawn is written below, such as another unit. This is also true for signals that you have
> left out of the picture.

So if you approve the picture, you approve the data. wavesnap's own tests check this: they change single values in random
recordings, and then measure in the finished image whether you can see it.

| | finds what you didn't think of | shows what has happened | can look different without failing |
|---|---|---|---|
| Assertions | no | no | – |
| Snapshots of text | yes | hardly, if there are many values | no |
| Comparing images | only what is visible | yes | no |
| **wavesnap** | **yes** | **yes** | **yes** |

If you test single values and not what happens over time, you don't need wavesnap. [`insta`](https://insta.rs) is a good choice
for that.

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

## One recording, different pictures

You choose the picture that explains best what happens. The boiler above is drawn as curves. This is the same recording as a
table, with `View::of(Table::of(["heater"]))`. Now you can read how long the heater is on and off:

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

Curves and the table belong to the same data, so you can switch between them without a new review. wavesnap also says what is
missing in the picture, here the temperature. If it changes, the test fails all the same and says so.

There are also sequence diagrams, and you can write a view of your own. It can't show anything wrong, because it only names
the signals. wavesnap fills in the values and marks what has changed.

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

If the time isn't what matters, you can compare over something else: a press over its position, a cam over the angle of the
master, or a controller over the frequency, as a Bode plot. The [example for this](examples/over) shows all three.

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
