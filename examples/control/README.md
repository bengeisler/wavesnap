# Control technology with wavesnap

This tutorial teaches classical control engineering and shows how to build your own diagram types in wavesnap. Every diagram—Pole-Zero plot (*Pol-Nullstellenplot*), Root Locus (*Wurzelortskurve*), Bode plot, stability margin table and Nyquist diagram (*Ortskurve*)—is implemented as a reusable `Representation` in [`tests/diagrams/mod.rs`](tests/diagrams/mod.rs).

The models live in [`src`](src) with zero wavesnap dependency: complex arithmetic, a polynomial root finder, a PT2 plant, and a two-mass elastic drive with a digital notch filter. Every code block and picture in the chapters comes directly from the tests in [`tests`](tests).

## Chapters

| # | Chapter | Control engineering | wavesnap / custom diagram |
|---:|---|---|---|
| 1 | [Step response and damping](chapters/01-time-domain.md) | PT2 damping (`zeta = 0.70` vs. `0.18`), rise time, overshoot, actuator saturation | `Plot`, `reference`, `ruler`, `marker`, `assert_agree`, `Plot::difference` |
| 2 | [The Pole-Zero plot (*Pol-Nullstellenplot*)](chapters/02-pole-zero.md) | Complex `s`-plane, decay rate, oscillation frequency, `zeta = 0.707` cone, instability at `Re(s) > 0` | Custom `PoleZeroPlot` (`row.xy_points`, `Symbol::Cross`/`Circle`, `.reference`, pole-shift diff lines) |
| 3 | [Root Locus (*Wurzelortskurve*)](chapters/03-root-locus.md) | Sweeping gain `K`, branches crossing `Re(s) = 0`, stabilizing with a D-zero | Custom `RootLocus` (`rec.over("K")`, multi-branch `row.xy` + `.path`, branch tracking, gain markers) |
| 4 | [Frequency response and the Bode plot](chapters/04-bode.md) | Open-loop `L(jw)`, gain in dB, phase in degrees, gain margin and phase margin | Custom `BodePlot` + custom `MarginTable` over `rec.over("frequency")` via `View::also` |
| 5 | [The Nyquist diagram (*Ortskurve*)](chapters/05-nyquist.md) | Complex `L(jw)` plane, unit circle, critical point `(-1, 0)`, dead-time spiral, PT2 polar plot | Custom `NyquistPlot` via `View::also`, `.window(...)`, `row.polar`, automatic side-by-side XY planes |
| 6 | [Discrete-time control (`z`-plane)](chapters/06-discrete-z-plane.md) | Sampling period `Ts`, stability inside `|z| < 1`, discrete impulse response `h[k]`, unstable pole at `Ts = 60 ms` | Reusing `PoleZeroPlot` with unit circle `unit.re`/`unit.im`, `Interpolation::Stem`, step-response diff |
| 7 | [One bug in four views](chapters/07-four-views.md) | Two-mass elastic resonance (80 Hz) + stale 2 ms notch filter running at 1 ms | Time `Plot` (`Plot::together`), `BodePlot`, `NyquistPlot`, and `z`-plane `PoleZeroPlot` side by side |
| 8 | [Building your own diagram type](chapters/08-custom-diagrams.md) | Anatomy of all four diagrams (~25–50 lines each) | `Representation` trait, declarative `Row` blocks, `.re`/`.im` axis naming, `check()` |

## Run it yourself

```sh
cargo test -p control
cargo doc -p control --no-deps --open
```
