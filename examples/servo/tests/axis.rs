//! A test for each section of the README. `change` draws the pictures of what goes wrong.

mod common;

use std::ops::Range;
use std::time::Duration;

use common::{change, each_cycle, record};
use servo::{Axis, Buttons, Setup, Step};
use wavesnap::render::{TermOptions, terminal_diff};
use wavesnap::representation::{Cut, Representation, Row, Section};
use wavesnap::{
    Edge, Interpolation, Plot, Recorder, Recording, Register, SequenceDiagram, Table, Timebase,
    View, XyPlot, assert_snapshot, diff, sample,
};

const README: &str = include_str!("../README.md");

/// All code in the README is from here or from the drive.
#[test]
fn readme() {
    let words = |text: &str| text.split_whitespace().collect::<String>();
    let code = [include_str!("axis.rs"), include_str!("../src/drive.rs")];
    let all = words(&code.concat());
    for block in README.split("```rust\n").skip(1) {
        let (code, _) = block.split_once("```").unwrap();
        assert!(all.contains(&words(code)), "{code}");
    }
    let snapshot = include_str!("snapshots/axis__power_on.wave");
    let (_, excerpt) = README.split_once("```text\nsignal").unwrap();
    let (excerpt, _) = excerpt.split_once("```").unwrap();
    assert!(snapshot.contains(excerpt), "{excerpt}");
}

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

#[test]
fn power_on_with_early_brake() {
    let setup = Setup {
        brake_opens_after: 0,
        ..Setup::default()
    };
    let accepted = switch_on(Setup::default());
    change("power_on", &accepted, &switch_on(setup), &View::default());
}

#[test]
fn signals() {
    let setup = Setup {
        obstacle: Some(120.0),
        ..Setup::default()
    };
    let recording = record(setup, Step::Move, 350..500, |s, axis| {
        s.nest_with("controller", &axis.controller, |s, controller| {
            sample!(s, controller => {
                step,
                control,
                setpoint: prec(1).unit("mm"),
                speed: prec(0).unit("mm/s"),
            });
        });
        s.nest_with("drive", &axis.drive, |s, drive| {
            sample!(s, drive => {
                state,
                brake_opens,
                torque: prec(0).unit("%"),
                position: prec(1).unit("mm"),
                speed: prec(0).unit("mm/s"),
            });
        });
    });
    let view = View::of(Plot::of(["drive.state", "drive.torque", "drive.position"]));
    assert_snapshot("signals", &recording, &view);
}

#[test]
fn setpoint() {
    let run = |setup| {
        record(setup, Step::Move, 370..409, |s, axis| {
            s.field("setpoint", axis.controller.setpoint)
                .prec(1)
                .unit("mm");
            s.field("position", axis.drive.position).prec(1).unit("mm");
        })
    };
    let view = View::of(Plot::of(["position"]).reference("position", "setpoint"));
    let accepted = run(Setup::default());
    assert_snapshot("setpoint", &accepted, &view);

    let setup = Setup {
        obstacle: Some(120.0),
        ..Setup::default()
    };
    let new = run(setup);
    change("setpoint", &accepted, &new, &view);

    let options = TermOptions::default().width(90);
    let text = terminal_diff(&accepted, &new, &diff(&accepted, &new), &view, &options);
    assert!(README.contains(text.trim_end()), "{text}");
}

#[test]
fn commands() {
    let statusword = Register::new().states(
        "state",
        [
            (0x4F, 0x00, "Not ready to switch on"),
            (0x4F, 0x40, "Switch on disabled"),
            (0x6F, 0x21, "Ready to switch on"),
            (0x6F, 0x23, "Switched on"),
            (0x6F, 0x27, "Operation enabled"),
            (0x4F, 0x0F, "Fault reaction active"),
            (0x4F, 0x08, "Fault"),
        ],
    );
    let controlword = Register::new().states(
        "command",
        [
            (0x87, 0x06, "Shut down"),
            (0x8F, 0x07, "Switch on"),
            (0x8F, 0x0F, "Enable operation"),
        ],
    );
    let run = |setup| {
        let (mut status, mut control) = (0, 0);
        each_cycle(setup, Step::SwitchOn, 0..120, |rec, axis| {
            let (drive, controller) = (&axis.drive, &axis.controller);
            if drive.status() != status {
                status = drive.status();
                rec.message_with("drive", "plc", "statusword", drive, |s, drive| {
                    s.field("value", drive.status()).bits(&statusword);
                });
            }
            if controller.control != control {
                control = controller.control;
                rec.message_with("plc", "drive", "controlword", &control, |s, value| {
                    s.field("value", *value).bits(&controlword);
                });
            }
        })
    };
    let sequence = SequenceDiagram::of(["plc", "drive"])
        .explain_states("controlword.value.command")
        .explain_states("statusword.value.state")
        .ruler("response", "controlword", "statusword");
    let view = View::of(sequence);
    let accepted = run(Setup::default());
    assert_snapshot("commands", &accepted, &view);

    let setup = Setup {
        no_voltage: true,
        ..Setup::default()
    };
    change("commands", &accepted, &run(setup), &view);
}

#[test]
fn homing() {
    let recording = record(Setup::default(), Step::FindSwitch, 0..800, |s, axis| {
        let drive = &axis.drive;
        s.debug("step", axis.controller.step);
        s.field("switch", drive.switch());
        sample!(s, drive => {
            speed: prec(1).unit("mm/s"),
            position: prec(2).unit("mm"),
        });
    });
    let plot = Plot::all()
        .interpolation("speed", Interpolation::Linear)
        .marker("the switch goes off: this is zero", Edge::fall("switch"));
    assert_snapshot("homing", &recording, &View::of(plot));
}

#[test]
fn sequence() {
    let recording = record(Setup::default(), Step::SwitchOn, 0..2000, |s, axis| {
        s.debug("step", axis.controller.step);
        s.debug("state", axis.drive.state);
        s.field("brake_opens", axis.drive.brake_opens);
    });
    let table = Table::of(["step", "state", "brake_opens"])
        .ruler(
            "homing",
            Edge::becomes("step", "FindSwitch"),
            Edge::becomes("step", "Move"),
        )
        .marker("the axis is at zero", Edge::becomes("step", "Move"));
    assert_snapshot("sequence", &recording, &View::of(table));
}

/// A row for each step, with its position.
#[derive(Debug)]
struct Steps;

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

#[test]
fn steps() {
    let run = |setup| {
        record(setup, Step::SwitchOn, 0..2000, |s, axis| {
            s.debug("step", axis.controller.step);
            s.field("position", axis.drive.position)
                .prec(1)
                .unit("mm")
                .tolerance(0.5);
        })
    };
    let view = View::of(Steps);
    let accepted = run(Setup::default());
    assert_snapshot("steps", &accepted, &view);

    let setup = Setup {
        homing_speed: 50.0,
        ..Setup::default()
    };
    change("steps", &accepted, &run(setup), &view);
}

#[test]
fn moving() {
    let run = |setup| {
        record(setup, Step::Move, 0..800, |s, axis| {
            let drive = &axis.drive;
            let is_moving = axis.controller.step == Step::Move;
            sample!(s, drive => {
                position: prec(1).unit("mm").tolerance(1.0),
                following_error: prec(3).unit("mm").tolerance(if is_moving { 0.15 } else { 0.05 }),
            });
        })
    };
    let view = View::of(Plot::all());
    let accepted = run(Setup::default());
    assert_snapshot("moving", &accepted, &view);

    let setup = Setup {
        gain: 40.0,
        ..Setup::default()
    };
    change("moving", &accepted, &run(setup), &view);
}

fn stop(setup: Setup) -> Recording {
    let mut axis = Axis::new(setup);
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    rec.trigger(Edge::becomes("step", "Stopped"))
        .before(20)
        .after(80);
    for t in 0..2500 {
        axis.cycle(Buttons { stop: t >= 2000 });
        rec.tick(t);
        rec.sample_with("", &axis, |s, axis| {
            s.debug("step", axis.controller.step);
            let drive = &axis.drive;
            sample!(s, drive => {
                brake_opens,
                torque: prec(0).unit("%"),
                position: prec(2).unit("mm"),
            });
        });
    }
    rec.finish()
}

#[test]
fn stopping() {
    let view = View::of(Plot::all().ruler(
        "motor holds",
        Edge::fall("brake_opens"),
        Edge::below("torque", 1),
    ));
    let accepted = stop(Setup::default());
    assert_snapshot("stopping", &accepted, &view);

    let setup = Setup {
        torque_off_after: 0,
        ..Setup::default()
    };
    change("stopping", &accepted, &stop(setup), &view);
}

/// The time that the axis needs before doesn't matter.
#[test]
fn stopping_after_slower_homing() {
    let setup = Setup {
        homing_speed: 50.0,
        ..Setup::default()
    };
    assert_eq!(stop(Setup::default()), stop(setup));
}

#[test]
fn blocked() {
    let setup = Setup {
        obstacle: Some(120.0),
        ..Setup::default()
    };
    let mut error = 0;
    let recording = each_cycle(setup, Step::Move, 350..500, |rec, axis| {
        let drive = &axis.drive;
        rec.sample_with("", drive, |s, drive| {
            sample!(s, drive => {
                state,
                brake_opens,
                torque: prec(0).unit("%"),
                following_error: prec(1).unit("mm"),
            });
        });
        if drive.error != error {
            error = drive.error;
            rec.log(&format!("fault {error:#06x}"));
        }
    });
    assert_snapshot("blocked", &recording, &View::default());
}

#[test]
fn whole_cycle() {
    let run = |setup| {
        record(setup, Step::SwitchOn, 0..2000, |s, axis| {
            let drive = &axis.drive;
            s.debug("step", axis.controller.step);
            sample!(s, drive => { brake_opens, position: prec(1).unit("mm") });
        })
    };
    let view = View::default();
    let accepted = run(Setup::default());
    assert_snapshot("whole_cycle", &accepted, &view);

    let setup = Setup {
        brake_opens_after: 0,
        ..Setup::default()
    };
    change("whole_cycle", &accepted, &run(setup), &view);
}

#[test]
fn telegrams() {
    let run = |lost: Range<u64>| {
        let mut t = 0;
        each_cycle(Setup::default(), Step::Move, 0..800, |rec, axis| {
            if t % 4 == 0 && !lost.contains(&t) {
                rec.message_with("plc", "drive", "setpoint", axis, |s, axis| {
                    s.field("position", axis.controller.setpoint)
                        .prec(1)
                        .unit("mm");
                });
            }
            if t % 4 == 1 {
                rec.message_with("drive", "plc", "actual", axis, |s, axis| {
                    s.field("position", axis.drive.position).prec(1).unit("mm");
                });
            }
            t += 1;
        })
    };
    let view = View::of(SequenceDiagram::all());
    let accepted = run(0..0);
    assert_snapshot("telegrams", &accepted, &view);
    change("telegrams", &accepted, &run(300..305), &view);
}

#[test]
fn load() {
    let run = |setup| {
        record(setup, Step::FindSwitch, 0..1630, |s, axis| {
            s.field("speed", axis.drive.speed).prec(0).unit("mm/s");
            (s.field("torque", axis.drive.torque).prec(1))
                .unit("%")
                .tolerance(1.0);
        })
    };
    let view = View::of(XyPlot::of("speed", "torque"));
    assert_snapshot("load", &run(Setup::default()), &view);
}
