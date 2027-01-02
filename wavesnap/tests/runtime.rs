//! End to end: `assert_snapshot` finds the test file, reads `tests/snapshots/runtime__pump.wave`
//! and passes. (Mismatches and update modes are unit-tested in `src/runtime.rs`, where they can
//! write to a temporary directory.)

use wavesnap::{Recorder, Timebase, View, assert_snapshot};

#[test]
fn matches_the_accepted_snapshot() {
    let mut rec = Recorder::new(Timebase::ticks());
    let on = rec.bool("pump.on");
    let state = rec.enumeration("pump.state", ["Idle", "Run"]);
    for t in 0..10 {
        rec.tick(t);
        rec.set(on, t >= 3);
        rec.set(state, if t >= 3 { "Run" } else { "Idle" });
    }
    assert_snapshot("pump", &rec.finish(), &View::default());
}
