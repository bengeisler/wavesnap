//! Chapter 1: The Power Drive System (PDS) state machine (`0x6040` / `0x6041`).

mod common;

use std::time::Duration;

use cia402::od::{Mode, RxPdo, State, cw};
use cia402::{Axis, DriveConfig};
use common::change;
use wavesnap::{Edge, Radix, Recorder, Recording, Table, Timebase, View, assert_snapshot, sample};

fn boot(skip_shutdown: bool) -> Recording {
    let mut axis = Axis::new(DriveConfig::default());
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    let mut rx = RxPdo {
        mode: Mode::ProfilePosition,
        ..RxPdo::default()
    };

    for t in 0..120 {
        rx.controlword = match axis.drive.state {
            State::NotReadyToSwitchOn => cw::DISABLE_VOLTAGE,
            State::SwitchOnDisabled if skip_shutdown => cw::ENABLE_OP_CMD,
            State::ReadyToSwitchOn => cw::SWITCH_ON_CMD,
            State::SwitchedOn | State::OperationEnabled => cw::ENABLE_OP_CMD,
            _ => cw::SHUTDOWN,
        };
        let tx = axis.cycle(rx);
        rec.tick(t);
        rec.sample_with("", &axis.drive, |s, drive| {
            s.nest("plc", |s| {
                s.field("controlword", rx.controlword);
            });
            s.nest("drive", |s| {
                s.field("statusword", tx.statusword);
                sample!(s, drive => { state, brake_opens });
            });
        });
    }
    rec.finish()
}

fn boot_view() -> View {
    let table = Table::of([
        "plc.controlword",
        "drive.statusword",
        "drive.state",
        "drive.brake_opens",
    ])
    .ruler(
        "power on",
        Edge::becomes("drive.state", "ReadyToSwitchOn"),
        Edge::becomes("drive.state", "OperationEnabled"),
    )
    .marker("brake opens", Edge::rise("drive.brake_opens"));

    View::of(table)
        .title("PDS boot sequence: 0x0006 -> 0x0007 -> 0x000F")
        .abbreviate("plc.controlword", "0x6040")
        .abbreviate("drive.statusword", "0x6041")
        .radix("plc.controlword", Radix::Hex)
        .radix("drive.statusword", Radix::Hex)
}

#[test]
fn power_on_table() {
    let recording = boot(false);
    assert_snapshot("power_on", &recording, &boot_view());
}

#[test]
fn skip_shutdown_fails() {
    let accepted = boot(false);
    let broken = boot(true);
    change("ch01_skip_shutdown", &accepted, &broken, &boot_view());
}

#[test]
fn statusword_bits() {
    let recording = boot(false);
    let view = View::of(Table::of(["drive.statusword", "drive.state"]))
        .title("Statusword bits (0x6041) during power-on")
        .abbreviate("drive.statusword", "0x6041")
        .radix("drive.statusword", Radix::Bin);
    assert_snapshot("statusword_bits", &recording, &view);
}
