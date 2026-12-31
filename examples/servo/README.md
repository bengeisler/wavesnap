# Servo axis

Tests of a vertical axis with a holding brake. The controller and the drive are simulated in [`src`](src), the tests
are in [`tests/axis.rs`](tests/axis.rs).

The pictures are the accepted ones, or what the review shows after a change that breaks the test.

## Power-on

States are boxes, numbers and bools are curves. A ruler measures from one edge to another.

```rust
let view = View::of(Plot::all().ruler(
    "power-on",
    Edge::becomes("state", "ReadyToSwitchOn"),
    Edge::becomes("state", "OperationEnabled"),
));
```

![](tests/snapshots/axis__power_on.svg)

The brake opens before the motor holds the load. The axis sags by 0.26 mm:

![](changes/power_on.svg)

## Commands

The same, as messages. A view can explain values.

```rust
let sequence = Sequence::of(["plc", "drive"])
    .explain("controlword.value", 0x06, "Shut down")
    .explain("controlword.value", 0x07, "Switch on")
    .explain("controlword.value", 0x0F, "Enable operation")
    .ruler("response", "controlword", "statusword");
let view = View::of(sequence).radix("value", Radix::Hex);
```

![](tests/snapshots/axis__commands.svg)

The drive has no voltage and doesn't switch on:

![](changes/commands.svg)

## Homing

A marker is an edge with a name.

```rust
let plot = Plot::all()
    .interpolation("speed", Interpolation::Linear)
    .marker("zero", Edge::fall("switch"));
```

![](tests/snapshots/axis__homing.svg)

## Steps

A representation of one's own: a row for each step, with its duration and the position at its end.

```rust
impl Representation for Steps {
    fn sections(&self, recording: &Recording) -> Vec<Cut> {
        recording.cuts_at_changes(["step"])
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        row.value("step");
        row.duration();
        row.last("position");
    }
}
```

Homing at 50 instead of 80 mm/s, in the terminal:

```text
step         for [ms]   position [mm]
SwitchOn     96         0.0
FindSwitch   562 → 839  … -41.8 → … -40.7 (±0.5) ✗
LeaveSwitch  172 → 69   … -40.0
Move         695        … 200.1
InPosition   200        … 200.0
Stopped      275 → 101  200.0
             ■
position: differs 150–1676 ms (by at most 71.2 mm)
```

`…` stands for other values within the row, `±` for the tolerance.

## Movement

The setpoint is a guide in the plot of the position. The following error has a larger tolerance while the axis is moving.

```rust
s.field("setpoint", controller.setpoint).prec(1).unit("mm");
sample!(s, drive => {
    position: prec(1).unit("mm").tolerance(1.0),
    following_error: prec(3).unit("mm").tolerance(if is_moving { 0.15 } else { 0.05 }),
});
```

The gain of the position controller is 40 instead of 60/s:

![](changes/moving.svg)

## Stopping

The motor has to hold the load until the brake is closed. If it doesn't, the axis drops by 4.6 mm:

![](changes/stopping.svg)

## Blocked axis

Log entries are numbered lines.

![](tests/snapshots/axis__blocked.svg)

## Whole cycle

The brake opens too early, as above. What is too small to see has a close-up:

![](changes/whole_cycle.svg)

## Telegrams

400 telegrams in 800 ms. Two are lost:

![](changes/telegrams.svg)

## Try it

Change a value in `Setup::default()` in [`src/lib.rs`](src/lib.rs), then:

```sh
cargo test -p servo
cargo wavesnap review
```

On a branch, `cargo wavesnap review --base main` shows all changes, also those that are accepted already.
