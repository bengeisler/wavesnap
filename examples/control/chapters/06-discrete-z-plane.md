# 6. Discrete-time control (`z`-plane)

**Control engineering:** A PLC runs its control loop at a fixed sample period `Ts`. In discrete time, the stability boundary is no longer the imaginary axis `Re(s) = 0`—it is the **unit circle** `|z| = 1` in the complex `z`-plane (`z = e^(s * Ts)`). Every closed-loop pole must stay strictly inside `|z| < 1`. A controller that is stable at `Ts = 20 ms` can become unstable if the cycle time slows down to `Ts = 60 ms`.

**wavesnap:** We reuse the exact same `PoleZeroPlot` `Representation` from Chapter 2 without changing a single line of it—passing `.reference("unit")` instead of `"zeta_07"`. Because `re` and `im` are dimensionless, the stability circle is automatically round. For the discrete impulse response `h[k]`, `Interpolation::Stem` draws each sample as a vertical stem from zero instead of connecting samples that stand alone.

## Reuse `PoleZeroPlot` in the `z`-plane

The test discretizes a PI loop around a PT1 plant (`tau = 100 ms`, `kp = 3.2`, `ki = 18.0`) at `Ts = 20 ms`, records its two closed-loop poles (`p0`, `p1`), its zero (`z0`), and the unit circle (`unit.re`, `unit.im`):

```rust
    let fast = record_z_plane(0.02);
    let view = View::of(
        PoleZeroPlot::new(["p0", "p1"])
            .zeros(["z0"])
            .reference("unit")
            .window([-1.4, 1.4], [-1.4, 1.4]),
    )
    .title("z-plane poles and zero (Ts = 20 ms vs. Ts = 60 ms)");
    assert_snapshot("z_plane_fast", &fast, &view);
```

At `Ts = 20 ms`, both poles (`p0 = 0.903`, `p1 = 0.257`) and the zero (`z0 = 0.887`) sit well inside the unit circle:

![](../tests/snapshots/ch06_discrete_z_plane__z_plane_fast.svg)

## What goes wrong: slowing the PLC cycle to `Ts = 60 ms`

Keeping the exact same `kp` and `ki` while slowing the sample period from `20 ms` to `60 ms` pushes `p1` across `z = -1` to `z = -1.229`, outside the unit circle. The lines in the diff show how `p0`, `p1` and `z0` moved:

![](../changes/ch06_z_plane_shift.svg)

A pole on the negative real axis outside `|z| = 1` alternates sign on every sample and grows in magnitude.

## Discrete impulse response as stems

A discrete sequence `h[k]` is only defined at integer sample indices `k = 0, 1, 2, ...`—there is no value between samples. Recording over `"sample"` and choosing `Interpolation::Stem` draws a vertical stem from zero at every sample:

```rust
    let impulse_view = View::of(Plot::of(["h"]).interpolation("h", Interpolation::Stem)).title(
        "Discrete impulse response h[k]: Ts = 20 ms decays, Ts = 60 ms alternates and grows",
    );
    let imp_fast = record_discrete_impulse(20);
    let imp_slow = record_discrete_impulse(60);
    assert_snapshot("discrete_impulse_fast", &imp_fast, &impulse_view);
    change("ch06_impulse_unstable", &imp_fast, &imp_slow, &impulse_view);
```

At `Ts = 20 ms`, `h[k]` peaks at `0.640` on sample `1` and decays smoothly toward zero:

![](../tests/snapshots/ch06_discrete_z_plane__discrete_impulse_fast.svg)

At `Ts = 60 ms`, the stems flip sign on every sample and grow to the `±4.0` clamp. Where both stems share the same direction (sample `1`), the shared part stays gray and only the excess is green:

![](../changes/ch06_impulse_unstable.svg)

The time-domain step response confirms the same instability:

![](../changes/ch06_discrete_unstable.svg)

---

[Previous: 5. The Nyquist diagram](05-nyquist.md) | [Index](../README.md) | [Next: 7. One bug in four views](07-four-views.md)
