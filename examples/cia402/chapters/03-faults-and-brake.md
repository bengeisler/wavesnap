# 3. Faults, reset and the holding brake

**CiA 402:** When the following error exceeds `0x6065` for `0x6066` ms, the drive enters `FaultReactionActive` (T13), stops the motor, closes the holding brake, and enters `Fault` (T14) with error code `0x8611` in `0x603F`. Leaving `Fault` (T15) requires a **rising edge (`0 -> 1`) on bit 7** of `0x6040`.

**wavesnap:** A `Plot` draws integer registers in `Hex` or `Bin` as labeled boxes instead of curves, and `Plot::bits` projects individual named bits as boolean rows right below each register without recording duplicate signals. `Edge::bit_rise` and `Edge::bits_become` attach markers and rulers to individual register bits. `Recorder::trigger` cuts a recording around an event, `Recorder::log` marks error codes, and close-ups enlarge tiny differences in long recordings.

## Concept

Two rules in CiA 402 trip up many PLC programs:

1. **Fault Reset is edge-triggered.** Holding bit 7 (`0x0080`) high before or throughout `Fault` does nothing. The drive only resets on a `0 -> 1` edge of bit 7 while it is in `Fault`.
2. **A vertical axis needs torque while the brake moves.** The motor must hold the load before the brake opens on start-up, and keep holding until the brake has closed on a stop or fault.

## Trigger on the fault reaction

In a real test, the drive may move for seconds before hitting an obstacle. `Recorder::trigger` starts the recording 15 ms before `FaultReactionActive` and keeps 100 ms after it, so the test does not depend on how long the move took before:

```rust
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    rec.trigger(Edge::becomes("state", "FaultReactionActive"))
        .before(15)
        .after(100);
```

When `0x603F` changes to a non-zero error code, the test records it as a log entry:

```rust
        if tx.error_code != last_error {
            last_error = tx.error_code;
            if last_error != 0 {
                rec.log(&format!("0x603F fault {last_error:#06x}"));
            }
        }
```

## Registers as boxes, named bit rows, and bit-level markers

If `controlword` were drawn as a numeric curve, `0x0080` (128) would tower over `0x000F` (15) and imply a size that does not exist. Because the view sets `Radix::Hex`, `Plot` draws `controlword` and `statusword` as state-like boxes. `Plot::bits` draws the key bits (`fault_reset`, `op_enabled`, `fault`) as named rows directly below each register while only the integer word is recorded and compared. `Edge::bit_rise` and `Edge::bits_become` find events directly inside those registers:

```rust
fn fault_view() -> View {
    let plot = Plot::of([
        "controlword",
        "statusword",
        "state",
        "brake_opens",
        "torque",
        "following_error",
    ])
    .bits("controlword", [(7, "fault_reset")])
    .bits("statusword", [(2, "op_enabled"), (3, "fault")])
    .interpolation("following_error", Interpolation::Linear)
    .marker("bit 7 rises: Fault Reset", Edge::bit_rise("controlword", 7))
    .ruler(
        "brake hold",
        Edge::fall("brake_opens"),
        Edge::below("torque", 1),
    )
    .ruler(
        "in Fault",
        Edge::bits_become("statusword", sw::FAULT_MASK.into(), sw::FAULT_BITS.into()),
        Edge::bits_become(
            "statusword",
            sw::FAULT_MASK.into(),
            sw::DISABLED_BITS.into(),
        ),
    );

    View::of(plot)
        .title("Following-error fault reaction and rising-edge reset")
        .radix("controlword", Radix::Hex)
        .radix("statusword", Radix::Hex)
}
```

![](../tests/snapshots/ch03_faults_and_brake__fault_reset.svg)

At `0 ms`, the following error has been above 5 mm for 10 ms and entry `1` logs `0x603F fault 0x8611`. The `brake hold` ruler confirms that the motor keeps torque on for 40 ms while the brake closes. At `61 ms`, bit 7 of `controlword` rises (`0x0000 -> 0x0080`), and 1 ms later `statusword` leaves `Fault` (`0x0218 -> 0x0250`, after `21 ms` in `Fault`).

## What goes wrong 1: holding bit 7 high too early

If the PLC sets `0x0080` as soon as it sees `FaultReactionActive` and keeps it high, there is no `0 -> 1` edge once the drive enters `Fault`. The drive stays stuck in `Fault` (`0x0218`) forever:

![](../changes/ch03_stuck_reset.svg)

## What goes wrong 2: opening the brake too early (close-ups)

On a full 800 ms cycle that lifts the axis by 150 mm, opening the brake at `0 ms` instead of `40 ms` lets gravity pull the load down by only `0.43 mm` before the motor catches it. Next to a 150 mm move, `0.43 mm` is thinner than a pixel.

wavesnap notices that the difference is too small to see in the full plot and automatically draws a zoomed close-up (`A`) below it:

![](../changes/ch03_early_brake.svg)

---

[Previous: 2. The master–drive handshake](02-handshake.md) | [Index](../README.md) | [Next: 4. Quick Stop and 0x605A](04-quick-stop.md)
