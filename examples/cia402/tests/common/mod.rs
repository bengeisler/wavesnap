#![allow(dead_code)]

use std::{env, fs};

use cia402::od::sw;
use wavesnap::{Recording, Register, View, diff, render};

/// Shared `CiA` 402 Controlword (`0x6040`) register layout.
/// Mode-specific bits (4 and 5) are added by each mode's test.
pub fn controlword() -> Register {
    Register::new()
        .bit(0, "switch_on")
        .bit(1, "enable_voltage")
        .bit(2, "quick_stop")
        .bit(3, "enable_op")
        .bit(7, "fault_reset")
        .bit(8, "halt")
        .states(
            "command",
            [
                (0x0082, 0x0000, "Disable voltage"),
                (0x0086, 0x0002, "Quick stop"),
                (0x0087, 0x0006, "T2: Shutdown"),
                (0x008F, 0x0007, "T3: Switch on"),
                (0x008F, 0x000F, "T4: Enable operation"),
                (0x0080, 0x0080, "T15: Fault reset"),
            ],
        )
}

/// Shared `CiA` 402 Statusword (`0x6041`) register layout.
/// Mode-specific bits (12 and 13) are added by each mode's test.
pub fn statusword() -> Register {
    Register::new()
        .bit(0, "ready")
        .bit(1, "switched_on")
        .bit(2, "op_enabled")
        .bit(3, "fault")
        .bit(4, "voltage_enabled")
        .bit(5, "quick_stop")
        .bit(10, "target_reached")
        .states(
            "state",
            [
                (sw::FAULT_MASK.into(), 0x0000, "Not ready to switch on"),
                (
                    sw::FAULT_MASK.into(),
                    sw::DISABLED_BITS.into(),
                    "Switch on disabled",
                ),
                (
                    sw::STATE_MASK.into(),
                    sw::READY_BITS.into(),
                    "Ready to switch on",
                ),
                (
                    sw::STATE_MASK.into(),
                    sw::SWITCHED_ON_BITS.into(),
                    "Switched on",
                ),
                (
                    sw::STATE_MASK.into(),
                    sw::OP_ENABLED_BITS.into(),
                    "Operation enabled",
                ),
                (sw::STATE_MASK.into(), 0x0007, "Quick stop active"),
                (sw::FAULT_MASK.into(), 0x000F, "Fault reaction active"),
                (sw::FAULT_MASK.into(), sw::FAULT_BITS.into(), "Fault"),
            ],
        )
}

/// Writes a diff SVG into `changes/{name}.svg` (or checks it hasn't drifted on CI).
pub fn change(name: &str, accepted: &Recording, new: &Recording, view: &View) {
    let d = diff(accepted, new);
    assert!(!d.is_empty(), "expected a difference for `{name}`");
    let picture = render::document_diff(accepted, new, &d, view);
    write_change(name, picture.extension, &picture.text);
}

/// Writes an `assert_agree` pair SVG into `changes/{name}.svg`.
pub fn change_pair(
    name: &str,
    expected: (&str, &Recording),
    actual: (&str, &Recording),
    view: &View,
) {
    let picture = render::document_pair(expected, actual, view);
    write_change(name, picture.extension, &picture.text);
}

fn write_change(name: &str, ext: &str, text: &str) {
    let path = format!("{}/changes/{name}.{ext}", env!("CARGO_MANIFEST_DIR"));
    if fs::read_to_string(&path).is_ok_and(|existing| existing == text) {
        return;
    }
    assert!(env::var_os("CI").is_none(), "{path} is out of date");
    fs::create_dir_all(format!("{}/changes", env!("CARGO_MANIFEST_DIR"))).unwrap();
    fs::write(&path, text).unwrap();
}
