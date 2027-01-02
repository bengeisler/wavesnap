# 9. Torque–speed envelope and position domain

**CiA 402:** Two checks in drive commissioning do not belong on a time axis: checking whether torque (`0x6077`) stays inside the motor's datasheet curve at every speed (`0x606C`), and finding mechanical friction or cam loads at a given position (`0x6064`) even when Profile Velocity (`0x6081`) changes.

**wavesnap:** `XyPlot` draws one signal over another with `reference`, `range_x`, `range_y`, `marker` and `ruler`, `XyPlot::polar` draws a rotary signal around `0°–360°`, and `Plot::xy` places a path right above the time-domain curves. `Recorder::over` compares recordings over position or modulo angle instead of time, with `hold()` for discrete jumps.

## Motor torque–speed envelope (`XyPlot` and `Plot::xy`)

An `XyPlot` plots `torque` (`0x6077`) over `velocity` (`0x606C`) and draws the datasheet limit `torque_limit` as a thin reference line. `marker` and `ruler` mark where the axis accelerates and reaches cruise directly on the path, while `range_x` and `range_y` keep the frame fixed.

With `View::also`, the same recording also produces a combined view using `Plot::xy`, which puts the path above the time-domain curves:

```rust
#[test]
fn torque_speed_envelope() {
    let recording = move_with_envelope(400.0, None);
    let xy = XyPlot::of("velocity", "torque")
        .reference("velocity", "torque_limit")
        .range_x(-50.0, 450.0)
        .range_y(-20.0, 150.0)
        .marker("cruise reached", Edge::above("velocity", 395.0))
        .ruler(
            "accelerating",
            Edge::above("velocity", 5.0),
            Edge::above("velocity", 395.0),
        );
    let combined = Plot::of(["velocity", "torque"])
        .reference("torque", "torque_limit")
        .interpolation("velocity", Interpolation::Linear)
        .interpolation("torque", Interpolation::Linear)
        .xy("velocity", "torque");

    let view = View::of(xy)
        .also("with_curves", combined)
        .title("Torque-speed operating envelope vs. datasheet limit");
    assert_snapshot("envelope", &recording, &view);
}
```

1. The annotated operating envelope (`ch09_envelope_and_position__envelope.svg`):

![](../tests/snapshots/ch09_envelope_and_position__envelope.svg)

2. The same path above its time curves via `Plot::xy` (`ch09_envelope_and_position__envelope.with_curves.svg`):

![](../tests/snapshots/ch09_envelope_and_position__envelope.with_curves.svg)

## Diagnose a mechanical bind over position (`Recorder::over`)

Suppose a guide rail starts binding between 80 and 110 mm, and at the same time an operator lowers Profile Velocity (`0x6081`) from 400 to 280 mm/s. Compared over time, the curves differ everywhere because every position arrives later.

`rec.over("position").every(2.0)` samples the working stroke every 2 mm of travel instead of every millisecond. `zone_limit` jumps from 60 % to 80 % at 100 mm, so `.hold()` tells wavesnap not to interpolate across that step:

```rust
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    rec.over("position").every(2.0);
    rec.trigger(Edge::above("position", 45.0))
        .before(1)
        .until(Edge::above("position", 135.0));
```

```rust
            // Discrete zone limit that jumps at 100 mm: `hold()` prevents interpolation across the jump.
            let zone_limit = if pos < 100.0 { 60.0 } else { 80.0 };
            s.field("zone_limit", zone_limit).prec(1).unit("%").hold();
```

Now the slower speed cancels out completely, and only the mechanical bind from 80 to 110 mm fails the test:

![](../changes/ch09_bind_over_position.svg)

## Rotary modulo axis (`modulo(360.0)`) and polar plot (`XyPlot::polar`)

A rotary table wraps back to 0° after 360°. Without `.modulo(360.0)`, wavesnap treats the wrap-around as a reversal back through every angle. With `.modulo(360.0)`, two full turns at 120 rpm and 180 rpm compare cleanly angle by angle. Attaching `.also("polar", XyPlot::polar("angle", "torque"))` adds a polar view of the exact same recording:

```rust
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    rec.over("angle").every(10.0).modulo(360.0);
```

```rust
#[test]
fn rotary_modulo_axis() {
    let clean = rotary_turn(120.0, false);
    let view = View::of(Plot::all().interpolation("torque", Interpolation::Linear))
        .also("polar", XyPlot::polar("angle", "torque"))
        .title("Rotary axis over modulo 360°: two full turns");
    assert_snapshot("rotary_modulo", &clean, &view);

    let bumped = rotary_turn(180.0, true);
    let mut pics = view.pictures();
    let (_, linear) = pics.next().unwrap();
    let (_, polar) = pics.next().unwrap();
    change("ch09_rotary_bump", &clean, &bumped, &linear);
    change("ch09_rotary_bump_polar", &clean, &bumped, &polar);
}
```

In the polar view, the clean sinusoidal torque profile (`20 ± 8 %`) forms a smooth loop around `0°–360°`:

![](../tests/snapshots/ch09_envelope_and_position__rotary_modulo.polar.svg)

When a cam lobe adds extra torque between 170° and 210°, both turns show the bump in the exact same angular window regardless of speed—both unwrapped over angle and directly on the polar circle:

![](../changes/ch09_rotary_bump.svg)

![](../changes/ch09_rotary_bump_polar.svg)

---

[Previous: 8. CSP and cyclic PDO traffic](08-csp-and-bus.md) | [Index](../README.md) | [Next: 10. Living drive specifications](10-living-spec.md)
