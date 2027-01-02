# 8. Cyclic Synchronous Position (`CSP`) and bus traffic

**CiA 402:** In Cyclic Synchronous Position mode (`0x6060 = 8`), the PLC runs the trajectory planner and streams a new `0x607A` target every bus cycle. The drive follows each setpoint directly and sets Statusword bit 12 (`Drive follows command`).

**wavesnap:** `assert_agree` compares two recordings against each other without accepting a snapshot—here, PP (drive planner) against CSP (PLC planner). `tolerance`, `tolerance_percent` and `time_tolerance` allow small transport lag, `Plot::difference` plots the gap `Δ position`, and `render::document_pair` draws the failure picture. For more than 100 cyclic PDO messages, wavesnap automatically switches to an interval overview and puts custom columns inside the zoomed sequence diagrams below it.

## Concept

PP and CSP move the same motor along the same ramp, only the location of the planner changes. Comparing them directly with `assert_agree` checks that the PLC's CSP planner matches the drive's internal PP profile:

- The first recording (`pp`) is the expected reference; the tolerance band lies around it.
- `time_tolerance(Duration::from_millis(3))` allows for the small timing shift across the fieldbus.
- `tolerance` and `tolerance_percent` bound the allowed difference in position, velocity and torque.

## Compare PP and CSP with `assert_agree`

Both `run_pp` and `run_csp` record the same signals with the same units and tolerances:

```rust
fn compare_view() -> View {
    let plot = Plot::of(["position", "velocity", "torque"])
        .interpolation("position", Interpolation::Linear)
        .interpolation("velocity", Interpolation::Linear)
        .difference("position");
    View::of(plot).title("Drive-internal PP planner vs. PLC-driven CSP trajectory")
}

#[test]
fn pp_and_csp_agree() {
    let pp = run_pp(2000.0);
    let csp = run_csp(2000.0);
    assert_agree("pp_vs_csp", ("pp", &pp), ("csp", &csp), &compare_view());
}
```

When both use `2000 mm/s²`, the curves stay inside the blue tolerance band and the picture is gray (`Δ position` stays near zero):

![](../tests/snapshots/ch08_csp_and_bus__pp_vs_csp.agree.svg)

`assert_agree` commits [`ch08_csp_and_bus__pp_vs_csp.agree`](../tests/snapshots/ch08_csp_and_bus__pp_vs_csp.agree) next to the picture so pull requests show if a tolerance is widened:

```text
tolerance time 3
tolerance signal position 1.50
tolerance signal torque 5.0
tolerance signal velocity 12.0 2%
```

## What goes wrong 1: wrong acceleration in the PLC planner

If the PLC planner uses `1200 mm/s²` instead of `2000 mm/s²`, `assert_agree` fails. `render::document_pair` draws the two recordings in blue (`pp`) and magenta (`csp`), highlights where they disagree in yellow, and shows the growing position lag in `Δ position`:

```rust
#[test]
fn csp_with_wrong_acceleration_differs() {
    let pp = run_pp(2000.0);
    let slow_csp = run_csp(1200.0);
    change_pair(
        "ch08_csp_wrong_accel",
        ("pp", &pp),
        ("csp", &slow_csp),
        &compare_view(),
    );
}
```

![](../changes/ch08_csp_wrong_accel.svg)

## Cyclic PDO bus traffic (>100 messages)

A CSP axis exchanges hundreds of PDO frames per move. Drawing an arrow for each one would fill pages. When a diagram has more than 100 messages and a regular cycle, wavesnap draws an overview over time:

- One curve per cyclic message showing the time since the previous frame (a gap becomes a peak).
- Curves for changing message fields (`0x607A`, `0x6064`, `err`).
- Zoomed sequence diagrams below for the unusual places, keeping any custom columns that your `Representation` adds:

```rust
/// Cyclic PDO telegrams (>100 messages) with drive state shown in the zoomed diagrams.
#[derive(Debug)]
struct CyclicPdoWithState;

impl Representation for CyclicPdoWithState {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn sections(&self, recording: &Recording) -> Vec<Cut> {
        recording.cuts_at_messages()
    }

    fn draw(&self, section: &Section, row: &mut Row) {
        row.participants(["plc", "drive"]);
        for (i, _) in section.messages() {
            row.start();
            row.after();
            row.value("state");
            row.arrow(i);
        }
    }
}
```

![](../tests/snapshots/ch08_csp_and_bus__csp_bus.svg)

## What goes wrong 2: lost cyclic PDO frames

If three `rx_pdo` frames are lost between 140 and 146 ms, the drive holds the stale `0x607A` target for 8 ms and then jumps to the new setpoint. The `rx_pdo` interval curve spikes from 2 ms to 8 ms, and the zoomed diagram (`A`) shows both the missing frames and the `OperationEnabled` state column next to the rising following error:

![](../changes/ch08_dropped_pdo.svg)

---

[Previous: 7. Profile Position (PP)](07-profile-position.md) | [Index](../README.md) | [Next: 9. Torque–speed envelope and position domain](09-envelope-and-position.md)
