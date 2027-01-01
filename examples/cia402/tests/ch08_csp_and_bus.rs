//! Chapter 8: Cyclic Synchronous Position (`CSP`, mode 8) vs `PP`, and cyclic PDO bus traffic.

mod common;

use std::ops::Range;
use std::time::Duration;

use cia402::od::{Mode, RxPdo, cw};
use cia402::{Axis, DriveConfig, Planner};
use common::{change, change_pair};
use wavesnap::representation::{Cut, Output, Representation, Row, Section};
use wavesnap::{
    Interpolation, Plot, Recorder, Recording, Timebase, View, assert_agree, assert_snapshot, sample,
};

fn run_pp(accel: f64) -> Recording {
    let mut axis = Axis::new(DriveConfig {
        pre_homed: true,
        profile_accel: accel,
        profile_decel: accel,
        ..DriveConfig::default()
    });
    axis.enable(Mode::ProfilePosition);

    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    rec.time_tolerance(Duration::from_millis(3));
    let mut rx = RxPdo {
        controlword: cw::ENABLE_OP_CMD,
        mode: Mode::ProfilePosition,
        target_position: 120.0,
    };

    for t in 0..580 {
        rx.controlword = if (10..25).contains(&t) {
            cw::ENABLE_OP_CMD | cw::OP_BIT4
        } else {
            cw::ENABLE_OP_CMD
        };
        axis.cycle(rx);
        rec.tick(t);
        rec.sample_with("", &axis.drive, |s, drive| {
            s.field("position", drive.raw_position())
                .prec(2)
                .unit("mm")
                .tolerance(1.5);
            sample!(s, drive => {
                velocity: prec(1).unit("mm/s").tolerance(12.0).tolerance_percent(2.0),
                torque: prec(1).unit("%").tolerance(5.0),
            });
        });
    }
    rec.finish()
}

fn run_csp(plc_accel: f64) -> Recording {
    let mut axis = Axis::new(DriveConfig {
        pre_homed: true,
        ..DriveConfig::default()
    });
    axis.enable(Mode::CyclicSynchronousPosition);

    let mut planner = Planner::new(0.0, 400.0, plc_accel, plc_accel);
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    rec.time_tolerance(Duration::from_millis(3));

    for t in 0..580 {
        if t == 10 {
            planner.target = 120.0;
        }
        if t >= 10 {
            planner.step();
        }
        let rx = RxPdo {
            controlword: cw::ENABLE_OP_CMD,
            mode: Mode::CyclicSynchronousPosition,
            target_position: planner.position,
        };
        axis.cycle(rx);
        rec.tick(t);
        rec.sample_with("", &axis.drive, |s, drive| {
            s.field("position", drive.raw_position())
                .prec(2)
                .unit("mm")
                .tolerance(1.5);
            sample!(s, drive => {
                velocity: prec(1).unit("mm/s").tolerance(12.0).tolerance_percent(2.0),
                torque: prec(1).unit("%").tolerance(5.0),
            });
        });
    }
    rec.finish()
}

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

fn record_csp_bus(lost_cycles: Range<u64>) -> Recording {
    let mut axis = Axis::new(DriveConfig {
        pre_homed: true,
        ..DriveConfig::default()
    });
    axis.enable(Mode::CyclicSynchronousPosition);

    let mut planner = Planner::new(0.0, 400.0, 2000.0, 2000.0);
    planner.target = 200.0;
    let mut last_rx = RxPdo {
        controlword: cw::ENABLE_OP_CMD,
        mode: Mode::CyclicSynchronousPosition,
        target_position: 0.0,
    };

    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    for t in 0..320 {
        planner.step();
        let delivered = !lost_cycles.contains(&t);
        if delivered {
            last_rx.target_position = planner.position;
        }
        let tx = axis.cycle(last_rx);
        rec.tick(t);
        rec.sample_with("", &axis.drive, |s, drive| {
            sample!(s, drive => { state });
        });
        if t % 2 == 0 && delivered {
            rec.message_with(
                "plc",
                "drive",
                "rx_pdo",
                &last_rx.target_position,
                |s, pos| {
                    s.field("0x607A", *pos).prec(1).unit("mm");
                },
            );
        }
        if t % 2 == 1 {
            let pos = axis.drive.raw_position();
            rec.message_with("drive", "plc", "tx_pdo", &pos, |s, pos| {
                s.field("0x6064", *pos).prec(1).unit("mm");
                s.field("err", axis.drive.following_error)
                    .prec(2)
                    .unit("mm");
            });
            let _ = tx;
        }
    }
    rec.finish()
}

#[test]
fn csp_cyclic_pdo_traffic() {
    let clean = record_csp_bus(0..0);
    let view = View::of(CyclicPdoWithState)
        .title("Cyclic CSP PDO traffic (2 ms cycle) with drive state in close-ups");
    assert_snapshot("csp_bus", &clean, &view);

    let dropped = record_csp_bus(140..146);
    change("ch08_dropped_pdo", &clean, &dropped, &view);
}
