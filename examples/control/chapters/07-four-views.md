# 7. One bug in four views

**Control engineering:** A servo motor connected to a load through an elastic belt forms a two-mass oscillator with a resonance at `80 Hz`. A digital biquad notch filter at `80 Hz` suppresses that resonance so the speed loop can stay fast and stable.

Now suppose someone upgrades the controller cycle from `2 ms` to `1 ms` for better performance, but forgets to update the notch filter's `dt` parameter from `0.002` to `0.001`. The digital filter still expects a `2 ms` tick, so running it twice as fast moves its notch from `80 Hz` to `160 Hz`—leaving the `80 Hz` belt resonance completely exposed.

**wavesnap:** This chapter puts all four diagram types side by side on that single bug: a time-domain `Plot` (using `Plot::together` to draw `motor_speed` and `load_speed` on one shared `rad/s` axis), our custom `BodePlot` + `NyquistPlot` (`View::also`), and our custom `z`-plane `PoleZeroPlot`.

## 1. Time domain: what the operator sees

In the accepted step response, `Plot::together(["motor_speed", "load_speed"])` places motor speed and load speed on the same `rad/s` axis with `setpoint` as a reference, so the slight elastic lag between motor and load is visible directly:

```rust
    let step_view = View::of(
        Plot::of(["motor_speed", "load_speed", "torque"])
            .together(["motor_speed", "load_speed"])
            .reference("motor_speed", "setpoint")
            .interpolation("motor_speed", Interpolation::Linear)
            .interpolation("load_speed", Interpolation::Linear)
            .interpolation("torque", Interpolation::Linear),
    )
    .title("Two-mass elastic drive: 1 ms cycle with an 80 Hz notch filter");
```

![](../tests/snapshots/ch07_four_views__two_mass_step.svg)

With the stale `2 ms` notch filter, both speeds ring violently at `80 Hz` instead of settling cleanly to `10 rad/s`. Because both curves in the `together` group differ, wavesnap gives each one its own row with the other gray behind it so the two diffs never tangle:

![](../changes/ch07_step.svg)

Time alone tells you *that* it oscillates, not *why*.

## 2. Bode plot: where the resonance and the notch actually sit

The Bode diff exposes the cause in one glance: the green gain curve has an unattenuated resonance peak right at `80 Hz` (above `0 dB` near `-180°`), while the notch dip moved up to `160 Hz`:

![](../changes/ch07_bode.svg)

## 3. Nyquist diagram: how close the resonance comes to `(-1, 0)`

From the exact same frequency recording (`View::also`), the Nyquist diagram shows the `80 Hz` resonance loop ballooning out towards `crit` (`-1, 0`):

![](../changes/ch07_nyquist.svg)

## 4. `z`-plane Pole-Zero plot: the root cause inside the filter

Looking directly at the notch filter's poles (`p0`, `p1`) and zeros (`z0`, `z1`) in the `z`-plane explains the factor of two:

- Designed for `1 ms` (`80 Hz` at `1 kHz` sample rate), the zeros sit at `0.856 ± 0.470j` (angle `28.8°` on the unit circle).
- Left at the `2 ms` design, the zeros sit at double the digital angle (`57.6°`), which corresponds to `160 Hz` when clocked at `1 ms`:

![](../changes/ch07_notch_z_plane.svg)

---

[Previous: 6. Discrete-time control (z-plane)](06-discrete-z-plane.md) | [Index](../README.md) | [Next: 8. Building your own diagram type](08-custom-diagrams.md)
