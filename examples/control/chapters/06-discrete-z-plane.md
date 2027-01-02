# 6. Discrete-time control (`z`-plane)

**Control engineering:** A PLC runs its control loop at a fixed sample period `Ts`. In discrete time, the stability boundary is no longer the imaginary axis `Re(s) = 0`—it is the **unit circle** `|z| = 1` in the complex `z`-plane (`z = e^(s * Ts)`). Every closed-loop pole must stay strictly inside `|z| < 1`. A controller that is stable at `Ts = 20 ms` can become unstable if the cycle time slows down to `Ts = 60 ms`.

**wavesnap:** We reuse the exact same `PoleZeroPlot` `Representation` from Chapter 2 without changing a single line of it—passing `.reference("unit")` instead of `"zeta_07"`. Because `re` and `im` are dimensionless, the stability circle is automatically round.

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

A pole on the negative real axis outside `|z| = 1` alternates sign on every sample and grows in magnitude. The time-domain step response confirms it immediately:

![](../changes/ch06_discrete_unstable.svg)

---

[Previous: 5. The Nyquist diagram](05-nyquist.md) | [Index](../README.md) | [Next: 7. One bug in four views](07-four-views.md)
