# Compare over position, angle or frequency

wavesnap usually compares what happened at the same time. For some machines, the time isn't what matters: a press has to reach
its force at the right position, no matter how fast it gets there. In this case, tell the recorder over which signal to
compare. This example shows it with three simulated machines:

- [A press: over the position](#a-press-over-the-position)
- [Allow small differences in the position](#allow-small-differences-in-the-position)
- [A cam: over the angle of the master](#a-cam-over-the-angle-of-the-master)
- [A Bode plot: over the frequency](#a-bode-plot-over-the-frequency)
- [Good to know](#good-to-know)

The machines are in [`src`](src), and the tests are in [`tests`](tests).

## A press: over the position

A press goes 50 mm down and up again, and bends a part on its way. Somebody makes the press faster, and at the same time, the
part is 2 mm too high. This is the difference if the test compares over time:

![](changes/press_time.svg)

Everything differs, because the press is faster. That the part is too high is hidden in there. What matters is the force at
each position, so the test says this to the recorder:

```rust
let mut rec = Recorder::new(Timebase::cycles(MS));
rec.over("position").every(0.5);
```

The rest stays the same. The test still records the position and the force in every cycle. wavesnap then works out the force
at every 0.5 mm, and compares it at the same position:

![](changes/press.svg)

Now only the part is left: the force begins at 36 instead of 38 mm. If the press is only faster, the test passes.

The axis goes to 50 mm and back to 0, because the press does. The way down is compared with the way down, and the way up with
the way up.

## Allow small differences in the position

No two parts are exactly the same. If one is 0.2 mm higher, the force begins 0.2 mm earlier. Because it rises steeply, it is
then quickly off by more than the tolerance of ±0.5 kN. So the position has a tolerance as well:

```rust
sample!(s, press => {
    position: prec(1).unit("mm").tolerance(0.2),
    force: prec(1).unit("kN").tolerance(0.5),
});
```

A force is now fine if it fits the accepted curve somewhere within ±0.2 mm. In the picture above, this makes the blue band
wider where the force rises. Where the force stays the same, it makes no difference.

## A cam: over the angle of the master

A pusher follows a cam. Its position depends on the angle of the machine, which is called the master. The setpoint takes 5 ms
to the pusher, so it is always a bit behind the cam. The test takes a point every 2°:

```rust
let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
rec.over("master").every(2.0);
```

Now the machine runs at 120 instead of 60 rpm, and the setpoint even takes 10 ms. The thin line is the cam:

![](changes/pusher.svg)

The pusher is now too far behind. That the machine is twice as fast doesn't matter for the comparison. So you can use one
accepted recording for all speeds.

## A Bode plot: over the frequency

A motor moves a load with a toothed belt, and a controller keeps the speed of the motor at its setpoint. The belt is a bit
elastic, so motor and load can vibrate against each other, 80 times per second. To prevent this, the controller has a filter
that weakens this frequency.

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

Here, the test doesn't record over time at all. Each tick is one of the frequencies, so `every` isn't needed:

```rust
let mut rec = Recorder::new(Timebase::ticks());
rec.over("frequency");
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

The view adds the two limits as thin lines, and marks where the curves fall below them:

```rust
fn bode_plot() -> View {
    let plot = Plot::of(["gain", "phase"])
        .interpolation("gain", Interpolation::Linear)
        .interpolation("phase", Interpolation::Linear)
        .reference("gain_limit", "gain")
        .reference("phase_limit", "phase")
        .marker("gain falls below 0 dB", Edge::below("gain", 0.0))
        .marker("phase falls below -180°", Edge::below("phase", -180.0));
    View::of(plot)
}
```

![](tests/snapshots/bode__bode.svg)

The phase falls below -180° at 112 Hz. There, the gain is about -13 dB, so this axis is far from a vibration that never ends.
The dip at 45 Hz belongs to the belt, and the filter keeps the gain low at 80 Hz.

This is the change from 2 to 1 ms:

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

## Good to know

- **Only what happens at the points is recorded.** If the press stands still and the force drops in the meantime, you don't see
  it. Record such a part over time, in a test of its own.
- **Points are equally far apart in the picture.** The axis of the Bode plot is logarithmic because the test measures at such
  frequencies.
- **An angle has to go on beyond 360°.** If it jumps back to 0°, this looks as if the machine turned backwards.
- **Numbers between two cycles are calculated** if they have decimals. States, bools and whole numbers keep the value of the
  cycle before.

To try it, change a number in one of the tests, and look at the difference:

```sh
cargo test -p over
cargo wavesnap review
```
