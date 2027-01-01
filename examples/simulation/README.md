# Compare a machine with its simulation

## The concept

**Usually, a test compares a recording with an accepted one.** That one comes from the same program, and a person has looked at it
once.

**A test can also compare two recordings with each other.** Then nobody has to accept anything, because one of them already says
what is right. For a simulation, this is the measurement of the real machine. For a new controller, it can be the old one.

Such a test has three steps:

1. **Record both in the same way.** Two recordings can only be compared if they have the same signals, with the same names, units
   and decimal places. So use the same function for both.
2. **Give both the same start.** The clocks of two systems know nothing of each other. So both recordings start when the same
   thing happens. This is their trigger.
3. **Say how much they may differ.** A measurement has noise, and a simulation leaves something out. So the values need a
   tolerance, and so does the time.

**The first recording is the expected one.** The tolerance lies around its values, and the second recording has to have all of its
signals. So the one that you trust comes first.

### Where the trigger should be

A measurement doesn't have a value for every moment, but for example one every 4 ms. If the setpoint is 0 rpm in one row and
40 rpm in the next one, nobody knows when it began to rise. A trigger on this moment can be wrong by up to 4 ms, and then
everything after it is too early or too late.

**So use a limit on the ramp, and not its beginning.** If the setpoint goes from 0 to 1500 rpm, `Edge::above("setpoint", 150)` is
a good trigger. In one row it is below 150 rpm and in the next one above, and in between it rises evenly. So wavesnap can
calculate when it was at exactly 150 rpm.

### Which tolerances you need

| Tolerance | For |
|---|---|
| `tolerance` | noise, which is always about the same |
| `tolerance_percent` | deviations that grow with the value. If a signal has both, the one that allows more counts |
| `time_tolerance` | what happens a little earlier or later. Without it, a small shift would already be a large difference where a curve is steep |

The time between two rows of the measurement is a good start for the tolerance of the time.

## The example

A motor goes to 1500 rpm within 100 ms. After 400 ms, it gets a load. The test compares its measurement with the simulation in
[`src/lib.rs`](src/lib.rs), and is in [`tests/drive.rs`](tests/drive.rs).

There is no real motor here. The measurement is calculated as well, but with noise, more friction, and rows that aren't evenly
spaced.

### Read the measurement

wavesnap doesn't read any file formats. It takes rows, and there are crates that turn a file into rows. Each row becomes a
struct:

```rust
fn from_csv(path: &str) -> Vec<Row> {
    let mut reader = csv::Reader::from_path(path).unwrap();
    reader.deserialize().map(Result::unwrap).collect()
}
```

This uses the crates [`csv`](https://docs.rs/csv) and [`serde`](https://serde.rs). The struct has a field for each column, here
`time`, `state`, `setpoint`, `speed` and `torque`:

```text
time,state,setpoint,speed,torque
12.0703,Accelerating,153.0,36.5,2.259
12.0745,Accelerating,217.5,69.1,2.930
```

Some tools write JSON Lines instead, with one object per line. Only the function that reads the file is another one, here with
[`serde_json`](https://docs.rs/serde_json):

```rust
fn from_json_lines(path: &str) -> Vec<Row> {
    let text = fs::read_to_string(path).unwrap();
    let rows = text.lines().map(serde_json::from_str);
    rows.map(Result::unwrap).collect()
}
```

### Record both in the same way

The simulation returns the same rows, so `record` can be used for both. It contains all three steps: the signals, the trigger
and the tolerances.

```rust
fn record(rows: &[Row]) -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(2)));
    rec.trigger(Edge::above("setpoint", 150)).before(25).after(300);
    rec.time_tolerance(Duration::from_millis(4));
    rec.sample_rows(
        rows,
        |row| Duration::from_secs_f64(row.time),
        |s, row| {
            sample!(s, row => {
                state,
                setpoint: prec(0).unit("rpm").tolerance(20.0),
                speed: prec(0).unit("rpm").tolerance(20.0).tolerance_percent(2.0),
                torque: prec(2).unit("Nm").tolerance(0.4),
            });
        },
    );
    rec.finish()
}
```

The rows have other times in both: one every 4 ms in the measurement, and one every 0.1 ms in the simulation. `sample_rows`
calculates the values every 2 ms, so that they can be compared.

If your simulation calls its values something else, only the code that fills `Row` has to know this.

### Compare them

Each recording gets a name for the picture:

```rust
let measured = record(&from_csv("data/start.csv"));
let simulated = record(&simulate(Motor::default()));
assert_agree(
    "start",
    ("measured", &measured),
    ("simulated", &simulated),
    &view(),
);
```

If they agree, everything is gray. You still see both curves, and the blue band is what the tolerance allows:

![](tests/snapshots/drive__start.agree.svg)

### Find the cause of a difference

Now the simulation doesn't know about the friction. The test fails where the background is yellow:

![](changes/without_friction.svg)

`Δ torque` at the bottom is the difference between both. The view asks for it:

```rust
let plot = Plot::of(["state", "speed", "torque"])
    .reference("setpoint", "speed")
    .difference("torque");
```

It often shows the cause. Here it is always about -0.9 Nm, but only while the motor turns. So something is missing that doesn't
depend on the speed or the load: the friction.

### In a pull request

If the test passes, it writes two files next to it, and both belong into the repository. One is the picture. The other one,
[`drive__start.agree`](tests/snapshots/drive__start.agree), has the signals with their tolerances:

```text
tolerance time 2
tolerance signal setpoint 20
tolerance signal speed 20 2%
tolerance signal torque 0.40
```

So nobody can make the test pass with a larger tolerance without changing this file. The tolerance of the time is in cycles of
2 ms here.
