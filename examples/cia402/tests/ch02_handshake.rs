//! Chapter 2: Master–drive handshake and one recording in two views (`View::also`).

mod common;

use std::time::Duration;

use cia402::od::{Mode, RxPdo, State, cw, sw};
use cia402::{Axis, DriveConfig};
use common::change;
use wavesnap::{
    Radix, Recorder, Recording, SequenceDiagram, Table, Timebase, View, assert_snapshot, sample,
};

fn boot_with_messages(config: DriveConfig) -> Recording {
    let mut axis = Axis::new(config);
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    let mut rx = RxPdo {
        mode: Mode::ProfilePosition,
        ..RxPdo::default()
    };
    let (mut prev_control, mut prev_status) = (u16::MAX, u16::MAX);

    for t in 0..120 {
        rx.controlword = match axis.drive.state {
            State::NotReadyToSwitchOn => cw::DISABLE_VOLTAGE,
            State::ReadyToSwitchOn => cw::SWITCH_ON_CMD,
            State::SwitchedOn | State::OperationEnabled => cw::ENABLE_OP_CMD,
            _ => cw::SHUTDOWN,
        };
        let tx = axis.cycle(rx);
        rec.tick(t);

        rec.sample_with("", &axis.drive, |s, drive| {
            s.field("controlword", rx.controlword);
            s.field("statusword", tx.statusword);
            sample!(s, drive => { state, brake_opens });
        });

        if rx.controlword != prev_control {
            prev_control = rx.controlword;
            rec.message_with("plc", "drive", "rx_pdo", &rx.controlword, |s, word| {
                s.field("cw", *word);
            });
        }
        if tx.statusword != prev_status {
            prev_status = tx.statusword;
            rec.message_with("drive", "plc", "tx_pdo", &tx.statusword, |s, word| {
                s.field("sw", *word);
            });
        }
    }
    rec.finish()
}

fn handshake_view() -> View {
    let sequence = SequenceDiagram::of(["plc", "drive"])
        .explain("rx_pdo.cw", cw::SHUTDOWN, "T2: Shutdown")
        .explain("rx_pdo.cw", cw::SWITCH_ON_CMD, "T3: Switch on")
        .explain("rx_pdo.cw", cw::ENABLE_OP_CMD, "T4: Enable operation")
        .explain_bits(
            "tx_pdo.sw",
            sw::FAULT_MASK.into(),
            sw::DISABLED_BITS.into(),
            "Switch on disabled",
        )
        .explain_bits(
            "tx_pdo.sw",
            sw::STATE_MASK.into(),
            sw::READY_BITS.into(),
            "Ready to switch on",
        )
        .explain_bits(
            "tx_pdo.sw",
            sw::STATE_MASK.into(),
            sw::SWITCHED_ON_BITS.into(),
            "Switched on",
        )
        .explain_bits(
            "tx_pdo.sw",
            sw::STATE_MASK.into(),
            sw::OP_ENABLED_BITS.into(),
            "Operation enabled",
        )
        .explain_bits(
            "tx_pdo.sw",
            sw::VOLTAGE_ENABLED.into(),
            0,
            "No DC bus voltage",
        )
        .ruler("confirm", "rx_pdo", "tx_pdo");

    View::of(Table::all())
        .also("telegrams", sequence)
        .title("One recording: state table and PDO handshake")
        .radix("controlword", Radix::Hex)
        .radix("statusword", Radix::Hex)
        .radix("cw", Radix::Hex)
        .radix("sw", Radix::Hex)
}

#[test]
fn boot_two_views() {
    let recording = boot_with_messages(DriveConfig::default());
    assert_snapshot("boot", &recording, &handshake_view());
}

#[test]
fn missing_dc_voltage() {
    let accepted = boot_with_messages(DriveConfig::default());
    let no_voltage = boot_with_messages(DriveConfig {
        dc_voltage: false,
        ..DriveConfig::default()
    });
    let (_, telegrams) = handshake_view().pictures().nth(1).unwrap();
    change("ch02_no_voltage", &accepted, &no_voltage, &telegrams);
}
