# 4. Quick Stop and `0x605A`

**CiA 402:** Clearing bit 2 of `0x6040` (`0x0002`, active-low) triggers transition T11 from `OperationEnabled` to `QuickStopActive`. Object `0x605A` (Quick stop option code) chooses both how the axis brakes and whether it stays enabled afterwards.

**wavesnap:** `Plot::of` selects which signals to draw, `Plot::reference` overlays a setpoint as a thin line on the actual curve, `Plot::range` fixes the y-axis scale so plots stay comparable, and `Edge::fall("controlword.quick_stop")` marks the active-low register bit directly by name.

## Concept

Bit 2 of `0x6040` is **active-low**: it is `1` during normal operation (`0x0006`, `0x0007`, `0x000F`) and `0` to command a Quick Stop (`0x0002`). That way, a zeroed controlword never looks like "keep running".

Object `0x605A` defines what the drive does in `QuickStopActive`:

| `0x605A` | Deceleration | End state |
|---:|---|---|
| `0` | Disable drive immediately (coast) | `SwitchOnDisabled` |
| `1` | Slow-down ramp (`0x6084`) | `SwitchOnDisabled` |
| `2` | Quick-stop ramp (`0x6085`) | `SwitchOnDisabled` |
| `6` | Quick-stop ramp (`0x6085`) | Stay in `QuickStopActive` (resume via `0x000F`, T16) |

## Record Quick Stop with a velocity reference

The test lowers the vertical axis towards -200 mm at -400 mm/s and clears bit 2 at 260 ms. `Plot::reference("velocity", "demand_velocity")` draws the drive's planned ramp as a thin line inside the actual velocity plot, and `Plot::range` locks the y-axis from -650 to 50 mm/s:

```rust
fn quick_stop_view() -> View {
    let plot = Plot::of([
        "controlword",
        "state",
        "brake_opens",
        "velocity",
        "torque",
        "position",
    ])
    .reference("velocity", "demand_velocity")
    .range("velocity", -650.0, 50.0)
    .interpolation("velocity", Interpolation::Linear)
    .interpolation("position", Interpolation::Linear)
    .marker(
        "bit 2 falls: Quick Stop",
        Edge::fall("controlword.quick_stop"),
    )
    .ruler(
        "decel",
        Edge::becomes("state", "QuickStopActive"),
        Edge::above("velocity", -1),
    );

    View::of(plot)
        .title("Quick Stop while lowering (0x605A = 2: quick-stop ramp to SwitchOnDisabled)")
}
```

With `0x605A = 2` (`QuickStopRamp`), the drive brakes at `4000 mm/s²` in 99 ms, closes the brake while holding the load, and transitions via T12 to `SwitchOnDisabled`:

![](../tests/snapshots/ch04_quick_stop__quick_stop_ramp.svg)

## Compare `0x605A = 2` against `0x605A = 6` (stay and resume)

With `0x605A = 6` (`QuickStopStay`), the drive uses the same quick-stop ramp, but keeps torque on and stays in `QuickStopActive`. When the PLC sends `0x000F` again at 410 ms, the drive returns to `OperationEnabled` (T16) and finishes lowering to -200 mm without running the full boot sequence:

![](../changes/ch04_option_stay.svg)

## What goes wrong: `0x605A = 0` (coast) on a vertical axis

Setting `0x605A = 0` (`Disable`) cuts motor torque immediately. Because the vertical axis is lowering a load, gravity accelerates it further downwards from -400 mm/s to -600 mm/s during the 30 ms that the holding brake takes to close, until the mechanical brake slams shut on the falling load:

![](../changes/ch04_option_coast.svg)

Because `velocity` has a fixed y-axis range, you see the free-fall spike to -600 mm/s immediately against the controlled braking ramp.

---

[Previous: 3. Faults, reset and the holding brake](03-faults-and-brake.md) | [Index](../README.md) | [Next: 5. Modes of operation](05-modes.md)
