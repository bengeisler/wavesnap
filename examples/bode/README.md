# Your own plot: a Bode plot

wavesnap can draw curves over time, tables and sequence diagrams. Some fields have pictures of their own that everybody there
can read. You can teach wavesnap to draw them, and this example shows how, with a Bode plot.

- [Why a Bode plot?](#why-a-bode-plot)
- [Record the measurement](#record-the-measurement)
- [Write the plot](#write-the-plot)
- [See what changed](#see-what-changed)
- [Change it to what you need](#change-it-to-what-you-need)

## Why a Bode plot?

A motor moves a load with a toothed belt, and a controller keeps the speed of the motor at its setpoint. The belt is a bit
elastic, so motor and load can vibrate against each other, 80 times per second. To prevent this, the controller has a filter
that weakens this frequency. Controller, filter and axis are in [`src/lib.rs`](src/lib.rs).

Until now, the controller ran every 2 ms. Somebody changes this to 1 ms, so that it reacts faster. This is what the speed does
when the setpoint jumps from 0 to 10 rad/s, before (red) and after the change (green):

![](changes/step.svg)

The axis now vibrates. But this picture doesn't say where the vibration comes from, and it fades away, so you may think that
it does no harm. A Bode plot answers two more questions: which frequencies are to blame, and how close is the axis to a
vibration that never ends?

For this, the test sends vibrations of 1 to 200 Hz through the controller and the axis, one after the other. For each
frequency, it measures two values:

- The **gain** says how strong the vibration is when it comes out. At 0 dB, it is as strong as before.
- The **phase** says how late it comes out. At -180°, it is late by half a period.

The speed goes back into the controller. If a vibration is late by half a period, the controller pushes at just the wrong
moment and makes it stronger. So where the phase falls below -180°, the gain has to be well below 0 dB. Otherwise the
vibration never ends.

## Record the measurement

A recording has ticks. Usually they are points in time, but here each tick is one of the frequencies. The frequency is a
signal like the others. The two limits are recorded as well, so that the plot can show them:

```rust
let responses = measure(&controller(cycle, cycle_of_filter), cycle);
let mut rec = Recorder::new(Timebase::ticks());
for (t, response) in (0..).zip(&responses) {
    rec.tick(t);
    rec.sample_with("", response, |s, response| {
        sample!(s, response => {
            frequency: prec(2).unit("Hz"),
            gain: prec(1).unit("dB").tolerance(0.5),
            phase: prec(0).unit("°").tolerance(5.0),
        });
        s.field("gain_limit", 0).unit("dB");
        s.field("phase_limit", -180).unit("°");
    });
}
```

Without a view, wavesnap draws every signal as a curve of its own:

![](tests/snapshots/speed__plain.svg)

All data is there, and the test already works. But nobody would recognize a Bode plot in it. To read the gain at 80 Hz, you
first have to find out which tick that is.

## Write the plot

A picture of your own is a type that implements `Representation`. `output` says that it is a drawing and not a table, and
`draw` says what is in it:

```rust
/// Gain and phase over the frequency.
#[derive(Debug)]
struct Bode;

impl Representation for Bode {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        row.axis("frequency");
        row.curve("gain")
            .interpolation(Interpolation::Linear)
            .reference("gain_limit");
        row.marker("gain falls below 0 dB", Edge::below("gain", 0.0));
        row.curve("phase")
            .interpolation(Interpolation::Linear)
            .reference("phase_limit");
        row.marker("phase falls below -180°", Edge::below("phase", -180.0));
    }
}
```

- `axis` writes the frequency along the x-axis instead of the ticks. All ticks are equally wide. In this measurement, each
  frequency is larger than the last by about the same factor, so the axis is logarithmic, as it should be in a Bode plot.
- `curve` adds a plot for a signal. `Interpolation::Linear` connects the measured values with straight lines, and
  `reference` draws the limit as a thin line in the same plot.
- `marker` marks each place where something happens, here where a curve falls below its limit.

The test uses it like any other view:

```rust
let recording = frequency_response(MS_2, MS_2);
assert_snapshot("bode", &recording, &View::of(Bode));
```

![](tests/snapshots/speed__bode.svg)

The phase falls below -180° at 112 Hz. There, the gain is about -13 dB, so this axis is far from a vibration that never ends. The
dip at 45 Hz belongs to the belt, and the filter keeps the gain low at 80 Hz.

## See what changed

You don't have to write anything for the comparison. wavesnap draws the accepted and the new recording with your plot, and
marks where the test fails. This is the same change as above, from 2 to 1 ms:

![](changes/bode.svg)

Now you can see both answers:

- **Which frequency is to blame?** At 80 Hz, the gain now has a peak above 0 dB, and there is a new dip at 160 Hz. So the
  filter weakens the wrong frequency. It still calculates with a cycle of 2 ms, but is called twice as often, so it works at
  twice the frequency.
- **How close is it?** Where the phase falls below -180°, at 90 Hz, the gain is only 3 dB below its limit. This is a factor of
  1.4. With a controller that is set a bit sharper, the vibration would never end.

The filter has to know the new cycle as well. Then the gain is 17 dB below the limit, and the faster controller is better than
the old one.

The same plot is also in the terminal, in `cargo wavesnap review` and on the web page of `cargo wavesnap report`:

```text
gain [dB]                26.0 ┤⠉⠙⠒⠲⠤⠤⢤⣀⣀⣀
                            0 ┤⠄⠄⠄⠄⠄⠄⠄⠄⠄⠌⠍⠍⠝⠖⠖⠖⠶⠤⠤⢤●⣄⣄⣄⠄⠄⠄⠄⠄⠄⠄⠄⠄⠄⠄⠄⠄⠄⠄⠄⠄⠄⠄⠄⠄⠄⠄ gain_limit
                        -20.0 ┤                    ┊  ⠈⠉⠉⠙⠒⠲⠤⢤⣀    ⣀⡤⠤⠶⠤⠤⠤⢤⣀
                        -34.9 ┤                    ┊          ⠈⠹⣤⠖⠋⠁       ⠈⠉⠉
gain falls below 0 dB                              │

phase [°]                 -47 ┤                                 ⢀⡏⠙⠲⢤⡀
                         -180 ┤⡒⡒⡒⡒⡒⡒⡋⡉⡉⡉⡉⡉⡉⡉⡉⡉⡉⡉⡉⡉⡉⡉⡉⡉⡙⡒⡒⡒⡲⡤⡤⣤⣠⡞⡀⡀⡀⡀⡙⡲⣄⡀⡀⡀⡀⡀⡀ phase_limit
                         -200 ┤                                        ⠈●⠲⣄
                         -328 ┤                                         ┊ ⠈⠙⢦⣀
phase falls below -180°                                                 │
                              └┬─────┬───────┬─────┬─────┬───────┬─────┬──────
frequency [Hz]                 1     2       5     10    20      50    100
```

## Change it to what you need

Your plot only names the signals. wavesnap reads and writes their values, and draws signals that differ even if you forgot
them. So a mistake in your plot can't hide a change, and if you improve it later, no test fails.

Other plots work in the same way. For example, you can draw the torque of a motor over its speed. You can also build your own
tables and sequence diagrams. The [servo example](../servo/README.md#make-your-own-table) has such a table, and the
documentation of [`Row`](https://docs.rs/wavesnap/latest/wavesnap/struct.Row.html) lists everything that you can use.

To try it, go to the test `bode` in [`tests/speed.rs`](tests/speed.rs) and replace `frequency_response(MS_2, MS_2)` by
`frequency_response(MS_1, MS_2)`. The first value is the cycle of the controller, the second one is what the filter calculates
with. Then look at the difference:

```sh
cargo test -p bode
cargo wavesnap review
```
