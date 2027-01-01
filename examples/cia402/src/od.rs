//! `CiA` 402 object dictionary constants, states, modes and PDO structures.

/// Drive states of the Power Drive System (PDS) finite state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    NotReadyToSwitchOn,
    SwitchOnDisabled,
    ReadyToSwitchOn,
    SwitchedOn,
    OperationEnabled,
    QuickStopActive,
    FaultReactionActive,
    Fault,
}

/// Modes of operation (`0x6060` / `0x6061`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    None,
    ProfilePosition,
    Homing,
    CyclicSynchronousPosition,
}

impl Mode {
    /// Numeric value in objects `0x6060` and `0x6061`.
    #[must_use]
    pub const fn code(self) -> i8 {
        match self {
            Self::None => 0,
            Self::ProfilePosition => 1,
            Self::Homing => 6,
            Self::CyclicSynchronousPosition => 8,
        }
    }

    /// Short `CiA` 402 name of the mode.
    #[must_use]
    pub const fn short(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::ProfilePosition => "PP",
            Self::Homing => "HM",
            Self::CyclicSynchronousPosition => "CSP",
        }
    }
}

/// Behavior during quick stop (`0x605A`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuickStopOption {
    /// `0`: disable drive immediately (coast to stop), then `SwitchOnDisabled`.
    Disable,
    /// `1`: decelerate on slow-down ramp (`0x6084`), then `SwitchOnDisabled`.
    SlowDownRamp,
    /// `2`: decelerate on quick-stop ramp (`0x6085`), then `SwitchOnDisabled`.
    #[default]
    QuickStopRamp,
    /// `6`: decelerate on quick-stop ramp (`0x6085`) and stay in `QuickStopActive`.
    QuickStopStay,
}

/// Controlword (`0x6040`) bits.
pub mod cw {
    pub const SWITCH_ON: u16 = 1 << 0;
    pub const ENABLE_VOLTAGE: u16 = 1 << 1;
    pub const QUICK_STOP: u16 = 1 << 2;
    pub const ENABLE_OPERATION: u16 = 1 << 3;
    /// Profile Position: new set-point. Homing: start homing.
    pub const OP_BIT4: u16 = 1 << 4;
    /// Profile Position: change set immediately.
    pub const CHANGE_SET_IMMEDIATELY: u16 = 1 << 5;
    /// Profile Position: 0 = absolute, 1 = relative.
    pub const RELATIVE: u16 = 1 << 6;
    /// Rising edge (`0 -> 1`) resets a fault.
    pub const FAULT_RESET: u16 = 1 << 7;
    pub const HALT: u16 = 1 << 8;

    /// Canonical device-control commands (bits 0..3 and 7).
    pub const DISABLE_VOLTAGE: u16 = 0x0000;
    pub const QUICK_STOP_CMD: u16 = ENABLE_VOLTAGE;
    pub const SHUTDOWN: u16 = ENABLE_VOLTAGE | QUICK_STOP;
    pub const SWITCH_ON_CMD: u16 = SWITCH_ON | ENABLE_VOLTAGE | QUICK_STOP;
    pub const ENABLE_OP_CMD: u16 = SWITCH_ON | ENABLE_VOLTAGE | QUICK_STOP | ENABLE_OPERATION;
}

/// Statusword (`0x6041`) bits and state patterns.
pub mod sw {
    pub const READY_TO_SWITCH_ON: u16 = 1 << 0;
    pub const SWITCHED_ON: u16 = 1 << 1;
    pub const OPERATION_ENABLED: u16 = 1 << 2;
    pub const FAULT: u16 = 1 << 3;
    pub const VOLTAGE_ENABLED: u16 = 1 << 4;
    pub const QUICK_STOP: u16 = 1 << 5;
    pub const SWITCH_ON_DISABLED: u16 = 1 << 6;
    pub const REMOTE: u16 = 1 << 9;
    pub const TARGET_REACHED: u16 = 1 << 10;
    /// PP: set-point acknowledge. HM: homing attained. CSP: drive follows command.
    pub const OP_BIT12: u16 = 1 << 12;
    /// PP/CSP: following error. HM: homing error.
    pub const OP_BIT13: u16 = 1 << 13;

    /// Mask for bits 0..3, 5, 6 (all active states).
    pub const STATE_MASK: u16 = 0x006F;
    /// Mask for bits 0..3, 6 (states where bit 5 is don't-care).
    pub const FAULT_MASK: u16 = 0x004F;

    pub const NOT_READY_BITS: u16 = 0x0000;
    pub const DISABLED_BITS: u16 = 0x0040;
    pub const READY_BITS: u16 = 0x0021;
    pub const SWITCHED_ON_BITS: u16 = 0x0023;
    pub const OP_ENABLED_BITS: u16 = 0x0027;
    pub const QUICK_STOP_BITS: u16 = 0x0007;
    pub const FAULT_REACTION_BITS: u16 = 0x000F;
    pub const FAULT_BITS: u16 = 0x0008;
}

/// Error codes (`0x603F`).
pub mod err {
    pub const NONE: u16 = 0x0000;
    pub const DC_UNDERVOLTAGE: u16 = 0x3220;
    pub const FOLLOWING_ERROR: u16 = 0x8611;
    pub const HOMING_ERROR: u16 = 0x8612;
}

/// Cyclic data sent from the controller (PLC) to the drive (`RxPDO`).
#[derive(Debug, Clone, Copy, Default)]
pub struct RxPdo {
    /// `0x6040` Controlword.
    pub controlword: u16,
    /// `0x6060` Modes of operation.
    pub mode: Mode,
    /// `0x607A` Target position, in mm.
    pub target_position: f64,
}

/// Cyclic data sent from the drive to the controller (`TxPDO`).
#[derive(Debug, Clone, Copy)]
pub struct TxPdo {
    /// `0x6041` Statusword.
    pub statusword: u16,
    /// `0x6061` Modes of operation display.
    pub mode_display: Mode,
    /// `0x6064` Position actual value, in mm (`None` before homing).
    pub position: Option<f64>,
    /// `0x606C` Velocity actual value, in mm/s.
    pub velocity: f64,
    /// `0x6077` Torque actual value, in % of rated torque.
    pub torque: f64,
    /// `0x603F` Error code.
    pub error_code: u16,
}
