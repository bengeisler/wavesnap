//! Chapter 5: Modes of operation (`0x6060` / `0x6061`) with a custom hybrid Representation.

mod common;

use std::time::Duration;

use cia402::od::{Mode, RxPdo, cw};
use cia402::{Axis, DriveConfig};
use common::change;
use wavesnap::representation::{Cut, Output, Representation, Row, Section};
use wavesnap::{Edge, Radix, Recorder, Recording, Timebase, View, assert_snapshot};

fn mode_switch(ignore_display: bool) -> Recording {
    let mut axis = Axis::new(DriveConfig {
        pre_homed: true,
        ..DriveConfig::default()
    });
    axis.enable(Mode::Homing);

    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    let mut rx = RxPdo {
        controlword: cw::ENABLE_OP_CMD,
        mode: Mode::Homing,
        target_position: 0.0,
    };
    let (mut last_mode_req, mut last_mode_disp) = (Mode::Homing, Mode::Homing);
    let mut sent_pp_cmd = false;
    let mut last_ack = false;

    for t in 0..90 {
        // Start a homing move for 15 ms so the axis is actually moving when mode switch is requested.
        if (2..6).contains(&t) {
            rx.controlword = cw::ENABLE_OP_CMD | cw::OP_BIT4;
        } else if t == 18 {
            // Halt the homing motion and request Profile Position (mode 1).
            rx.controlword = cw::ENABLE_OP_CMD | cw::HALT;
            rx.mode = Mode::ProfilePosition;
        } else if t >= 19 && axis.drive.velocity.abs() < 1.0 && !sent_pp_cmd {
            rx.controlword = cw::ENABLE_OP_CMD;
        }

        // Send a PP target either too early (ignoring 0x6061) or once 0x6061 confirms PP.
        let ready = if ignore_display {
            t >= 20
        } else {
            axis.drive.mode_display == Mode::ProfilePosition
        };
        let mut sent_now = false;
        if ready && !sent_pp_cmd {
            sent_pp_cmd = true;
            sent_now = true;
            rx.target_position = 40.0;
            rx.controlword = cw::ENABLE_OP_CMD | cw::OP_BIT4;
        } else if sent_pp_cmd && axis.drive.set_point_ack {
            rx.controlword = cw::ENABLE_OP_CMD;
        }

        let tx = axis.cycle(rx);
        rec.tick(t);
        rec.sample_with("", &axis.drive, |s, drive| {
            s.debug("plc.mode", rx.mode);
            s.debug("drive.mode", tx.mode_display);
            s.field("drive.velocity", drive.velocity)
                .prec(0)
                .unit("mm/s");
            s.field("drive.position", drive.raw_position())
                .prec(1)
                .unit("mm");
        });

        if rx.mode != last_mode_req {
            last_mode_req = rx.mode;
            rec.message_with("plc", "drive", "set_mode", &rx.mode.code(), |s, code| {
                s.field("0x6060", *code);
            });
        }
        if sent_now {
            rec.message_with(
                "plc",
                "drive",
                "new_set_point",
                &rx.target_position,
                |s, pos| {
                    s.field("0x607A", *pos).prec(0).unit("mm");
                },
            );
        }
        if tx.mode_display != last_mode_disp {
            last_mode_disp = tx.mode_display;
            rec.message_with(
                "drive",
                "plc",
                "mode_display",
                &tx.mode_display.code(),
                |s, code| {
                    s.field("0x6061", *code);
                },
            );
        }
        if tx.statusword & cia402::od::sw::OP_BIT12 != 0
            && !last_ack
            && tx.mode_display == Mode::ProfilePosition
        {
            last_ack = true;
            rec.message_with(
                "drive",
                "plc",
                "set_point_ack",
                &tx.statusword,
                |s, word| {
                    s.field("0x6041", *word);
                },
            );
        }
    }
    rec.finish()
}

/// Custom hybrid diagram: messages next to drive mode, velocity note, and signal rulers.
#[derive(Debug)]
struct ModeHandshake;

impl Representation for ModeHandshake {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn sections(&self, recording: &Recording) -> Vec<Cut> {
        recording.cuts_at_messages()
    }

    fn draw(&self, section: &Section, row: &mut Row) {
        row.participants(["plc", "drive"]);
        let moving = section
            .real("drive.velocity")
            .is_some_and(|v| v.abs() >= 1.0);
        for (i, _) in section.messages() {
            row.start();
            row.value("drive.mode");
            row.note("axis", if moving { "moving" } else { "still" });
            row.arrow(i);
        }
        row.marker("axis stops", Edge::above("drive.velocity", -2));
        row.ruler(
            "mode switch",
            Edge::becomes("plc.mode", "ProfilePosition"),
            Edge::becomes("drive.mode", "ProfilePosition"),
        );
    }
}

fn mode_view() -> View {
    View::of(ModeHandshake)
        .title("Mode switch waits for standstill before 0x6061 confirms")
        .radix("0x6041", Radix::Hex)
}

#[test]
fn switch_mode_safely() {
    let safe = mode_switch(false);
    assert_snapshot("mode_switch", &safe, &mode_view());
}

#[test]
fn command_before_mode_display_ignored() {
    let safe = mode_switch(false);
    let early = mode_switch(true);
    change("ch05_early_command", &safe, &early, &mode_view());
}
