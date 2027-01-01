# A servo axis: everything that wavesnap can do

This page goes through all features, in the order in which you need them. Each section first says what the feature is for, and
then shows it with the same machine. The [concepts](https://docs.rs/wavesnap) behind them are explained in the documentation.

The machine is a vertical servo axis with a holding brake. The axis is switched on, finds its zero position, moves 200 mm up
and stops. Controller and drive are simulated in [`src`](src), and all tests are in [`tests/axis.rs`](tests/axis.rs).

| | |
|---|---|
| **Record** | [Signals](#signals), [Groups](#groups), [Messages](#messages), [Log entries](#log-entries), [Trigger](#trigger) |
| **Compare** | [What makes a test fail](#what-makes-a-test-fail), [Tolerances](#tolerances) |
| **Show** | [Choose the signals](#choose-the-signals), [References](#references), [Rulers and markers](#rulers-and-markers), [Tables](#tables), [XY plots](#xy-plots), [Your own table](#your-own-table), [Long recordings](#long-recordings), [Thousands of messages](#thousands-of-messages) |
| **Review** | [In the terminal or in the browser](#in-the-terminal-or-in-the-browser), [A branch](#a-branch), [In CI](#in-ci) |
| **Document** | [Pictures in your documentation](#pictures-in-your-documentation) |

## Record

### Signals

A signal has one value in each cycle. `tick` says which cycle it is, and `sample!` records the fields of a struct. Numbers with
decimals need their number of decimal places (`prec`), because they are rounded when they are recorded.

This test switches the axis on and records the first 100 ms:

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

States are drawn as boxes with their names, and numbers and bools as curves:

![](tests/snapshots/axis__power_on.svg)

The recording is stored as text. It only contains changes, so you can also read it in a pull request:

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

### Groups

Signals with a common prefix form a group, such as `controller.setpoint` and `controller.speed`. You can use the name of a
group wherever a list of signals is expected. `nest_with` puts the fields of a struct into a group:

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

### Messages

A message goes from one participant to another, and can have fields with values. `SequenceDiagram` draws messages as arrows, from top
to bottom. Three options make them easier to read:

- `explain` writes the meaning next to a value.
- `ruler` measures the time from one message to the next.
- `Radix::Hex` writes numbers in hexadecimal, as in the manual of a device.

Here the controller switches the drive on step by step, and the drive confirms each step:

```rust
let sequence = SequenceDiagram::of(["plc", "drive"])
    .explain("controlword.value", 0x06, "Shut down")
    .explain("controlword.value", 0x07, "Switch on")
    .explain("controlword.value", 0x0F, "Enable operation")
    .ruler("response", "controlword", "statusword");
let view = View::of(sequence).radix("value", Radix::Hex);
```

![](tests/snapshots/axis__commands.svg)

If the drive has no voltage, it never confirms `Switch on`:

![](changes/commands.svg)

### Log entries

A log entry is a text at one moment. Use it for what the system reports itself, such as an error or a loaded recipe. The test
fails if an entry is missing, comes at another time or says something else. So don't use it to explain the test. A
[marker](#rulers-and-markers) is made for that.

In this test, something blocks the axis at 120 mm. The motor pushes with all it has, until the drive reports an error:

```rust
rec.log(&format!("fault {error:#06x}"));
```

The numbered line shows when that was, across all signals:

![](tests/snapshots/axis__blocked.svg)

### Trigger

With a trigger, the recording starts when something happens, as on an oscilloscope. This event is at 0 ms. Without any options,
the recording goes on to the last cycle. Three options change this:

- `before` also records some cycles before the trigger.
- `until` ends the recording when something else happens.
- `after` ends it some cycles after the trigger. With `until`, it is some cycles after this second event.

Use it if the time until the event can change, but doesn't matter for the test. Here we only want to see how the axis stops. How
long it has needed to find its zero position before, is another question:

```rust
rec.trigger(Edge::becomes("step", "Stopped"))
    .before(20)
    .after(80);
```

![](tests/snapshots/axis__stopping.svg)

Trigger on the cause, such as the stop, and not on its effect, such as the brake. wavesnap doesn't compare when the trigger
comes. So if you trigger on the brake, the test doesn't notice if the brake closes too late.

## Compare

### What makes a test fail

A test fails if any recorded value differs from the accepted one in the same cycle. The picture then shows both recordings: red
is gone, green is new, and gray is unchanged. The coloured background is where the test fails.

When the axis is switched on, the motor has to hold the load before the brake opens. Here the brake opens too early:

![](changes/power_on.svg)

For a moment, the load pulls the axis down by 0.26 mm, until the motor catches it.

### Tolerances

With a tolerance, a number may differ from the accepted one by this much. Without one, it has to be the same. The tolerance can
change during the recording.

While the axis moves, it is always a bit behind its setpoint. The test allows ±0.15 mm more or less during the movement, and
±0.05 mm after it:

```rust
sample!(s, drive => {
    position: prec(1).unit("mm").tolerance(1.0),
    following_error: prec(3).unit("mm").tolerance(if is_moving { 0.15 } else { 0.05 }),
});
```

The blue band shows what is allowed. With a lower gain, the axis falls behind too far, and leaves the band:

![](changes/moving.svg)

## Show

Nothing in this part can make a test fail, or hide a difference.

### Choose the signals

`Plot::of` draws only some of the recorded signals, in this order. The others are still compared, and listed below the picture:

```rust
let view = View::of(Plot::of(["drive.state", "drive.torque", "drive.position"]));
```

![](tests/snapshots/axis__signals.svg)

### References

A reference is a signal that you compare another one with, such as a setpoint or a limit. It is drawn as a thin line in the
same plot:

```rust
let view = View::of(Plot::of(["position"]).reference("setpoint", "position"));
```

Here the setpoint hasn't changed, so it is gray. The axis used to follow it (red), but now it is blocked and stays behind
(green):

![](changes/setpoint.svg)

### Rulers and markers

A ruler measures the time from one event to another. A marker shows a single event and says what it means. An event is a
change of a signal, for example `Edge::fall("brake_opens")`. So both stay at the right place if the recording changes.

When the axis stops, the motor has to hold the load until the brake is closed. This ruler measures for how long it does:

```rust
let view = View::of(Plot::all().ruler(
    "motor holds",
    Edge::fall("brake_opens"),
    Edge::below("torque", 1),
));
```

Here the motor lets go at once instead of after 40 ms, and the axis drops by 4.6 mm:

![](changes/stopping.svg)

This marker explains where the zero position comes from. `Interpolation::Linear` connects the values with sloped lines instead
of steps, because the speed changes steadily:

```rust
let plot = Plot::all()
    .interpolation("speed", Interpolation::Linear)
    .marker("the switch goes off: this is zero", Edge::fall("switch"));
```

![](tests/snapshots/axis__homing.svg)

### Tables

A table has a row for each change of its signals. This suits sequences of steps, where the order and the duration matter more
than the course of a curve. `@` is when a row starts, `for` is how long it lasts, and `■` is the end of the recording. An empty
cell has the same value as the one above it, so you see at once what changes:

```rust
let table = Table::of(["step", "state", "brake_opens"])
    .ruler(
        "homing",
        Edge::becomes("step", "FindSwitch"),
        Edge::becomes("step", "Move"),
    )
    .marker("the axis is at zero", Edge::becomes("step", "Move"));
```

| @ \[ms\] | for \[ms\] | step | state | brake_opens |  |
|---:|---:|---|---|---|---|
| 0 | 24 | SwitchOn | NotReadyToSwitchOn | 0 |  |
| 24 | 1 |  | SwitchOnDisabled |  |  |
| 25 | 10 |  | ReadyToSwitchOn |  |  |
| 35 | 41 |  | SwitchedOn |  |  |
| 76 | 20 |  |  | 1 |  |
| 96 | 562 | FindSwitch | OperationEnabled |  | ┐ homing 734 ms |
| 658 | 172 | LeaveSwitch |  |  | ┘ |
| 830 | 695 | Move |  |  | ◂ the axis is at zero |
| 1525 | 200 | InPosition |  |  |  |
| 1725 | 1 | Stopped |  |  |  |
| 1726 | 274 |  | ReadyToSwitchOn | 0 |  |
| 2000 | ■ |  |  |  |  |

Rulers and markers are next to the rows. This ruler says how long two steps take together.

### XY plots

An XY plot draws one signal over another. This one shows the load of the motor: its torque at each speed. You compare this with
the limits of the motor from its data sheet:

```rust
let view = View::of(XyPlot::of("speed", "torque"));
```

![](tests/snapshots/axis__load.svg)

The small loop on the left is the homing, the large one is the move. At 30 %, the motor only holds the load.

[A gantry](../over#example-a-gantry-over-the-distance-along-its-path) shows what differences look like.

### Your own table

If `Table` doesn't have the rows or columns that you need, implement `Representation`. `sections` says where a row starts, and
`draw` what it shows. You only name the signals. wavesnap fills in the values and marks the differences.

This table has a row for each step of the controller, with its duration and the position of the axis:

```rust
impl Representation for Steps {
    fn sections(&self, recording: &Recording) -> Vec<Cut> {
        recording.cuts_at_changes(["step"])
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        row.value("step");
        row.duration();
        row.value("position");
    }
}
```

If the axis looks for its reference switch more slowly, the terminal shows this:

```text
step          for [ms]                                             position [mm]
SwitchOn            96                                                       0.0
FindSwitch   562 → 839                     0.0  ⢤⣀⣀⣀⣀⣀⣀⣀  -41.8 → -40.7 (±0.5) ✗
LeaveSwitch   172 → 69  -41.8 → -40.7 (±0.5) ✗  ⣀⣀⣀⣀⣀⣀⣀⣀                   -40.0
Move               695                     0.0  ⠤⠤⠤⠖⠒⠚⠉⠉                   200.1
InPosition         200                   200.1  ⠉⠉⠉⠉⠉⠉⠉⠉                   200.0
Stopped      275 → 101
                     ■
position: differs 150–1676 ms (by at most 71.2 mm)
```

A value that changes during a step has a small curve between its value at the start and the one at the end. `✗` marks a value
that is off by more than its tolerance.

### Long recordings

If a difference is too small to see, wavesnap draws its place a second time, larger.

This test records everything from power-on to standstill. Again, the brake opens too early. Next to a movement of 200 mm, you
would hardly see that the axis sags by 0.3 mm:

![](changes/whole_cycle.svg)

### Thousands of messages

If there are very many cyclic messages, wavesnap draws a curve instead of arrows. It shows how long ago the last message was,
and has a peak where one is missing. Only the messages around such a place are drawn as arrows.

The controller sends a new setpoint every 4 ms. In this recording, two of 400 messages are lost:

![](changes/telegrams.svg)

## Review

### In the terminal or in the browser

A failing test prints the differences in the terminal. This is the blocked axis [from above](#references), without colors:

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
```

The dotted line is the setpoint, and the bar at the bottom marks where the test fails.

`cargo wavesnap review` goes through all differences. You can move through time, zoom in, and accept or reject each one:

![](../../docs/media/review.gif)

`cargo wavesnap report` writes the same as a web page:

![](../../docs/media/report.gif)

To try it, change a value in `Setup::default()` in [`src/lib.rs`](src/lib.rs):

```sh
cargo test -p servo
cargo wavesnap review
```

### A branch

If the author of a change has already accepted the new recordings, all tests pass and nothing waits for a review. With
`--base`, you review the branch compared with another one:

```sh
cargo wavesnap review --base main
```

### In CI

A test can also pass because it checks less than before: a tolerance is larger, or a signal is no longer recorded. With
`--strict`, the command fails in this case:

```sh
cargo wavesnap report --base origin/main --strict
```

Here somebody has lowered the gain, and widened the tolerance of the following error from ±0.15 to ±0.5 mm:

```text
checked less than before:
  tests/snapshots/axis__moving.wave
    tolerance of following_error: ±0.150 → ±0.500 mm, which hides a difference of 0.351 mm
```

The command also writes the web page, which CI can attach to the pull request. The README of `cargo-wavesnap` has
[workflows for GitHub and Bitbucket](../../cargo-wavesnap/README.md#in-a-pull-request).

## Document

### Pictures in your documentation

The picture of an accepted recording is a file, so you can include it in `cargo doc`. It always shows what the code really does,
because the test fails otherwise. Images and tables work in the same way:

```rust
/// A drive with its motor, the load and the holding brake. This is how it switches on:
///
#[cfg_attr(doc, doc = include_str!("../tests/snapshots/axis__power_on.svg"))]
#[derive(Debug)]
pub struct Drive {
```

![](../../docs/media/rustdoc.png)
