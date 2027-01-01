# wavesnap by example: a servo axis

This example goes through what wavesnap can do, with the tests of a vertical servo axis. The axis has a holding brake. It is
switched on, finds its zero position, moves 200 mm up and stops. The controller and the drive are simulated in
[`src`](src), and all tests are in [`tests/axis.rs`](tests/axis.rs).

- [Record signals](#record-signals)
- [See what changed](#see-what-changed)
- [Choose what to show](#choose-what-to-show)
- [Compare with a setpoint](#compare-with-a-setpoint)
- [Measure times](#measure-times)
- [Allow small differences](#allow-small-differences)
- [Show messages](#show-messages)
- [Write a log](#write-a-log)
- [Show a table](#show-a-table)
- [Make your own table](#make-your-own-table)
- [Find small differences in long recordings](#find-small-differences-in-long-recordings)
- [Check thousands of messages](#check-thousands-of-messages)
- [Stay in the terminal](#stay-in-the-terminal)
- [Review changes](#review-changes)
- [Check a branch in CI](#check-a-branch-in-ci)
- [Put pictures into your documentation](#put-pictures-into-your-documentation)

## Record signals

A test runs the system cycle by cycle, and records the signals that matter. This one switches the axis on and records the
first 100 ms. `sample!` reads the fields of a struct, so the code of the drive doesn't have to know wavesnap:

```rust
fn switch_on(setup: Setup) -> Recording {
    let mut axis = Axis::new(setup);
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    for t in 0..100 {
        axis.cycle(Buttons::default());
        rec.tick(t);
        rec.sample_with("", &axis.drive, |s, drive| {
            sample!(s, drive => {
                state,
                brake_opens,
                torque: prec(0).unit("%"),
                position: prec(2).unit("mm"),
            });
        });
    }
    rec.finish()
}

#[test]
fn power_on() {
    let recording = switch_on(Setup::default());
    assert_snapshot("power_on", &recording, &View::of(Plot::all()));
}
```

wavesnap draws what it has recorded. States such as those of the drive are boxes with their names, numbers and bools are
curves:

![](tests/snapshots/axis__power_on.svg)

If the picture is right, you accept it. From then on, the test compares every new recording with this one. It is stored as a
text file that only contains changes, so you can also read it in a pull request:

```text
signal brake_opens bool
signal position real prec=2 unit=mm
signal state enum
signal torque real prec=0 unit=%

@0
  brake_opens=0
  position=0.00
  state=NotReadyToSwitchOn
  torque=0
@24
  state=SwitchOnDisabled
@25
  state=ReadyToSwitchOn
```

## See what changed

When the axis is switched on, the motor has to hold the load before the brake opens. Now somebody changes the drive, and the
brake opens too early. The test fails and draws both recordings on top of each other, the accepted one in red and the new
one in green:

![](changes/power_on.svg)

You can see what happened: for a moment, the load pulls the axis down by 0.26 mm, until the motor catches it.

## Choose what to show

Real systems have more signals than fit into one picture. Record all that matter, and choose which ones to show. This test
records the controller and the drive, each as a group of its own:

```rust
s.nest_with("controller", &axis.controller, |s, controller| {
    sample!(s, controller => {
        step,
        control,
        setpoint: prec(1).unit("mm"),
        speed: prec(0).unit("mm/s"),
    });
});
```

The names of the signals then start with the group, such as `controller.setpoint`. `Plot::of` picks three signals of the
drive, in this order:

```rust
let view = View::of(Plot::of(["drive.state", "drive.torque", "drive.position"]));
```

In this test, something blocks the axis at 120 mm. The motor pushes with all it has, until the drive reports an error:

![](tests/snapshots/axis__signals.svg)

The test still compares the signals that aren't shown. If one of them changes, the test fails and draws it as well.

## Compare with a setpoint

Whether a position is right often depends on another signal, such as the setpoint. A reference is drawn as a thin line in
the plot of the signal you compare it with:

```rust
let view = View::of(Plot::of(["position"]).reference("setpoint", "position"));
```

Here the axis is blocked at 120 mm again. The setpoint is gray because it is the same as before. The axis used to follow
it closely (red), but now it stays behind (green):

![](changes/setpoint.svg)

If the setpoint itself changes, you see the accepted and the new one, like for any other signal. A limit can be a
reference too, such as the highest speed of the axis. With several axes, you can draw the same limit in the plot of each.

## Measure times

A ruler measures the time between two events. When the axis stops, the motor has to hold the load until the brake is closed,
so this ruler starts when the brake is told to close, and ends when the torque is gone:

```rust
let view = View::of(Plot::all().ruler(
    "motor holds",
    Edge::fall("brake_opens"),
    Edge::below("torque", 1),
));
```

Here the motor lets go at once instead of after 40 ms, and the axis drops by 4.6 mm:

![](changes/stopping.svg)

If you only want to show when something happens, and why, use a marker. This one explains where the zero position comes
from. The speed changes steadily, so `Interpolation::Linear` draws it with sloped lines instead of
steps:

```rust
let plot = Plot::all()
    .interpolation("speed", Interpolation::Linear)
    .marker("the switch goes off: this is zero", Edge::fall("switch"));
```

![](tests/snapshots/axis__homing.svg)

## Allow small differences

Measured values are rarely the same twice, so a signal can have a tolerance. While the axis is moving, it is always a bit
behind its setpoint. The test allows ±0.15 mm more or less, but only ±0.05 mm once the axis has arrived:

```rust
sample!(s, drive => {
    position: prec(1).unit("mm").tolerance(1.0),
    following_error: prec(3).unit("mm").tolerance(if is_moving { 0.15 } else { 0.05 }),
});
```

The blue band in the picture shows what is allowed. With a lower gain, the axis falls behind too far, and the test fails
where the green line leaves the band:

![](changes/moving.svg)

## Show messages

wavesnap also records messages, and draws them as a sequence diagram. The controller switches the drive on step by step,
and the drive confirms each step. `explain` writes the meaning next to a value, so nobody has to look up `0x06`. `ruler`
measures how long the drive takes to answer, and `Radix::Hex` shows the values in hexadecimal, as in the manual of a drive:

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

## Write a log

Some things happen at one moment and aren't a signal: the program reports an error, loads a recipe, or an operator
acknowledges an alarm. If your code already writes a log, you can record its lines. The test then fails if a line is
missing, comes later or says something else.

In this test, the axis is blocked again. The motor pushes with all it has until the drive reports an error and closes the
brake. The test logs the error code:

```rust
rec.log(&format!("fault {error:#06x}"));
```

The numbered line shows when that was, across all signals:

![](tests/snapshots/axis__blocked.svg)

Don't use the log to explain the test. The test would fail as soon as you reword the explanation. Use a marker for that.

## Show a table

For a sequence of steps, a table is often easier to read than curves. `Table` starts a new row whenever one of its signals
changes:

```rust
let view = View::of(Table::of(["step", "state", "brake_opens"]));
```

The first two columns say when the row starts and how long it lasts, and `■` is the end of the recording:

| @ \[ms\] | for \[ms\] | step | state | brake_opens |
|---|---|---|---|---|
| 0 | 24 | SwitchOn | NotReadyToSwitchOn | 0 |
| 24 | 1 | SwitchOn | SwitchOnDisabled | 0 |
| 25 | 10 | SwitchOn | ReadyToSwitchOn | 0 |
| 35 | 41 | SwitchOn | SwitchedOn | 0 |
| 76 | 20 | SwitchOn | SwitchedOn | 1 |
| 96 | 562 | FindSwitch | OperationEnabled | 1 |
| 658 | 172 | LeaveSwitch | OperationEnabled | 1 |
| 830 | 695 | Move | OperationEnabled | 1 |
| 1525 | 200 | InPosition | OperationEnabled | 1 |
| 1725 | 1 | Stopped | OperationEnabled | 1 |
| 1726 | 274 | Stopped | ReadyToSwitchOn | 0 |
| 2000 | ■ |  |  |  |

## Make your own table

If you need other rows or columns, you can write your own table in a few lines. wavesnap takes care of the values and the
differences. This one has a row for each step of the controller, with how long it took and where the axis was at its end:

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

If the axis looks for the reference switch more slowly, the test shows this in the terminal:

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

The `✗` marks a position that is off by more than the tolerance. An `…` in front of a position means that it was still
changing during the step.

You can write your own plots as well. The [Bode plot](../bode) shows how.

## Find small differences in long recordings

This test records everything from power-on to standstill. The brake opens too early again, but next to a movement of
200 mm, you would hardly see that the axis sags by 0.3 mm. So wavesnap draws this part a second time, larger:

![](changes/whole_cycle.svg)

## Check thousands of messages

While the axis is moving, the controller sends a new setpoint every 4 ms, and the drive answers with its position. An arrow
for each of them would fill many pages. Instead, a curve shows how long ago the last message was, and has a peak where one
is missing. Below it, wavesnap draws only the messages around that peak. In this recording, two of 400 are lost:

![](changes/telegrams.svg)

## Stay in the terminal

You don't have to open a picture to see what went wrong. A failing test draws the differences in the terminal too. This is
the [blocked axis](#compare-with-a-setpoint) from above, without colors:

```text
position [mm]  accepted 125.4 ┤                             ⡀⡀⣀⣄⣄⡤⠦⠖⠓⠓ setpoint
                        120.0 ┤                   ⡀⣀⣄⣄⡤⠦⠦⠖⠓⠋⠉⠉⠁
                        115.0 ┤        ⡀⡀⣀⣄⡤⠦⠦⠖⠓⠓⠋⠉⠁
                        109.5 ┤⣄⣄⡤⠦⠖⠓⠓⠋⠉⠉⠁
               new      125.4 ┤                             ⡀⡀⡀⡄⠄⠄⠆⠂⠃⠁ setpoint
                        120.0 ┤                   ⡀⣀⣄⣄⡤⠦⠦⠖⠓⠓⠓⠒⠒⠒⠒⠒⠒⠒⠒⠒
                        115.0 ┤        ⡀⡀⣀⣄⡤⠦⠦⠖⠓⠓⠋⠉⠁
                        109.5 ┤⣄⣄⡤⠦⠖⠓⠓⠋⠉⠉⠁
                                                          ━━━━━━━━━━━━
                              └┬────┬────┬────┬────┬────┬────┬────┬───
ms (1ms/cycle)                 0    5    10   15   20   25   30   35
position: differs 27–39 ms (by at most 4.7 mm)
```

The dotted line is the setpoint, and the bar at the bottom marks the time in which the test fails. If your terminal has
colors, both recordings are drawn in one plot, in red and green. That also works for tables and sequence diagrams.

## Review changes

To try it, change a value in `Setup::default()` in [`src/lib.rs`](src/lib.rs) and run the tests:

```sh
cargo test -p servo
cargo wavesnap review
```

`cargo wavesnap review` goes through all differences. You can move through time, zoom in, and accept or reject each of
them. Here the brake opens too early, and the motor lets go too early:

![](../../docs/media/review.gif)

If you prefer a browser, `cargo wavesnap report` writes the same as a web page. The mouse shows the values at a time, and
`f` flips between the accepted and the new recording:

![](../../docs/media/report.gif)

If a colleague or an agent has already accepted their changes, nothing is left to review. In this case, compare their branch
with `main`. This also tells you if they have allowed larger tolerances or removed tests:

```sh
cargo wavesnap review --base main
```

## Check a branch in CI

Tests only help as long as nobody weakens them. Say someone lowers the gain, and widens the tolerance of the following error
from ±0.15 to ±0.5 mm. All tests pass, but the axis is now further behind than you once allowed. With `--strict`, the
command fails if a branch checks less than `main`:

```sh
cargo wavesnap report --base origin/main --strict
```

It says what has been weakened, and what you would have missed:

```text
checked less than before:
  tests/snapshots/axis__moving.wave
    tolerance of following_error: ±0.150 → ±0.500 mm, which hides a difference of 0.351 mm
```

It also writes the web page, which CI can attach to the pull request. The README of `cargo-wavesnap` has
[workflows for GitHub and Bitbucket](../../cargo-wavesnap/README.md#in-a-pull-request).

## Put pictures into your documentation

The pictures of accepted snapshots are files, so you can include them in `cargo doc`. They always show what the code
really does, because the test fails otherwise. This is how the drive of this example documents itself:

```rust
/// A drive with its motor, the load and the holding brake. This is how it switches on:
///
#[cfg_attr(doc, doc = include_str!("../tests/snapshots/axis__power_on.svg"))]
#[derive(Debug)]
pub struct Drive {
```

`cargo doc -p servo --open` shows it. Tables work in the same way, as they are Markdown files:

![](../../docs/media/rustdoc.png)
