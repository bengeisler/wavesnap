# 6. Homing mode (`HM`)

**CiA 402:** With an incremental encoder, the drive does not know its absolute position after power-on. Homing Mode (`0x6060 = 6`) finds a mechanical reference—here Method 17, the negative limit switch—sets `position` to `0x607C` (Home offset), and sets Statusword bit 12 (`Homing attained`).

**wavesnap:** A signal with `Option<T>` records `None` as undefined (`x`), drawn as a gap in the curve. `Edge::defined` and `Edge::undefined` fire when a signal gets or loses its value, and `View::explain` adds a legend below the picture.

## Concept

In Homing Method 17 (negative limit switch, no index pulse):

1. The PLC raises bit 4 of `0x6040` (`Homing operation start`).
2. The drive moves negative at `0x6099:01` (fast switch-search speed) until the switch turns on.
3. The drive brakes to standstill and reverses slowly at `0x6099:02` (zero-search speed).
4. At the falling edge of the switch, the drive defines its coordinate system (`position = 0x607C`), stops, and sets bit 12 (`Homing attained`) and bit 10 (`Target reached`) in `0x6041`.

If the switch is never found before the negative mechanical limit, the drive stops and sets bit 13 (`Homing error`) in `0x6041`.

## Record an unknown position with `Option<f64>`

`tx.position` is `Option<f64>`: `None` before homing completes, `Some(mm)` afterwards. Passing it to `s.field("position", tx.position)` records `x` (undefined) until homing succeeds:

```rust
        rec.sample_with("", &axis.drive, |s, drive| {
            s.field("controlword", rx.controlword).bits(&cw_reg);
            s.field("statusword", tx.statusword).bits(&sw_reg);
            s.field("switch", drive.home_switch());
            sample!(s, drive => { velocity: prec(1).unit("mm/s") });
            // `None` before homing completes -> recorded as undefined (`x`).
            s.field("position", tx.position).prec(1).unit("mm");
        });
```

## Mark when position becomes known with `Edge::defined`

Because bits 4, 12 and 13 have mode-specific meanings in CiA 402, this test extends the shared `Register` definitions with `.bit(4, "homing_start")`, `.bit(12, "homing_attained")`, and `.bit(13, "homing_error")`. Because `position` transitions from `x` to `10.0 mm` at the exact moment homing completes, `Edge::defined("position")` anchors both the marker and the `homing` ruler directly to that event. `View::explain` explains what `x` and `0x1637` mean below the plot:

```rust
fn homing_view() -> View {
    let plot = Plot::of([
        "controlword",
        "statusword",
        "switch",
        "velocity",
        "position",
    ])
    .interpolation("velocity", Interpolation::Linear)
    .interpolation("position", Interpolation::Linear)
    .marker(
        "bit 4 rises: start homing",
        Edge::rise("controlword.homing_start"),
    )
    .marker(
        "switch falls: position = 0x607C (10 mm)",
        Edge::defined("position"),
    )
    .ruler(
        "homing",
        Edge::rise("controlword.homing_start"),
        Edge::defined("position"),
    );

    View::of(plot)
        .title("Homing Method 17: seek negative switch fast, leave slowly, apply 0x607C offset")
        .explain(
            "position",
            "unknown (x) until homing attains zero (statusword bit 12)",
        )
        .explain(
            "0x1637",
            "OperationEnabled + TargetReached (bit 10) + HomingAttained (bit 12)",
        )
}
```

![](../tests/snapshots/ch06_homing__homing.svg)

`position` is blank (`x`) throughout the fast negative seek and slow positive return, then appears at `10.0 mm` (`0x607C`) as `statusword` becomes `0x1637`.

## What goes wrong: a broken home switch

If the switch wire breaks (`home_switch_broken: true`), `switch` never turns on. The drive travels to the negative hard limit, stops with `0x603F = 0x8612`, sets bit 13 (`Homing error`, `0x2237`), and `position` stays undefined (`x`):

![](../changes/ch06_broken_switch.svg)

---

[Previous: 5. Modes of operation](05-modes.md) | [Index](../README.md) | [Next: 7. Profile Position (PP)](07-profile-position.md)
