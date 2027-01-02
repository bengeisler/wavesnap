# 2. The master–drive handshake

**CiA 402:** Controller and drive communicate over cyclic PDOs. Every command in `0x6040` takes at least one bus cycle to reach the drive and be confirmed in `0x6041`. Before the drive accepts `Switch on` (`0x0007`), DC-bus voltage must be present (Statusword bit 4).

**wavesnap:** Data and picture are separate. With `View::also`, a single recording produces both a `Table` and a `SequenceDiagram` without duplicating the `.wave` file. `Recorder::send_with` and `Recorder::arrive` model messages that take time on the bus as slanted arrows (and record a dropped frame when `arrive` is never called). A `Register` describes the bits and states of `0x6040` and `0x6041` once, and `explain_states` / `explain` decode them directly below each arrow.

## Concept

In Chapter 1, the table showed signals at every change. For a fieldbus protocol, it is often clearer to see who sends what to whom, and how long the other side takes to answer.

A recording can contain both signals and messages. Because `View` only controls the picture, one test can attach several views to the same recording with `View::also`. What one picture shows is not listed as missing below the others, and `cargo wavesnap review` reviews all of them together.

## Describe a register once (`Register`)

In CiA 402, `0x6040` (Controlword) and `0x6041` (Statusword) appear as signals, as PDO message fields, in plots, in tables, and in edge triggers. Defining each layout once as a `Register` in `tests/common/mod.rs` avoids repeating bit numbers and state masks across chapters:

```rust
pub fn controlword() -> Register {
    Register::new()
        .bit(0, "switch_on")
        .bit(1, "enable_voltage")
        .bit(2, "quick_stop")
        .bit(3, "enable_op")
        .bit(7, "fault_reset")
        .bit(8, "halt")
        .states(
            "command",
            [
                (0x0082, 0x0000, "Disable voltage"),
                (0x0086, 0x0002, "Quick stop"),
                (0x0087, 0x0006, "T2: Shutdown"),
                (0x008F, 0x0007, "T3: Switch on"),
                (0x008F, 0x000F, "T4: Enable operation"),
                (0x0080, 0x0080, "T15: Fault reset"),
            ],
        )
}

/// Shared `CiA` 402 Statusword (`0x6041`) register layout.
/// Mode-specific bits (12 and 13) are added by each mode's test.
pub fn statusword() -> Register {
    Register::new()
        .bit(0, "ready")
        .bit(1, "switched_on")
        .bit(2, "op_enabled")
        .bit(3, "fault")
        .bit(4, "voltage_enabled")
        .bit(5, "quick_stop")
        .bit(10, "target_reached")
        .states(
            "state",
            [
                (sw::FAULT_MASK.into(), 0x0000, "Not ready to switch on"),
                (
                    sw::FAULT_MASK.into(),
                    sw::DISABLED_BITS.into(),
                    "Switch on disabled",
                ),
                (
                    sw::STATE_MASK.into(),
                    sw::READY_BITS.into(),
                    "Ready to switch on",
                ),
                (
                    sw::STATE_MASK.into(),
                    sw::SWITCHED_ON_BITS.into(),
                    "Switched on",
                ),
                (
                    sw::STATE_MASK.into(),
                    sw::OP_ENABLED_BITS.into(),
                    "Operation enabled",
                ),
                (sw::STATE_MASK.into(), 0x0007, "Quick stop active"),
                (sw::FAULT_MASK.into(), 0x000F, "Fault reaction active"),
                (sw::FAULT_MASK.into(), sw::FAULT_BITS.into(), "Fault"),
            ],
        )
}
```

Attaching `.bits(&sw_reg)` to a signal or message field gives every bit and state its own path—such as `tx_pdo.sw.state` and `tx_pdo.sw.voltage_enabled`—and formats the register in hexadecimal without `View::radix`. Only the raw integer is written to `.wave` and compared, so renaming a bit never fails a test. On the web report (`cargo wavesnap report`), pointing at any register value shows all of its named parts.

## Record signals and in-flight PDO messages together

In each 1 ms cycle, the test delivers any PDO that was sent on the previous cycle via `rec.arrive(sent)` and sends a new `rx_pdo` or `tx_pdo` via `rec.send_with(...)` whenever `controlword` or `statusword` changes. Dropping the returned handle without calling `arrive` records a lost frame:

```rust
        rec.tick(t);
        if let Some(sent) = in_flight_rx.take() {
            rec.arrive(sent);
        }
        if let Some(sent) = in_flight_tx.take() {
            rec.arrive(sent);
        }
```

```rust
        if desired != prev_control {
            prev_control = desired;
            let sent = rec.send_with("plc", "drive", "rx_pdo", &desired, |s, word| {
                s.field("cw", *word).bits(&cw_reg);
            });
            if !lost {
                in_flight_rx = Some(sent);
            }
        }
        if tx.statusword != prev_status {
            prev_status = tx.statusword;
            let sent = rec.send_with("drive", "plc", "tx_pdo", &tx.statusword, |s, word| {
                s.field("sw", *word).bits(&sw_reg);
            });
            in_flight_tx = Some(sent);
        }
```

## Two pictures from one snapshot

`SequenceDiagram::explain_states` prints the decoded command or PDS state below each arrow, and `explain("tx_pdo.sw.voltage_enabled", 0, "No DC bus voltage")` flags a missing power supply:

```rust
fn handshake_view() -> View {
    let sequence = SequenceDiagram::of(["plc", "drive"])
        .explain_states("rx_pdo.cw.command")
        .explain_states("tx_pdo.sw.state")
        .explain("tx_pdo.sw.voltage_enabled", 0, "No DC bus voltage")
        .ruler("confirm", "rx_pdo", "tx_pdo");

    View::of(Table::all())
        .also("telegrams", sequence)
        .title("One recording: state table and PDO handshake")
}
```

`assert_snapshot("boot", &recording, &handshake_view())` writes one data file (`ch02_handshake__boot.wave`) and two pictures:

1. The state table (`Table::all()`, `ch02_handshake__boot.svg`):

![](../tests/snapshots/ch02_handshake__boot.svg)

2. The sequence diagram (`ch02_handshake__boot.telegrams.svg`):

![](../tests/snapshots/ch02_handshake__boot.telegrams.svg)

Look at the slanted arrows (each PDO takes 1 ms to cross the bus) and the `confirm` rulers on the right: `Shutdown` confirms in 1 ms, `Switch on` takes 9 ms (DC-bus precharge), and `Enable operation` takes 61 ms (motor field build-up and brake release).

## What goes wrong 1: missing DC-bus voltage

If the power supply is off (`dc_voltage: false`), bit 4 (`Voltage enabled`) stays 0 in every statusword (`0x0240` instead of `0x0250`, `0x0221` instead of `0x0231`). The drive reaches `ReadyToSwitchOn`, but refuses `Switch on` (`0x0007`).

`view.pictures()` returns each picture of a multi-picture view as a `View` of its own, so the test can render the diff of just the sequence diagram:

```rust
#[test]
fn missing_dc_voltage() {
    let accepted = boot_with_messages(DriveConfig::default(), false);
    let no_voltage = boot_with_messages(
        DriveConfig {
            dc_voltage: false,
            ..DriveConfig::default()
        },
        false,
    );
    let (_, telegrams) = handshake_view().pictures().nth(1).unwrap();
    change("ch02_no_voltage", &accepted, &no_voltage, &telegrams);
}
```

![](../changes/ch02_no_voltage.svg)

`explain("tx_pdo.sw.voltage_enabled", 0, "No DC bus voltage")` immediately flags why `T3: Switch on` was never confirmed.

## What goes wrong 2: a lost `Enable operation` PDO

If the `rx_pdo` carrying `0x000F` (`T4: Enable operation`) is sent at `32 ms` but lost on the bus (`arrive` is never called), the arrow ends in flight, `tx_pdo` `0x0637` never comes, and the `confirm` ruler stays open (`at least 88 ms`):

![](../changes/ch02_lost_pdo.svg)

---

[Previous: 1. The PDS state machine](01-state-machine.md) | [Index](../README.md) | [Next: 3. Faults, reset and the holding brake](03-faults-and-brake.md)
