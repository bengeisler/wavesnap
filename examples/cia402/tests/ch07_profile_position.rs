//! Chapter 7: Profile Position (`PP`, mode 1) set-point handshake (bits 4, 5, 10, 12).

mod common;

use std::time::Duration;

use cia402::od::{Mode, RxPdo, cw, sw};
use cia402::{Axis, DriveConfig};
use common::{change, controlword, statusword};
use wavesnap::representation::{Cut, Representation, Row, Section};
use wavesnap::{
    Edge, Interpolation, Plot, Recorder, Recording, Timebase, View, assert_snapshot, sample,
};

#[derive(Debug, Clone, Copy)]
enum PpScenario {
    /// Two moves with bit 5 = 0 (buffered), clearing bit 4 after bit 12 acks.
    Buffered,
    /// Bug: controller forgets to clear bit 4 after the first ack -> second target is ignored.
    ForgotClearBit4,
    /// Bit 5 = 1: second target redirects the drive immediately without stopping at 80 mm.
    ChangeImmediately,
}

fn pp_moves(scenario: PpScenario) -> Recording {
    let cw_reg = controlword().bit(4, "new_setpoint").bit(5, "change_imm");
    let sw_reg = statusword().bit(12, "setpoint_ack");
    let mut axis = Axis::new(DriveConfig {
        pre_homed: true,
        ..DriveConfig::default()
    });
    axis.enable(Mode::ProfilePosition);

    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    let mut rx = RxPdo {
        controlword: cw::ENABLE_OP_CMD,
        mode: Mode::ProfilePosition,
        target_position: 0.0,
    };

    for t in 0..850 {
        match scenario {
            PpScenario::Buffered => {
                if (10..30).contains(&t) {
                    rx.target_position = 80.0;
                    rx.controlword = cw::ENABLE_OP_CMD | cw::OP_BIT4;
                } else if (200..220).contains(&t) {
                    // Buffered while the first move is still running (bit 5 = 0).
                    rx.target_position = 160.0;
                    rx.controlword = cw::ENABLE_OP_CMD | cw::OP_BIT4;
                } else {
                    rx.controlword = cw::ENABLE_OP_CMD;
                }
            }
            PpScenario::ForgotClearBit4 => {
                if t >= 10 {
                    rx.target_position = if t < 200 { 80.0 } else { 160.0 };
                    // Bit 4 stays high the entire time: no second rising edge!
                    rx.controlword = cw::ENABLE_OP_CMD | cw::OP_BIT4;
                }
            }
            PpScenario::ChangeImmediately => {
                if (10..30).contains(&t) {
                    rx.target_position = 80.0;
                    rx.controlword = cw::ENABLE_OP_CMD | cw::OP_BIT4;
                } else if (200..220).contains(&t) {
                    rx.target_position = 160.0;
                    rx.controlword = cw::ENABLE_OP_CMD | cw::OP_BIT4 | cw::CHANGE_SET_IMMEDIATELY;
                } else {
                    rx.controlword = cw::ENABLE_OP_CMD;
                }
            }
        }

        let tx = axis.cycle(rx);
        rec.tick(t);
        rec.sample_with("", &axis.drive, |s, drive| {
            s.field("controlword", rx.controlword).bits(&cw_reg);
            s.field("statusword", tx.statusword).bits(&sw_reg);
            s.field("target", rx.target_position).prec(0).unit("mm");
            sample!(s, drive => {
                velocity: prec(0).unit("mm/s"),
                demand_position: prec(1).unit("mm"),
            });
            s.field("position", drive.raw_position()).prec(1).unit("mm");
        });
    }
    rec.finish()
}

/// Custom table decoding `CiA` 402 PP handshake bits from `controlword` and `statusword`.
#[derive(Debug)]
struct PpHandshakeTable;

impl Representation for PpHandshakeTable {
    fn sections(&self, recording: &Recording) -> Vec<Cut> {
        recording.cuts_at_changes(["controlword", "statusword"])
    }

    fn draw(&self, section: &Section, row: &mut Row) {
        row.start();
        row.duration();
        row.value("controlword");
        let cw_val = section
            .int("controlword")
            .and_then(|v| u16::try_from(v).ok())
            .unwrap_or(0);
        let mut cw_bits = Vec::new();
        if cw_val & cw::OP_BIT4 != 0 {
            cw_bits.push("NewSP");
        }
        if cw_val & cw::CHANGE_SET_IMMEDIATELY != 0 {
            cw_bits.push("Immed");
        }
        if cw_val & cw::HALT != 0 {
            cw_bits.push("Halt");
        }
        row.note("0x6040 bits", &cw_bits.join(" | "));

        row.value("statusword");
        let sw_val = section
            .int("statusword")
            .and_then(|v| u16::try_from(v).ok())
            .unwrap_or(0);
        let mut sw_bits = Vec::new();
        if sw_val & sw::OP_BIT12 != 0 {
            sw_bits.push("Ack");
        }
        if sw_val & sw::TARGET_REACHED != 0 {
            sw_bits.push("Reached");
        }
        row.note("0x6041 bits", &sw_bits.join(" | "));
        row.value("target");
        row.value("position");
        row.bar("velocity", 0.0, 400.0);
    }
}

fn pp_view() -> View {
    let curves = Plot::of([
        "controlword",
        "controlword.new_setpoint",
        "controlword.change_imm",
        "statusword",
        "statusword.target_reached",
        "statusword.setpoint_ack",
        "velocity",
        "position",
    ])
    .reference("position", "demand_position")
    .interpolation("velocity", Interpolation::Linear)
    .interpolation("position", Interpolation::Linear)
    .marker(
        "bit 4: new set-point",
        Edge::rise("controlword.new_setpoint"),
    )
    .marker("bit 12: ack", Edge::rise("statusword.setpoint_ack"));

    View::of(PpHandshakeTable)
        .also("curves", curves)
        .title("Profile Position: buffered set-point handshake (bit 4 <-> bit 12)")
}

#[test]
fn pp_buffered_handshake() {
    let buffered = pp_moves(PpScenario::Buffered);
    assert_snapshot("pp_buffered", &buffered, &pp_view());
}

#[test]
fn pp_forgot_clear_bit4() {
    let buffered = pp_moves(PpScenario::Buffered);
    let stuck = pp_moves(PpScenario::ForgotClearBit4);
    change("ch07_forgot_clear_bit4", &buffered, &stuck, &pp_view());
}

#[test]
fn pp_change_immediately() {
    let buffered = pp_moves(PpScenario::Buffered);
    let immediate = pp_moves(PpScenario::ChangeImmediately);
    let (_, curves) = pp_view().pictures().nth(1).unwrap();
    change("ch07_change_immediately", &buffered, &immediate, &curves);
}
