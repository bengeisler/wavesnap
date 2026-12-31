# Servo axis

This example tests a vertical servo axis with a holding brake: a drive that is switched on, finds its zero position, moves
200 mm up and stops. The controller and the drive are simulated in [`src`](src). The tests are in
[`tests/axis.rs`](tests/axis.rs).

Each test records some signals and compares them with an accepted recording. If they differ, it fails and draws both:
the accepted values in red, the new ones in green. The sections below show such pictures. To get them, we broke the axis
on purpose.

## Power-on

When the axis is switched on, the motor has to hold the load before the brake opens. This test records the first 100 ms.
The ruler shows how long the drive takes until it is ready to move:

```rust
let view = View::of(Plot::all().ruler(
    "power-on",
    Edge::becomes("state", "ReadyToSwitchOn"),
    Edge::becomes("state", "OperationEnabled"),
));
```

![](tests/snapshots/axis__power_on.svg)

If the brake opens too early, the load pulls the axis down by 0.26 mm before the motor catches it. The test fails and
shows this picture:

![](changes/power_on.svg)

## Commands

The controller switches the drive on step by step, and the drive confirms each step. A sequence diagram shows who sent
what, and when. `explain` writes the meaning next to a value, so nobody has to look up `0x06`. `ruler` measures how long
the drive takes to answer.

```rust
let sequence = Sequence::of(["plc", "drive"])
    .explain("controlword.value", 0x06, "Shut down")
    .explain("controlword.value", 0x07, "Switch on")
    .explain("controlword.value", 0x0F, "Enable operation")
    .ruler("response", "controlword", "statusword");
let view = View::of(sequence).radix("value", Radix::Hex);
```

![](tests/snapshots/axis__commands.svg)

Here the drive has no voltage. It never confirms `Switch on`, so the controller can't go on:

![](changes/commands.svg)

## Homing

After power-on, the axis doesn't know where it is. It moves down to a switch, turns around, and slowly moves up until the
switch goes off. This is its zero position, which the marker shows below the switch:

```rust
let plot = Plot::all()
    .interpolation("speed", Interpolation::Linear)
    .marker("zero", Edge::fall("switch"));
```

![](tests/snapshots/axis__homing.svg)

## Steps

Sometimes a table says more than curves. This one has a row for each step of the controller, with how long it took and
where the axis was at its end. wavesnap doesn't have such a table, but it takes only a few lines to write one:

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

If the axis looks for the switch at 50 instead of 80 mm/s, this step takes longer. In the terminal, the failing test shows:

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

The `✗` marks a position that is off by more than the ±0.5 mm we allow. An `…` in front of a position means that it was
still changing during the step.

## Movement

While the axis is moving, it is always a bit behind its setpoint. This following error is never exactly the same after a
change, so the test allows ±0.15 mm. Once the axis has arrived, it only allows ±0.05 mm:

```rust
s.field("setpoint", controller.setpoint).prec(1).unit("mm");
sample!(s, drive => {
    position: prec(1).unit("mm").tolerance(1.0),
    following_error: prec(3).unit("mm").tolerance(if is_moving { 0.15 } else { 0.05 }),
});
```

The blue band shows what is allowed. With a gain of 40 instead of 60/s, the axis falls too far behind:

![](changes/moving.svg)

## Stopping

The brake needs 30 ms to close, and the motor has to hold the load for that long. In this picture, the drive switches the
motor off at once, and the axis drops by 4.6 mm:

![](changes/stopping.svg)

## Blocked axis

Here something blocks the axis at 120 mm. The motor pushes with all it has, the following error grows, and at 5 mm the
drive gives up and closes the brake. The test also writes the error code of the drive to the log. The numbered line shows
when that was:

![](tests/snapshots/axis__blocked.svg)

## Whole cycle

This test records everything from power-on to standstill. The brake opens too early again, but next to a movement of
200 mm, you would hardly see that the axis sags by 0.3 mm. So wavesnap draws this part a second time, larger:

![](changes/whole_cycle.svg)

## Telegrams

While the axis is moving, the controller sends a new setpoint every 4 ms, and the drive answers with its position. An arrow
for each of these 400 telegrams would be too much. Instead, the curves at the top show how long ago the last telegram was.
Here, two telegrams are lost. The first curve has a peak at that time, and the diagram below shows the telegrams around
it:

![](changes/telegrams.svg)

## Try it

Change a value in `Setup::default()` in [`src/lib.rs`](src/lib.rs) and run the tests. Then look at the differences:

```sh
cargo test -p servo
cargo wavesnap review
```

If someone else has changed the axis and accepted the new pictures already, compare their branch with `main`:

```sh
cargo wavesnap review --base main
```
