# 5. Modes of operation

**CiA 402:** A drive supports several modes of operation (such as `1` = Profile Position, `6` = Homing, `8` = Cyclic Synchronous Position). Writing `0x6060` only *requests* a mode. The drive switches when it is safe to do so—typically at standstill—and confirms the active mode in `0x6061` (Modes of operation display).

**wavesnap:** When none of the built-in views fit, implement `Representation`. An `Output::Drawing` representation can place signal columns, computed notes, and signal-edge markers and rulers right next to message arrows.

## Concept

A mode switch mixes two worlds: discrete PDO messages (`set_mode`, `mode_display`, `new_set_point`) and continuous axis state (`drive.mode`, `drive.velocity`). A plain `SequenceDiagram` hides why the drive waits 23 ms before confirming `0x6061 = 1`: the axis was still decelerating from a homing move.

A custom `Representation` puts the drive's active mode and motion status next to each message arrow, and draws the signal event `axis stops` as a line right between the two messages where standstill occurs.

## Build a hybrid message-and-state diagram

`sections` starts a row at each tick with messages (`recording.cuts_at_messages()`). Inside `draw`, `section.real("drive.velocity")` reads the velocity at the start of that row so `row.note` can label it `"moving"` or `"still"`. `row.marker` and `row.ruler` add signal-edge annotations alongside the arrows:

```rust
/// Custom hybrid diagram: messages next to drive mode, velocity note, and signal rulers.
#[derive(Debug)]
struct ModeHandshake;

impl Representation for ModeHandshake {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn sections(&self, recording: &Recording) -> Vec<Cut> {
        recording.cuts_at_messages()
    }

    fn draw(&self, section: &Section, row: &mut Row) {
        row.participants(["plc", "drive"]);
        let moving = section
            .real("drive.velocity")
            .is_some_and(|v| v.abs() >= 1.0);
        for (i, _) in section.messages() {
            row.start();
            row.value("drive.mode");
            row.note("axis", if moving { "moving" } else { "still" });
            row.arrow(i);
        }
        row.marker("axis stops", Edge::above("drive.velocity", -2));
        row.ruler(
            "mode switch",
            Edge::becomes("plc.mode", "ProfilePosition"),
            Edge::becomes("drive.mode", "ProfilePosition"),
        );
    }
}
```

![](../tests/snapshots/ch05_modes__mode_switch.svg)

At `18 ms`, the PLC requests Profile Position (`0x6060 = 1`) while the axis is still `moving` in `Homing`. The blue line `axis stops` appears between the messages when the motor reaches standstill. At `41 ms`, the drive confirms `mode_display 0x6061 = 1` (`mode switch: 23 ms`), and only then does the PLC send `new_set_point 0x607A = 40 mm` and receive `set_point_ack 0x6041 = 0x1237`.

Notice the footer: `not shown: plc.mode, drive.velocity, drive.position`. Even in a custom representation, wavesnap tracks what was recorded and tells the reviewer what the picture leaves out.

## What goes wrong: commanding before `0x6061` confirms

If the PLC sends `new_set_point` at `20 ms`—right after writing `0x6060`, without waiting for `0x6061`—the drive is still in `Homing`. Bit 4 means "start homing" there, not "new set-point". The Profile Position move never starts, and `set_point_ack` never arrives:

![](../changes/ch05_early_command.svg)

The bottom note also reports that `drive.velocity` and `drive.position` differ even though they are not drawn in this diagram.

---

[Previous: 4. Quick Stop and 0x605A](04-quick-stop.md) | [Index](../README.md) | [Next: 6. Homing mode (HM)](06-homing.md)
