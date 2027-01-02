# 2. The master–drive handshake

**CiA 402:** Controller and drive communicate over cyclic PDOs. Every command in `0x6040` takes at least one bus cycle to reach the drive and be confirmed in `0x6041`. Before the drive accepts `Switch on` (`0x0007`), DC-bus voltage must be present (Statusword bit 4).

**wavesnap:** Data and picture are separate. With `View::also`, a single recording produces both a `Table` and a `SequenceDiagram` without duplicating the `.wave` file. `Recorder::send_with` and `Recorder::arrive` model messages that take time on the bus as slanted arrows (and record a dropped frame when `arrive` is never called), while `explain_bits` decodes statusword bit patterns directly below each arrow.

## Concept

In Chapter 1, the table showed signals at every change. For a fieldbus protocol, it is often clearer to see who sends what to whom, and how long the other side takes to answer.

A recording can contain both signals and messages. Because `View` only controls the picture, one test can attach several views to the same recording with `View::also`. What one picture shows is not listed as missing below the others, and `cargo wavesnap review` reviews all of them together.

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
                s.field("cw", *word);
            });
            if !lost {
                in_flight_rx = Some(sent);
            }
        }
        if tx.statusword != prev_status {
            prev_status = tx.statusword;
            let sent = rec.send_with("drive", "plc", "tx_pdo", &tx.statusword, |s, word| {
                s.field("sw", *word);
            });
            in_flight_tx = Some(sent);
        }
```

## Two pictures from one snapshot

`SequenceDiagram::explain` matches an exact command word (`0x0006`, `0x0007`, `0x000F`). For `statusword`, other bits such as `Remote` (bit 9), `Voltage enabled` (bit 4) or `Target reached` (bit 10) vary independently of the state. `explain_bits` checks `(value & mask) == bits`, which matches the exact state masks from the CiA 402 specification:

```rust
fn handshake_view() -> View {
    let sequence = SequenceDiagram::of(["plc", "drive"])
        .explain("rx_pdo.cw", cw::SHUTDOWN, "T2: Shutdown")
        .explain("rx_pdo.cw", cw::SWITCH_ON_CMD, "T3: Switch on")
        .explain("rx_pdo.cw", cw::ENABLE_OP_CMD, "T4: Enable operation")
        .explain_bits(
            "tx_pdo.sw",
            sw::FAULT_MASK.into(),
            sw::DISABLED_BITS.into(),
            "Switch on disabled",
        )
        .explain_bits(
            "tx_pdo.sw",
            sw::STATE_MASK.into(),
            sw::READY_BITS.into(),
            "Ready to switch on",
        )
        .explain_bits(
            "tx_pdo.sw",
            sw::STATE_MASK.into(),
            sw::SWITCHED_ON_BITS.into(),
            "Switched on",
        )
        .explain_bits(
            "tx_pdo.sw",
            sw::STATE_MASK.into(),
            sw::OP_ENABLED_BITS.into(),
            "Operation enabled",
        )
        .explain_bits(
            "tx_pdo.sw",
            sw::VOLTAGE_ENABLED.into(),
            0,
            "No DC bus voltage",
        )
        .ruler("confirm", "rx_pdo", "tx_pdo");

    View::of(Table::all())
        .also("telegrams", sequence)
        .title("One recording: state table and PDO handshake")
        .radix("controlword", Radix::Hex)
        .radix("statusword", Radix::Hex)
        .radix("cw", Radix::Hex)
        .radix("sw", Radix::Hex)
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

`explain_bits("tx_pdo.sw", sw::VOLTAGE_ENABLED.into(), 0, "No DC bus voltage")` immediately flags why `T3: Switch on` was never confirmed.

## What goes wrong 2: a lost `Enable operation` PDO

If the `rx_pdo` carrying `0x000F` (`T4: Enable operation`) is sent at `32 ms` but lost on the bus (`arrive` is never called), the arrow ends in flight, `tx_pdo` `0x0637` never comes, and the `confirm` ruler stays open (`at least 88 ms`):

![](../changes/ch02_lost_pdo.svg)

---

[Previous: 1. The PDS state machine](01-state-machine.md) | [Index](../README.md) | [Next: 3. Faults, reset and the holding brake](03-faults-and-brake.md)
