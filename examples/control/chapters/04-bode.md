# 4. Frequency response and the Bode plot

**Control engineering:** Evaluating the open-loop transfer function along the imaginary axis `s = j * 2 * pi * f` gives the frequency response `L(jw)`: its **gain** in decibels (`20 * log10(|L|)`) and its **phase** in degrees. A closed loop is stable with margin when:

- **Phase margin:** at the **gain crossover** (`gain = 0 dB`), the phase is still well above `-180°`.
- **Gain margin:** at the **phase crossover** (`phase = -180°`), the gain is still well below `0 dB`.

**wavesnap:** Recording `over("frequency")` with logarithmically spaced points gives a logarithmic x-axis automatically. We pair a custom `BodePlot` (`Output::Drawing`) with a custom `MarginTable` (`Output::Table`) on the exact same recording via `View::also`.

## Build `BodePlot` and `MarginTable`

`BodePlot` draws gain and phase with `0 dB` and `-180°` reference lines and crossover markers:

```rust
impl Representation for BodePlot {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        row.curve("gain")
            .reference("gain_limit")
            .interpolation(Interpolation::Linear);
        row.curve("phase")
            .reference("phase_limit")
            .interpolation(Interpolation::Linear);
        row.marker("gain crossover (0 dB)", Edge::below("gain", 0.0));
        row.marker("phase crossover (-180°)", Edge::below("phase", -180.0));
    }
}
```

`MarginTable` finds the gain and phase crossover ticks in `sections(...)` and computes the phase margin (`180 + phase`) and gain margin (`-gain`) in `draw(...)` with `section.real(...)`:

```rust
    fn draw(&self, section: &Section, row: &mut Row) {
        row.value("frequency");
        row.value("gain");
        row.value("phase");
        let margin = match section.key() {
            "gain_crossover" => section
                .real("phase")
                .map(|p| format!("phase margin {:.0}°", 180.0 + p))
                .unwrap_or_default(),
            "phase_crossover" => section
                .real("gain")
                .map(|g| format!("gain margin {:.1} dB", -g))
                .unwrap_or_default(),
            _ => "low-frequency start".to_owned(),
        };
        row.note("margin", &margin);
    }
```

One snapshot attaches `BodePlot`, `MarginTable`, and `NyquistPlot` (Chapter 5) to the same frequency sweep of a PI + PT2 loop with `15 ms` dead time:

```rust
fn bode_and_margins_view() -> View {
    View::of(BodePlot)
        .also("margins", MarginTable)
        .also("nyquist", NyquistPlot::window([-2.2, 1.2], [-2.2, 1.2]))
        .title("Open-loop PI + PT2: Bode plot, stability margins, and Nyquist diagram")
}
```

1. The Bode plot (`ch04_bode__bode_pi_pt2.svg`):

![](../tests/snapshots/ch04_bode__bode_pi_pt2.svg)

2. The stability margin table (`ch04_bode__bode_pi_pt2.margins.svg`):

![](../tests/snapshots/ch04_bode__bode_pi_pt2.margins.svg)

At `4.50 Hz`, gain crosses `0 dB` with `37°` of phase margin (`-143°`). At `7.10 Hz`, phase crosses `-180°` with `9.5 dB` of gain margin (`-9.5 dB`).

## What goes wrong: raising controller gain too far

More than doubling `kp` and `ki` shifts the entire gain curve up by `+7 dB` while leaving the phase untouched. The gain crossover moves past the phase crossover: gain is still above `0 dB` when phase crosses `-180°`, so both margins turn negative and the closed loop becomes unstable:

![](../changes/ch04_bode_high_gain.svg)

---

[Previous: 3. Root Locus](03-root-locus.md) | [Index](../README.md) | [Next: 5. The Nyquist diagram](05-nyquist.md)
