# 1. The PDS state machine

**CiA 402:** Every drive implements the Power Drive System (PDS) finite state machine. The PLC sends commands in `0x6040` (Controlword), and the drive reports its state in `0x6041` (Statusword).

**wavesnap:** A test records signals cycle by cycle with `Recorder` and `sample!`. A `Table` shows one row per change, `Radix` formats register words in hexadecimal or binary, and `abbreviate` gives them their object dictionary indices.

## Concept

A CiA 402 drive does not enable its motor in a single step. After power-on, it runs its self-test (`NotReadyToSwitchOn`) and enters `SwitchOnDisabled`. From there, the PLC must step through three commands in order:

| Transition | Controlword `0x6040` | Command | Next state |
|---|---|---|---|
| T2 | `0x0006` | Shutdown | `ReadyToSwitchOn` |
| T3 | `0x0007` | Switch on | `SwitchedOn` |
| T4 | `0x000F` | Enable operation | `OperationEnabled` |

Each state also has a fixed bit pattern in `0x6041` (Statusword). On a vertical axis, the drive builds up holding torque in `SwitchedOn` and opens the mechanical brake before it confirms `OperationEnabled`.

## Record the boot sequence

The test runs the axis in 1 ms cycles and records `plc.controlword`, `drive.statusword`, `drive.state` and `drive.brake_opens`. `s.nest` groups related signals under a prefix:

```rust
fn boot(skip_shutdown: bool) -> Recording {
    let mut axis = Axis::new(DriveConfig::default());
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    let mut rx = RxPdo {
        mode: Mode::ProfilePosition,
        ..RxPdo::default()
    };

    for t in 0..120 {
        rx.controlword = match axis.drive.state {
            State::NotReadyToSwitchOn => cw::DISABLE_VOLTAGE,
            State::SwitchOnDisabled if skip_shutdown => cw::ENABLE_OP_CMD,
            State::ReadyToSwitchOn => cw::SWITCH_ON_CMD,
            State::SwitchedOn | State::OperationEnabled => cw::ENABLE_OP_CMD,
            _ => cw::SHUTDOWN,
        };
        let tx = axis.cycle(rx);
        rec.tick(t);
        rec.sample_with("", &axis.drive, |s, drive| {
            s.nest("plc", |s| {
                s.field("controlword", rx.controlword);
            });
            s.nest("drive", |s| {
                s.field("statusword", tx.statusword);
                sample!(s, drive => { state, brake_opens });
            });
        });
    }
    rec.finish()
}
```

## Show registers in a table

A `Table` starts a new row whenever one of its signals changes. Empty cells repeat the value from above, so you see immediately what changed in each cycle.

`View::radix(..., Radix::Hex)` writes all 16 bits of a `u16` (`0x0006` instead of `0x6`), and `View::abbreviate` puts `0x6040` and `0x6041` in the column headings while explaining them above the table. A ruler and a marker on the table measure the power-on sequence:

```rust
fn boot_view() -> View {
    let table = Table::of([
        "plc.controlword",
        "drive.statusword",
        "drive.state",
        "drive.brake_opens",
    ])
    .ruler(
        "power on",
        Edge::becomes("drive.state", "ReadyToSwitchOn"),
        Edge::becomes("drive.state", "OperationEnabled"),
    )
    .marker("brake opens", Edge::rise("drive.brake_opens"));

    View::of(table)
        .title("PDS boot sequence: 0x0006 -> 0x0007 -> 0x000F")
        .abbreviate("plc.controlword", "0x6040")
        .abbreviate("drive.statusword", "0x6041")
        .radix("plc.controlword", Radix::Hex)
        .radix("drive.statusword", Radix::Hex)
}
```

This is the accepted Markdown table from [`tests/snapshots/ch01_state_machine__power_on.md`](../tests/snapshots/ch01_state_machine__power_on.md):

| @ \[ms\] | for \[ms\] | 0x6040 | 0x6041 | drive.state | drive.brake_opens |  |  |
|---:|---:|---:|---:|---|---|---|---|
| 0 | 19 | 0x0000 | 0x0210 | NotReadyToSwitchOn | 0 |  |  |
| 19 | 1 |  | 0x0250 | SwitchOnDisabled |  |  |  |
| 20 | 1 | 0x0006 |  |  |  |  |  |
| 21 | 1 |  | 0x0231 | ReadyToSwitchOn |  |  | ┐ power on 72 ms |
| 22 | 9 | 0x0007 |  |  |  |  | │ |
| 31 | 1 |  | 0x0233 | SwitchedOn |  |  | │ |
| 32 | 41 | 0x000f |  |  |  |  | │ |
| 73 | 20 |  |  |  | 1 | ◂ brake opens | ┘ |
| 93 | 27 |  | 0x0637 | OperationEnabled |  |  |  |
| 120 | ■ |  |  |  |  |  |  |

The accepted data lives next to it as plain text in [`ch01_state_machine__power_on.wave`](../tests/snapshots/ch01_state_machine__power_on.wave). Only changes are stored, and formatting options like `Hex` stay out of the file:

```text
signal drive.brake_opens bool
signal drive.state enum
signal drive.statusword int u16
signal plc.controlword int u16

@0
  drive.brake_opens=0
  drive.state=NotReadyToSwitchOn
  drive.statusword=528
  plc.controlword=0
@19
  drive.state=SwitchOnDisabled
  drive.statusword=592
@20
  plc.controlword=6
@21
  drive.state=ReadyToSwitchOn
  drive.statusword=561
```

## Read the individual bits with `Radix::Bin`

To see which bits of `0x6041` flip at each state transition, switch the radix to `Radix::Bin`. wavesnap writes all 16 bits in groups of four so every bit stays in its column:

```rust
#[test]
fn statusword_bits() {
    let recording = boot(false);
    let view = View::of(Table::of(["drive.statusword", "drive.state"]))
        .title("Statusword bits (0x6041) during power-on")
        .abbreviate("drive.statusword", "0x6041")
        .radix("drive.statusword", Radix::Bin);
    assert_snapshot("statusword_bits", &recording, &view);
}
```

| @ \[ms\] | for \[ms\] | 0x6041 | drive.state |
|---:|---:|---:|---|
| 0 | 19 | 0b0000_0010_0001_0000 | NotReadyToSwitchOn |
| 19 | 2 | 0b0000_0010_0101_0000 | SwitchOnDisabled |
| 21 | 10 | 0b0000_0010_0011_0001 | ReadyToSwitchOn |
| 31 | 62 | 0b0000_0010_0011_0011 | SwitchedOn |
| 93 | 27 | 0b0000_0110_0011_0111 | OperationEnabled |
| 120 | ■ |  |  |

Bit 9 (`Remote`) and bit 4 (`Voltage enabled`) are always 1 here. Bit 6 (`Switch on disabled`) clears on T2, while bits 0, 1 and 2 (`Ready to switch on`, `Switched on`, `Operation enabled`) turn on one by one.

## What goes wrong: skipping `Shutdown` (`0x0006`)

A common beginner mistake in CiA 402 is sending `0x000F` (Enable operation) straight from `SwitchOnDisabled`. Because bit 0 is 1, `0x000F` does not match the Shutdown command (`0xxx_x110`), so the drive ignores it and stays disabled forever.

When a table snapshot fails, wavesnap draws the difference as an SVG image. Red shows what is gone, green shows what is new:

![](../changes/ch01_skip_shutdown.svg)

---

[Index](../README.md) | [Next: 2. The master–drive handshake](02-handshake.md)
