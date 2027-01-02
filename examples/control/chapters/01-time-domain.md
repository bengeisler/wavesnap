# 1. Step response and damping

**Control engineering:** A second-order plant (PT2) is described by its natural frequency `wn` and damping ratio `zeta`. Around `zeta = 0.70`, a step response rises quickly with little overshoot. Lower damping causes ringing; an actuator limit slows the response once the effort saturates.

**wavesnap:** `Plot` draws continuous curves with `Interpolation::Linear`. `Plot::reference` overlays the setpoint, `ruler` measures rise time, `marker` marks the overshoot peak, and `assert_agree` compares a linear model against a drive with effort limits.

## Concept

Time-domain step tests show *that* a loop rings or lags, and let you measure rise time and overshoot directly:

- **Well damped (`zeta = 0.70`):** fast rise, slight overshoot (~5 %), settles cleanly.
- **Underdamped (`zeta = 0.18`):** faster initial rise, but large overshoot and sustained oscillation.
- **Actuator saturation:** if the controller asks for more effort than the drive can deliver, the actual output lags behind the linear model.

## Record and annotate a PT2 step response

The test runs a PT2 plant (`wn = 20 rad/s`) in 2 ms steps and steps the setpoint from `0` to `1` at `40 ms`. `Plot::reference("output", "setpoint")` draws the setpoint as a thin line inside the output plot:

```rust
fn step_view(title: &str) -> View {
    let plot = Plot::of(["output", "velocity"])
        .reference("output", "setpoint")
        .interpolation("output", Interpolation::Linear)
        .interpolation("velocity", Interpolation::Linear)
        .ruler(
            "rise time",
            Edge::above("setpoint", 0.5),
            Edge::above("output", 0.9),
        )
        .marker("overshoot", Edge::below("velocity", 0.0));
    View::of(plot).title(title)
}
```

With `zeta = 0.70`, the rise time to 90 % is `130 ms` and the overshoot marker sits right where velocity crosses zero:

![](../tests/snapshots/ch01_time_domain__pt2_damped.svg)

## What goes wrong 1: lowering damping to `zeta = 0.18`

Dropping `zeta` from `0.70` to `0.18` cuts the rise time from `130 ms` to `82 ms`, but the output overshoots past `1.5` and rings for more than half a second:

![](../changes/ch01_underdamped.svg)

## What goes wrong 2: actuator saturation (`assert_agree`)

With a generous effort limit (`1.2`), the limited drive agrees with the linear model within `±0.05` (`assert_agree`). Tightening the limit to `0.6` saturates the actuator during the step, and `Plot::difference("output")` (`Δ output`) shows the lag directly:

```rust
#[test]
fn linear_vs_saturated_drive() {
    let linear = step_response(0.7, None, Some(0.05));
    let generous = step_response(0.7, Some(1.2), Some(0.05));
    let view = View::of(
        Plot::of(["output"])
            .reference("output", "setpoint")
            .interpolation("output", Interpolation::Linear)
            .difference("output"),
    )
    .title("Linear model vs. actuator with effort limit");
    assert_agree(
        "linear_vs_limit",
        ("linear", &linear),
        ("limited", &generous),
        &view,
    );

    let tight = step_response(0.7, Some(0.6), Some(0.05));
    change_pair(
        "ch01_saturated",
        ("linear", &linear),
        ("saturated", &tight),
        &view,
    );
}
```

![](../changes/ch01_saturated.svg)

---

[Index](../README.md) | [Next: 2. The Pole-Zero plot](02-pole-zero.md)
