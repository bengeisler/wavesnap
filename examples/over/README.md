# Compare over something other than time

## The concept

**A test compares two recordings where something is the same.** By default, this is the time: the value after 300 ms is compared
with the accepted value after 300 ms. This is right if it matters *when* something happens.

**For many machines, something else has to be the same.** If such a machine runs faster, everything happens earlier, and a
comparison over time fails everywhere, although nothing is wrong.

| | What has to be the same |
|---|---|
| Press | the position |
| Cam | the angle of the master |
| Gantry on a path | the distance along the path |
| Frequency response (Bode plot) | the frequency |

**`over` tells the recorder which signal this is.** The recording then consists of points, and each one belongs to a value of
this signal. There are two ways to get them:

| | A point is | Use it if |
|---|---|---|
| `rec.over("position").every(0.5)` | every 0.5 mm | the test records over time. wavesnap calculates the values at the points |
| `rec.over("frequency")` | every tick | the test doesn't measure over time at all |

**Points with the same value are compared with each other.** If the signal goes up and down again, the way up is compared with the
way up, and the way down with the way down. If one of the recordings lacks a point, the test fails.

**The signal can have a tolerance as well.** A value is then fine if it fits the accepted curve somewhere within this distance.
This helps where a curve is steep, because a small shift there already makes a large difference.

**Nothing gets lost between two points.** If a force has a peak there, or a valve opens for a moment, this gets a point of its
own, exactly where it happens. The same applies if something changes while the machine stands still.

### Good to know

- **Numbers with decimals are calculated** at a point, as if they changed steadily from one cycle to the next. If a value jumps,
  such as a limit that the program sets, say so with `hold()`. Everything else keeps the value of the cycle before.
- **An angle that starts again at 0°** needs `rec.over("master").every(2.0).modulo(360.0)`. Otherwise, this looks as if the
  machine turned backwards.
- **All points are equally far apart in the picture.** The axis is logarithmic if each value is larger than the last by the same
  factor.

The four examples below are simulated in [`src`](src), and their tests are in [`tests`](tests).

## Example: a press, over the position

A press goes 50 mm down and up again, and bends a part on its way. The test records position and force in every cycle, and
compares them over the position.

The press does one stroke after the other, and waits for the next part in between. The test only needs the first stroke. So the
recording starts when the press leaves the top, and ends when it is there again. `before(1)` adds the last cycle at 0 mm:

```rust
let mut rec = Recorder::new(Timebase::cycles(MS));
rec.over("position").every(0.5);
rec.trigger(Edge::above("position", 0.0))
    .before(1)
    .until(Edge::becomes("position", 0.0));
```

Both signals have a tolerance:

```rust
sample!(s, press => {
    position: prec(1).unit("mm").tolerance(0.2),
    force: prec(1).unit("kN").tolerance(0.5),
});
```

Now the press runs faster, and the part is 2 mm too high. Compared over the position, only the part is left: the force begins
at 36 instead of 38 mm. The blue band is wider where the force rises, because of the ±0.2 mm:

![](changes/press.svg)

Compared over time, the same change looks like this:

![](changes/press_time.svg)

Here something is in the way of the press between 20.1 and 20.4 mm. The regular points are at 20.0 and 20.5 mm, so wavesnap adds
one for the peak:

![](changes/obstacle.svg)

## Example: a cam, over the angle of the master

A pusher follows a cam: its position depends on the angle of the machine, which is the master. The setpoint takes 5 ms to the
pusher, so it is always a bit behind the cam.

```rust
let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
rec.over("master").every(2.0);
```

Now the machine runs at 120 instead of 60 rpm, and the setpoint takes 10 ms. The speed of the machine doesn't matter for the
comparison, but the pusher is too far behind the cam (thin line):

![](changes/pusher.svg)

## Example: a gantry, over the distance along its path

A gantry applies a sealing bead along the edge of a housing. The bead has to be in the right place, but it doesn't matter how
fast the gantry is. So the test compares over the distance that the gantry has moved along its path:

```rust
rec.over("distance").every(1.0);
```

`XyPlot` draws one signal over another, here the path:

```rust
let view = View::of(XyPlot::of("x", "y"));
```

![](tests/snapshots/gantry__gantry.svg)

Now the gantry doesn't stop at the corners any more, but gets around them in a wide curve. It is faster as well, but you only
see what matters, the corners without a bead:

![](changes/gantry.svg)

Compared over time, the test also fails if the path is the same, but the gantry is faster. The path can't show this, so the
curves over time are below it:

![](changes/gantry_time.svg)

## Example: a Bode plot, over the frequency

A Bode plot shows how a control loop reacts to vibrations. For each frequency, it has two values:

- The **gain** is how strong a vibration is after it has gone through the loop once. At 0 dB, it is as strong as before.
- The **phase** is how late it is. At -180°, it is late by half a period, so the controller makes it stronger.

The loop is stable if the gain is below 0 dB where the phase falls below -180°. The further below, the better.

This loop controls the speed of a motor that moves a load with a toothed belt. The belt is elastic, so motor and load can vibrate against each other with 80 Hz. The
controller has a filter that weakens this frequency. The test measures one frequency after the other, and records the two
limits as signals:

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

The view draws the limits as references, and marks where the curves fall below them:

```rust
fn bode_plot() -> View {
    let plot = Plot::of(["gain", "phase"])
        .reference("gain", "gain_limit")
        .reference("phase", "phase_limit")
        .marker("gain falls below 0 dB", Edge::below("gain", 0.0))
        .marker("phase falls below -180°", Edge::below("phase", -180.0));
    View::of(plot)
}
```

![](tests/snapshots/bode__bode.svg)

Now the controller runs every 1 ms instead of every 2 ms, but the filter still calculates with 2 ms. So it weakens 160 instead
of 80 Hz. At 80 Hz, the gain has a peak, and where the phase falls below -180°, it is only 3 dB below its limit:

![](changes/bode.svg)

Over time, you only see that the speed vibrates after a new setpoint, but neither why nor how close the loop is to its limit:

![](changes/step.svg)

The plot of the accepted recording in the terminal:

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
