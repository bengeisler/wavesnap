# 5. The Nyquist diagram (*Ortskurve*)

**Control engineering:** A Nyquist diagram plots `Im L(jw)` over `Re L(jw)` in the complex plane as frequency `w` increases. For a stable open-loop plant, the closed loop is stable if the curve passes to the right of the critical point `(-1, 0)` without encircling it. The distance to `(-1, 0)` shows the true robustness margin—and unlike a rational `s`-plane pole-zero plot, Nyquist handles pure **dead time** `e^(-s * Tt)` exactly.

**wavesnap:** Our custom `NyquistPlot` `Representation` draws `L.re`/`L.im`, the unit circle `unit.re`/`unit.im`, and the critical point `crit.re`/`crit.im` (`Symbol::Cross`) on one dimensionless equal-scale plane. Because a PI integrator sends `L.im -> -inf` at low frequency, `.window([-2.2, 1.2], [-2.2, 1.2])` keeps the view focused around `(-1, 0)` while noting how far `L.im` goes outside. For bounded frequency responses (such as a PT2 plant without an integrator), `row.polar("phase", "magnitude")` plots angle and magnitude directly, and consecutive XY plots in one `Representation` sit side by side automatically.

## Build `NyquistPlot` on the same recording as Bode

`NyquistPlot` needs only six lines inside `draw`:

```rust
impl Representation for NyquistPlot {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        row.xy("L.re", "L.im")
            .reference("unit.re", "unit.im")
            .points("crit.re", "crit.im", Symbol::Cross)
            .window(self.x, self.y);
        row.marker("gain crossover", Edge::below("gain", 0.0));
        row.marker("phase crossover", Edge::below("phase", -180.0));
    }
}
```

With `View::also`, the exact same PI + PT2 frequency sweep from Chapter 4 produces both the Nyquist diagram and the Bode plot without duplicating the `.wave` file:

```rust
fn nyquist_view() -> View {
    View::of(NyquistPlot::window([-2.2, 1.2], [-2.2, 1.2]))
        .also("bode", BodePlot)
        .title("Nyquist diagram of PI + PT2 with transport dead time")
}
```

![](../tests/snapshots/ch05_nyquist__nyquist_safe.svg)

Look at what the picture shows:

- `unit` is a true circle (equal scale because neither axis has a unit).
- `gain crossover` sits right on the unit circle `|L| = 1`; the angle from the negative real axis to that point is the `37°` phase margin.
- `phase crossover` crosses the negative real axis to the right of `crit` (`-1, 0`).
- Below the plot, `outside: L.im to -4.830` reports the clipped low-frequency integrator tail.

## What goes wrong: extra transport dead time spirals into `(-1, 0)`

Pure dead time `e^(-s * Tt)` leaves `|L(jw)| = 1` unchanged at every frequency, so the gain curve of a Bode plot does not move at all. In the Nyquist diagram, increasing dead time from `15 ms` to `55 ms` rotates the curve clockwise around the origin until it sweeps *left* of `crit` (`-1, 0`), making the closed loop unstable:

![](../changes/ch05_nyquist_dead_time.svg)

Notice the bottom of the diff: because `L.im` also differs outside the clipped window (`-4.853`), wavesnap automatically draws the `L.re` and `L.im` curves over frequency below the Nyquist plot so nothing outside the window is ever hidden.

## Polar plot and side-by-side XY planes

A plant without an integrator has finite magnitude at every frequency. Instead of converting `(angle, magnitude)` into Cartesian `(Re, Im)` first, `row.polar("phase", "magnitude")` (or `XyPlot::polar`) plots the recorded phase angle (unit `°`, `deg` or `rad`) and magnitude directly with concentric rings and angle spokes. Placing two planes in one `Representation` lays them out side by side automatically:

```rust
/// Shows the same PT2 frequency response side by side: polar `(phase, magnitude)` and Cartesian `(Re, Im)`.
#[derive(Debug)]
struct PolarAndCartesian;

impl Representation for PolarAndCartesian {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        row.polar("phase", "magnitude");
        row.xy("G.re", "G.im");
    }
}
```

For the PT2 plant at `zeta = 0.45`, the curve starts at `(0°, 1.0)` at low frequency, peaks at `1.24` near `-90°`, and spirals into the origin at high frequency:

![](../tests/snapshots/ch05_nyquist__pt2_polar.svg)

Dropping damping to `zeta = 0.22` nearly doubles the resonance peak to `2.33`:

![](../changes/ch05_pt2_polar_resonance.svg)

---

[Previous: 4. Frequency response and the Bode plot](04-bode.md) | [Index](../README.md) | [Next: 6. Discrete-time control (z-plane)](06-discrete-z-plane.md)
