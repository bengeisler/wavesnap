# 7. Profile Position (`PP`)

**CiA 402:** In Profile Position mode (`0x6060 = 1`), the drive plans its own trapezoidal ramp to `0x607A` (Target position). Writing `0x607A` alone does not start a move: the PLC and drive must run a handshake on Controlword bit 4 (`New set-point`) and Statusword bit 12 (`Set-point acknowledge`).

**wavesnap:** A custom `Output::Table` `Representation` uses `section.int(...)` to decode register bits into `row.note`, shows velocity as a `row.bar`, and pairs the table with motion curves in one snapshot via `View::also`.

## Concept

Profile Position uses two bits to accept targets cleanly without missing or duplicating moves:

1. The PLC writes `0x607A` and raises bit 4 (`New set-point`, `0x001F`).
2. The drive latches the target and raises bit 12 (`Set-point acknowledge`, `0x1237`).
3. The PLC clears bit 4 (`0x000F`). The drive then clears bit 12 (`0x0237`), ready for the next target.

Bit 5 (`Change set immediately`, `0x003F`) decides *when* a second target takes effect if sent while the first move is still running:

- **Bit 5 = 0 (buffered):** the drive finishes the first target (`80 mm`), then starts the second (`160 mm`).
- **Bit 5 = 1 (immediate):** the drive redirects to `160 mm` right away without slowing down at `80 mm`.

## Decode handshake bits in a custom table

Raw hex words like `0x001f`, `0x1237` and `0x0637` are compact, but easy to misread. `PpHandshakeTable` starts a row whenever `controlword` or `statusword` changes, reads both registers with `section.int(...)`, and prints their active mode bits in note columns next to the hex values:

```rust
/// Custom table decoding `CiA` 402 PP handshake bits from `controlword` and `statusword`.
#[derive(Debug)]
struct PpHandshakeTable;

impl Representation for PpHandshakeTable {
    fn sections(&self, recording: &Recording) -> Vec<Cut> {
        recording.cuts_at_changes(["controlword", "statusword"])
    }

    fn draw(&self, section: &Section, row: &mut Row) {
        row.start();
        row.duration();
        row.value("controlword");
        let cw_val = section
            .int("controlword")
            .and_then(|v| u16::try_from(v).ok())
            .unwrap_or(0);
        let mut cw_bits = Vec::new();
        if cw_val & cw::OP_BIT4 != 0 {
            cw_bits.push("NewSP");
        }
        if cw_val & cw::CHANGE_SET_IMMEDIATELY != 0 {
            cw_bits.push("Immed");
        }
        if cw_val & cw::HALT != 0 {
            cw_bits.push("Halt");
        }
        row.note("0x6040 bits", &cw_bits.join(" | "));

        row.value("statusword");
        let sw_val = section
            .int("statusword")
            .and_then(|v| u16::try_from(v).ok())
            .unwrap_or(0);
        let mut sw_bits = Vec::new();
        if sw_val & sw::OP_BIT12 != 0 {
            sw_bits.push("Ack");
        }
        if sw_val & sw::TARGET_REACHED != 0 {
            sw_bits.push("Reached");
        }
        row.note("0x6041 bits", &sw_bits.join(" | "));
        row.value("target");
        row.value("position");
        row.bar("velocity", 0.0, 400.0);
    }
}
```

`View::of(PpHandshakeTable).also("curves", curves)` attaches a motion `Plot` to the exact same recording:

```rust
fn pp_view() -> View {
    let curves = Plot::of(["controlword", "statusword", "velocity", "position"])
        .reference("demand_position", "position")
        .interpolation("velocity", Interpolation::Linear)
        .interpolation("position", Interpolation::Linear)
        .marker("bit 4: new set-point", Edge::bit_rise("controlword", 4))
        .marker("bit 12: ack", Edge::bit_rise("statusword", 12));

    View::of(PpHandshakeTable)
        .also("curves", curves)
        .title("Profile Position: buffered set-point handshake (bit 4 <-> bit 12)")
        .radix("controlword", Radix::Hex)
        .radix("statusword", Radix::Hex)
}
```

1. The decoded handshake table ([`ch07_profile_position__pp_buffered.md`](../tests/snapshots/ch07_profile_position__pp_buffered.md)):

| @ \[ms\] | for \[ms\] | controlword | 0x6040 bits | statusword | 0x6041 bits | target \[mm\] | position \[mm\] | velocity \[mm/s\] |
|---:|---:|---:|---|---:|---|---:|---:|---|
| 0 | 10 | 0x000f |  | 0x0637 | Reached | 0 | 0.0 | ░░░░░░░░░░ 0 |
| 10 | 1 | 0x001f | NewSP |  |  | 80 |  | ░░░░░░░░░░ 0 |
| 11 | 19 |  |  | 0x1237 | Ack |  | 0.0 ⣀⣀⣀⣀⣀⣀⣀⣀ 0.3 | █░░░░░░░░░ 37 |
| 30 | 1 | 0x000f |  |  |  |  | 0.4 | █░░░░░░░░░ 39 |
| 31 | 169 |  |  | 0x0237 |  |  | 0.4 ⣀⣀⣀⣀⣀⣀⣠⠤ 36.0 | █████████░ 379 |
| 200 | 1 | 0x001f | NewSP |  |  | 160 | 36.3 | ██████████ 381 |
| 201 | 19 |  |  | 0x1237 | Ack |  | 36.7 ⠤⠤⠤⠤⠤⠤⠤⠤ 43.8 | ██████████ 390 |
| 220 | 1 | 0x000f |  |  |  |  | 44.2 | ██████████ 388 |
| 221 | 589 |  |  | 0x0237 |  |  | 44.6 ⠤⠤⠖⠒⠒⠚⠉⠉ 160.1 | ░░░░░░░░░░ 1 |
| 810 | 40 |  |  | 0x0637 | Reached |  | 160.1 ⠉⠉⠉⠉⠉⠉⠉⠉ 160.0 | ░░░░░░░░░░ 0 |
| 850 | ■ |  |  |  |  |  |  |  |

2. The motion curves (`ch07_profile_position__pp_buffered.curves.svg`):

![](../tests/snapshots/ch07_profile_position__pp_buffered.curves.svg)

At `200 ms`, the axis is halfway to `80 mm` when the PLC handshakes `160 mm`. Because bit 5 is `0`, the drive slows down to standstill at `80 mm` (`414 ms`) and only then accelerates to `160 mm` (reaching `0x0637` at `810 ms`).

## What goes wrong 1: forgetting to clear bit 4

If the PLC leaves bit 4 high (`0x001F`) after the first acknowledge and simply writes `160 mm` to `0x607A` at `200 ms`, there is no second rising edge on bit 4. The drive ignores `160 mm` and stops at `80 mm`:

![](../changes/ch07_forgot_clear_bit4.svg)

## Compare bit 5 = 0 (buffered) against bit 5 = 1 (change immediately)

Setting bit 5 (`0x003F`) on the second handshake makes the drive blend directly to `160 mm` at full speed, saving 200 ms:

![](../changes/ch07_change_immediately.svg)

---

[Previous: 6. Homing mode (HM)](06-homing.md) | [Index](../README.md) | [Next: 8. CSP and cyclic PDO traffic](08-csp-and-bus.md)
