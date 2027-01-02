//! A simulated `CiA` 402 servo drive for a vertical axis with a holding brake.

use crate::DT;
use crate::od::{Mode, QuickStopOption, RxPdo, State, TxPdo, cw, err, sw};
use crate::planner::Planner;

/// Brake opening and closing delays, in ms.
const BRAKE_OPENS_IN: u32 = 15;
const BRAKE_CLOSES_IN: u32 = 30;
/// Self-test and precharge durations, in ms.
const SELF_TEST_MS: u32 = 20;
const PRECHARGE_MS: u32 = 10;
const ENABLE_READY_MS: u32 = 60;
/// Motor field build-up time, in ms.
const FIELD_BUILD_MS: f64 = 40.0;
/// Gravity on the vertical axis, in mm/s², and the torque needed to hold the load, in %.
const GRAVITY: f64 = 9810.0;
const HOLDING_TORQUE: f64 = 30.0;
/// Negative mechanical limit used to detect homing failure, in mm.
const NEGATIVE_LIMIT: f64 = -60.0;

/// Configuration and fault injection for [`Drive`].
#[derive(Debug, Clone, Copy)]
pub struct DriveConfig {
    /// Whether DC-bus voltage is present (Statusword bit 4).
    pub dc_voltage: bool,
    /// Quick stop option code (`0x605A`).
    pub quick_stop_option: QuickStopOption,
    /// Delay from torque enable to brake release, in ms.
    pub brake_opens_after: u32,
    /// Delay from brake close command to torque off, in ms.
    pub torque_off_after: u32,
    /// Following error window (`0x6065`), in mm.
    pub following_error_window: f64,
    /// Following error timeout (`0x6066`), in ms.
    pub following_error_timeout: u32,
    /// Home offset (`0x607C`), in mm.
    pub home_offset: f64,
    /// Mechanical position of the negative home switch, in mm.
    pub home_switch_at: f64,
    /// If `true`, the home switch never triggers.
    pub home_switch_broken: bool,
    /// Homing speed during search for switch (`0x6099:01`), in mm/s.
    pub homing_fast_speed: f64,
    /// Homing speed during search for zero (`0x6099:02`), in mm/s.
    pub homing_slow_speed: f64,
    /// Profile velocity (`0x6081`), in mm/s.
    pub profile_velocity: f64,
    /// Profile acceleration (`0x6083`), in mm/s².
    pub profile_accel: f64,
    /// Profile deceleration (`0x6084`), in mm/s².
    pub profile_decel: f64,
    /// Quick stop deceleration (`0x6085`), in mm/s².
    pub quick_stop_decel: f64,
    /// Position loop gain, in 1/s.
    pub gain: f64,
    /// Hard mechanical obstacle at this user position, in mm.
    pub obstacle: Option<f64>,
    /// Extra friction load `(from_mm, to_mm, extra_torque_pct)` over a position range.
    pub bind: Option<(f64, f64, f64)>,
    /// Start already homed at 0.0 mm (convenience for post-homing chapters).
    pub pre_homed: bool,
}

impl Default for DriveConfig {
    fn default() -> Self {
        Self {
            dc_voltage: true,
            quick_stop_option: QuickStopOption::QuickStopRamp,
            brake_opens_after: 40,
            torque_off_after: 40,
            following_error_window: 5.0,
            following_error_timeout: 10,
            home_offset: 10.0,
            home_switch_at: -30.0,
            home_switch_broken: false,
            homing_fast_speed: 80.0,
            homing_slow_speed: 15.0,
            profile_velocity: 400.0,
            profile_accel: 2000.0,
            profile_decel: 2000.0,
            quick_stop_decel: 4000.0,
            gain: 80.0,
            obstacle: None,
            bind: None,
            pre_homed: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HomingPhase {
    Idle,
    SeekSwitch,
    DecelOnSwitch,
    LeaveSwitch,
    Done,
    Error,
}

/// A simulated `CiA` 402 drive with PDS state machine, HM, PP, CSP and holding brake.
///
/// The drive starts in `NotReadyToSwitchOn` and reaches `OperationEnabled` through the
/// standard `CiA` 402 sequence (`0x0006` -> `0x0007` -> `0x000F`):
///
#[cfg_attr(doc, doc = include_str!("../tests/snapshots/ch01_state_machine__power_on.svg"))]
///
/// When a mechanical obstacle blocks the axis, the drive reacts to the following error and
/// requires a rising edge on bit 7 of `0x6040` to leave `Fault`:
///
#[cfg_attr(doc, doc = include_str!("../tests/snapshots/ch03_faults_and_brake__fault_reset.svg"))]
#[derive(Debug)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "statusword bits are independent drive flags"
)]
pub struct Drive {
    config: DriveConfig,
    pub state: State,
    pub mode_display: Mode,
    pub error_code: u16,
    /// Mechanical position before homing offset, in mm.
    mech_position: f64,
    /// Offset subtracted from `mech_position` once homed, so user pos = `mech_position - zero_offset`.
    zero_offset: f64,
    pub homed: bool,
    pub velocity: f64,
    pub torque: f64,
    pub demand_position: f64,
    pub demand_velocity: f64,
    pub following_error: f64,
    pub brake_opens: bool,

    // Mode-specific status bits.
    pub target_reached: bool,
    pub set_point_ack: bool,
    pub homing_attained: bool,
    pub homing_error: bool,
    pub drive_follows: bool,

    // Internal timers and handshake memory.
    in_state: u32,
    torque_on: u32,
    brake_since: u32,
    following_over_ms: u32,
    prev_cw: u16,
    pending_mode: Mode,
    mode_wait: u32,
    homing_phase: HomingPhase,
    planner: Planner,
    buffered_target: Option<f64>,
    csp_prev_target: Option<f64>,
}

impl Drive {
    #[must_use]
    pub fn new(config: DriveConfig) -> Self {
        Self {
            config,
            state: State::NotReadyToSwitchOn,
            mode_display: Mode::None,
            error_code: err::NONE,
            mech_position: 0.0,
            zero_offset: 0.0,
            homed: config.pre_homed,
            velocity: 0.0,
            torque: 0.0,
            demand_position: 0.0,
            demand_velocity: 0.0,
            following_error: 0.0,
            brake_opens: false,
            target_reached: true,
            set_point_ack: false,
            homing_attained: config.pre_homed,
            homing_error: false,
            drive_follows: false,
            in_state: 0,
            torque_on: 0,
            brake_since: BRAKE_CLOSES_IN,
            following_over_ms: 0,
            prev_cw: 0,
            pending_mode: Mode::None,
            mode_wait: 0,
            homing_phase: if config.pre_homed {
                HomingPhase::Done
            } else {
                HomingPhase::Idle
            },
            planner: Planner::new(
                0.0,
                config.profile_velocity,
                config.profile_accel,
                config.profile_decel,
            ),
            buffered_target: None,
            csp_prev_target: None,
        }
    }

    /// Continuous rated torque envelope from the motor datasheet, in % at `velocity` (mm/s).
    #[must_use]
    pub fn peak_torque_limit(velocity: f64) -> f64 {
        (140.0 - 0.12 * velocity.abs()).max(60.0)
    }

    /// Position in user coordinates, or `None` before homing completes.
    #[must_use]
    pub fn position(&self) -> Option<f64> {
        self.homed.then_some(self.mech_position - self.zero_offset)
    }

    /// Internal position in current coordinate frame (mechanical before homing, user after).
    #[must_use]
    pub fn raw_position(&self) -> f64 {
        self.mech_position - self.zero_offset
    }

    /// Whether the negative home switch is active.
    #[must_use]
    pub fn home_switch(&self) -> bool {
        !self.config.home_switch_broken && self.mech_position <= self.config.home_switch_at
    }

    /// Statusword (`0x6041`) built from PDS state, voltage, and active mode bits.
    #[must_use]
    pub fn statusword(&self) -> u16 {
        let base = match self.state {
            State::NotReadyToSwitchOn => sw::NOT_READY_BITS,
            State::SwitchOnDisabled => sw::DISABLED_BITS,
            State::ReadyToSwitchOn => sw::READY_BITS,
            State::SwitchedOn => sw::SWITCHED_ON_BITS,
            State::OperationEnabled => sw::OP_ENABLED_BITS,
            State::QuickStopActive => sw::QUICK_STOP_BITS,
            State::FaultReactionActive => sw::FAULT_REACTION_BITS,
            State::Fault => sw::FAULT_BITS,
        };
        let mut word = base | sw::REMOTE;
        if self.config.dc_voltage {
            word |= sw::VOLTAGE_ENABLED;
        }
        if self.state == State::OperationEnabled {
            if self.target_reached {
                word |= sw::TARGET_REACHED;
            }
            match self.mode_display {
                Mode::ProfilePosition => {
                    if self.set_point_ack {
                        word |= sw::OP_BIT12;
                    }
                    if self.following_error.abs() > self.config.following_error_window {
                        word |= sw::OP_BIT13;
                    }
                }
                Mode::Homing => {
                    if self.homing_attained {
                        word |= sw::OP_BIT12;
                    }
                    if self.homing_error {
                        word |= sw::OP_BIT13;
                    }
                }
                Mode::CyclicSynchronousPosition => {
                    if self.drive_follows {
                        word |= sw::OP_BIT12;
                    }
                    if self.following_error.abs() > self.config.following_error_window {
                        word |= sw::OP_BIT13;
                    }
                }
                Mode::None => {}
            }
        }
        word
    }

    /// Builds the `TxPDO` snapshot of the drive's current outputs.
    #[must_use]
    pub fn tx_pdo(&self) -> TxPdo {
        TxPdo {
            statusword: self.statusword(),
            mode_display: self.mode_display,
            position: self.position(),
            velocity: self.velocity,
            torque: self.torque,
            error_code: self.error_code,
        }
    }

    fn brake_is_open(&self) -> bool {
        if self.brake_opens {
            self.brake_since >= BRAKE_OPENS_IN
        } else {
            self.brake_since < BRAKE_CLOSES_IN
        }
    }

    /// Advances the drive by one 1 ms cycle with `rx` from the controller.
    pub fn cycle(&mut self, rx: RxPdo) {
        self.in_state += 1;
        self.brake_since += 1;

        let cw = rx.controlword;
        let prev_cw = self.prev_cw;
        self.prev_cw = cw;

        self.update_following_error();
        let next = self.next_state(cw, prev_cw);
        if next != self.state {
            self.on_state_change(self.state, next);
            self.state = next;
            self.in_state = 0;
        }

        self.update_mode(rx.mode);
        self.update_brake_and_torque(cw);
        self.update_demand(rx, prev_cw);
        self.update_motion();
    }

    fn update_following_error(&mut self) {
        if self.state == State::OperationEnabled && self.brake_is_open() {
            self.following_error = self.demand_position - self.raw_position();
            if self.following_error.abs() > self.config.following_error_window {
                self.following_over_ms += 1;
            } else {
                self.following_over_ms = 0;
            }
        } else {
            self.following_error = 0.0;
            self.following_over_ms = 0;
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one match covers all 8 CiA 402 PDS states"
    )]
    fn next_state(&mut self, cw: u16, prev_cw: u16) -> State {
        let is_disable_voltage = (cw & 0x0082) == 0x0000;
        let is_quick_stop = (cw & 0x0086) == 0x0002;
        let is_shutdown = (cw & 0x0087) == 0x0006;
        let is_switch_on = (cw & 0x008F) == 0x0007;
        let is_enable_op = (cw & 0x008F) == 0x000F;
        let fault_reset_edge = (prev_cw & cw::FAULT_RESET) == 0 && (cw & cw::FAULT_RESET) != 0;

        // Fault detection in active states (T13).
        if matches!(
            self.state,
            State::SwitchedOn | State::OperationEnabled | State::QuickStopActive
        ) {
            if !self.config.dc_voltage {
                self.error_code = err::DC_UNDERVOLTAGE;
                return State::FaultReactionActive;
            }
            if self.following_over_ms >= self.config.following_error_timeout {
                self.error_code = err::FOLLOWING_ERROR;
                return State::FaultReactionActive;
            }
        }

        match self.state {
            State::NotReadyToSwitchOn if self.in_state >= SELF_TEST_MS => State::SwitchOnDisabled,
            State::SwitchOnDisabled if is_shutdown => State::ReadyToSwitchOn,
            State::ReadyToSwitchOn => {
                if is_disable_voltage || is_quick_stop {
                    State::SwitchOnDisabled
                } else if (is_switch_on || is_enable_op)
                    && self.in_state >= PRECHARGE_MS
                    && self.config.dc_voltage
                {
                    State::SwitchedOn
                } else {
                    State::ReadyToSwitchOn
                }
            }
            State::SwitchedOn => {
                if is_disable_voltage || is_quick_stop {
                    State::SwitchOnDisabled
                } else if is_shutdown {
                    State::ReadyToSwitchOn
                } else if is_enable_op && self.torque_on >= ENABLE_READY_MS {
                    State::OperationEnabled
                } else {
                    State::SwitchedOn
                }
            }
            State::OperationEnabled => {
                if is_disable_voltage {
                    State::SwitchOnDisabled
                } else if is_quick_stop {
                    State::QuickStopActive
                } else if is_shutdown {
                    State::ReadyToSwitchOn
                } else if is_switch_on {
                    State::SwitchedOn
                } else {
                    State::OperationEnabled
                }
            }
            State::QuickStopActive => {
                if is_disable_voltage {
                    State::SwitchOnDisabled
                } else if self.velocity.abs() < 0.5 {
                    match self.config.quick_stop_option {
                        QuickStopOption::QuickStopStay => {
                            if is_enable_op {
                                State::OperationEnabled
                            } else {
                                State::QuickStopActive
                            }
                        }
                        QuickStopOption::Disable
                        | QuickStopOption::SlowDownRamp
                        | QuickStopOption::QuickStopRamp => {
                            if self.torque_on == 0 {
                                State::SwitchOnDisabled
                            } else {
                                State::QuickStopActive
                            }
                        }
                    }
                } else {
                    State::QuickStopActive
                }
            }
            State::FaultReactionActive => {
                if self.velocity.abs() < 0.5 && self.torque_on == 0 {
                    State::Fault
                } else {
                    State::FaultReactionActive
                }
            }
            State::Fault => {
                if fault_reset_edge && self.config.dc_voltage {
                    self.error_code = err::NONE;
                    self.following_over_ms = 0;
                    State::SwitchOnDisabled
                } else {
                    State::Fault
                }
            }
            other => other,
        }
    }

    fn on_state_change(&mut self, from: State, to: State) {
        if to == State::OperationEnabled && from != State::QuickStopActive {
            let pos = self.raw_position();
            self.demand_position = pos;
            self.demand_velocity = 0.0;
            self.planner.position = pos;
            self.planner.velocity = 0.0;
            self.planner.target = pos;
            self.buffered_target = None;
            self.csp_prev_target = None;
            self.target_reached = true;
            self.set_point_ack = false;
        }
        if to == State::OperationEnabled && from == State::QuickStopActive {
            // Resume cleanly from current stopped position.
            let pos = self.raw_position();
            self.demand_position = pos;
            self.demand_velocity = 0.0;
            self.planner.position = pos;
            self.planner.velocity = 0.0;
            self.planner.target = pos;
            self.target_reached = true;
        }
        if matches!(
            to,
            State::SwitchOnDisabled | State::ReadyToSwitchOn | State::Fault
        ) {
            self.drive_follows = false;
            self.set_point_ack = false;
            self.buffered_target = None;
            self.csp_prev_target = None;
        }
    }

    fn update_mode(&mut self, requested: Mode) {
        if requested == self.mode_display {
            self.pending_mode = requested;
            self.mode_wait = 0;
            return;
        }
        if requested != self.pending_mode {
            self.pending_mode = requested;
            self.mode_wait = 0;
        }
        // Only switch mode once the axis is standing still.
        let can_switch = self.velocity.abs() < 1.0 && self.state != State::FaultReactionActive;
        if can_switch {
            self.mode_wait += 1;
            let delay = if self.mode_display == Mode::None {
                2
            } else {
                5
            };
            if self.mode_wait >= delay {
                self.mode_display = requested;
                self.mode_wait = 0;
                let pos = self.raw_position();
                self.demand_position = pos;
                self.demand_velocity = 0.0;
                self.planner.position = pos;
                self.planner.velocity = 0.0;
                self.planner.target = pos;
                self.buffered_target = None;
                self.csp_prev_target = None;
                self.set_point_ack = false;
                self.drive_follows = false;
                if requested == Mode::Homing {
                    self.homing_phase = HomingPhase::Idle;
                    self.homing_error = false;
                }
            }
        }
    }

    fn update_brake_and_torque(&mut self, cw: u16) {
        let is_enable_op = (cw & 0x008F) == 0x000F;
        let coasting = self.state == State::QuickStopActive
            && self.config.quick_stop_option == QuickStopOption::Disable;
        let stopping = matches!(
            self.state,
            State::QuickStopActive | State::FaultReactionActive
        ) && !coasting;
        let stay_active = self.state == State::QuickStopActive
            && self.config.quick_stop_option == QuickStopOption::QuickStopStay;

        let want_power = match self.state {
            State::SwitchedOn => is_enable_op,
            State::OperationEnabled => true,
            State::QuickStopActive if stay_active => true,
            _ if stopping => self.velocity.abs() >= 0.5,
            _ => false,
        };

        if want_power {
            self.torque_on += 1;
        }
        let opens = want_power && self.torque_on > self.config.brake_opens_after;
        if opens != self.brake_opens {
            self.brake_opens = opens;
            self.brake_since = 0;
        }
        if coasting || (!want_power && self.brake_since >= self.config.torque_off_after) {
            self.torque_on = 0;
        }
    }

    fn update_demand(&mut self, rx: RxPdo, prev_cw: u16) {
        match self.state {
            State::QuickStopActive => {
                self.drive_follows = false;
                let decel = match self.config.quick_stop_option {
                    QuickStopOption::Disable => {
                        self.demand_position = self.raw_position();
                        self.demand_velocity = self.velocity;
                        return;
                    }
                    QuickStopOption::SlowDownRamp => self.config.profile_decel,
                    QuickStopOption::QuickStopRamp | QuickStopOption::QuickStopStay => {
                        self.config.quick_stop_decel
                    }
                };
                self.planner.brake(decel);
                self.demand_position = self.planner.position;
                self.demand_velocity = self.planner.velocity;
                return;
            }
            State::FaultReactionActive => {
                self.drive_follows = false;
                self.planner.brake(self.config.quick_stop_decel);
                self.demand_position = self.planner.position;
                self.demand_velocity = self.planner.velocity;
                return;
            }
            State::OperationEnabled => {}
            _ => {
                let pos = self.raw_position();
                self.demand_position = pos;
                self.demand_velocity = 0.0;
                self.planner.position = pos;
                self.planner.velocity = 0.0;
                self.planner.target = pos;
                return;
            }
        }

        // In OperationEnabled, handle the active mode.
        match self.mode_display {
            Mode::None => {
                self.demand_velocity = 0.0;
            }
            Mode::Homing => self.step_homing(rx.controlword, prev_cw),
            Mode::ProfilePosition => self.step_profile_position(rx, prev_cw),
            Mode::CyclicSynchronousPosition => self.step_csp(rx),
        }
    }

    fn step_homing(&mut self, cw: u16, prev_cw: u16) {
        let start_edge = (prev_cw & cw::OP_BIT4) == 0 && (cw & cw::OP_BIT4) != 0;
        let halt = (cw & cw::HALT) != 0;
        if start_edge && matches!(self.homing_phase, HomingPhase::Idle | HomingPhase::Done) {
            self.homing_phase = HomingPhase::SeekSwitch;
            self.homing_attained = false;
            self.homing_error = false;
            self.target_reached = false;
            self.homed = false;
            self.zero_offset = 0.0;
            self.demand_position = self.mech_position;
            self.planner.position = self.mech_position;
            self.planner.velocity = 0.0;
        }
        if halt {
            self.planner.brake(self.config.profile_decel);
            self.demand_position = self.planner.position;
            self.demand_velocity = self.planner.velocity;
            return;
        }
        match self.homing_phase {
            HomingPhase::Idle | HomingPhase::Done | HomingPhase::Error => {
                self.demand_velocity = 0.0;
            }
            HomingPhase::SeekSwitch => {
                if self.home_switch() {
                    self.homing_phase = HomingPhase::DecelOnSwitch;
                } else if self.mech_position <= NEGATIVE_LIMIT {
                    self.homing_phase = HomingPhase::Error;
                    self.homing_error = true;
                    self.error_code = err::HOMING_ERROR;
                    self.planner.velocity = 0.0;
                    self.demand_velocity = 0.0;
                    return;
                }
                let dv = self.config.profile_accel * DT;
                let wanted = -self.config.homing_fast_speed;
                self.planner.velocity += (wanted - self.planner.velocity).clamp(-dv, dv);
                self.planner.position += self.planner.velocity * DT;
                self.demand_position = self.planner.position;
                self.demand_velocity = self.planner.velocity;
            }
            HomingPhase::DecelOnSwitch => {
                if self.planner.brake(self.config.profile_decel) {
                    self.homing_phase = HomingPhase::LeaveSwitch;
                }
                self.demand_position = self.planner.position;
                self.demand_velocity = self.planner.velocity;
            }
            HomingPhase::LeaveSwitch => {
                if !self.home_switch() {
                    // Method 17: zero is the falling edge of the negative switch, shifted by 0x607C.
                    self.zero_offset = self.mech_position - self.config.home_offset;
                    let pos = self.config.home_offset;
                    self.homed = true;
                    self.homing_attained = true;
                    self.target_reached = true;
                    self.homing_phase = HomingPhase::Done;
                    self.demand_position = pos;
                    self.demand_velocity = 0.0;
                    self.planner.position = pos;
                    self.planner.velocity = 0.0;
                    self.planner.target = pos;
                    return;
                }
                let dv = self.config.profile_accel * DT;
                let wanted = self.config.homing_slow_speed;
                self.planner.velocity += (wanted - self.planner.velocity).clamp(-dv, dv);
                self.planner.position += self.planner.velocity * DT;
                self.demand_position = self.planner.position;
                self.demand_velocity = self.planner.velocity;
            }
        }
    }

    fn step_profile_position(&mut self, rx: RxPdo, prev_cw: u16) {
        let new_sp = (rx.controlword & cw::OP_BIT4) != 0;
        let prev_new_sp = (prev_cw & cw::OP_BIT4) != 0;
        let change_immediately = (rx.controlword & cw::CHANGE_SET_IMMEDIATELY) != 0;
        let relative = (rx.controlword & cw::RELATIVE) != 0;
        let halt = (rx.controlword & cw::HALT) != 0;

        // Clear set-point acknowledge once the controller drops bit 4.
        if !new_sp {
            self.set_point_ack = false;
        }

        // Accept a new target only on the rising edge of bit 4.
        if new_sp && !prev_new_sp && !self.set_point_ack {
            let target = if relative {
                self.planner.target + rx.target_position
            } else {
                rx.target_position
            };
            if change_immediately || self.target_reached {
                self.planner.target = target;
                self.buffered_target = None;
                self.target_reached = false;
                self.set_point_ack = true;
            } else if self.buffered_target.is_none() {
                self.buffered_target = Some(target);
                self.set_point_ack = true;
            }
        }

        // If the pending mode is different, do not start new moves.
        if halt {
            let stopped = self.planner.brake(self.config.profile_decel);
            self.target_reached = stopped;
            self.demand_position = self.planner.position;
            self.demand_velocity = self.planner.velocity;
            return;
        }

        let arrived = self.planner.step();
        if arrived {
            if let Some(next) = self.buffered_target.take() {
                self.planner.target = next;
                self.target_reached = false;
            } else {
                let err = (self.planner.target - self.raw_position()).abs();
                self.target_reached =
                    err < 0.25 && (self.target_reached || self.velocity.abs() < 2.0);
            }
        }
        self.demand_position = self.planner.position;
        self.demand_velocity = self.planner.velocity;
    }

    fn step_csp(&mut self, rx: RxPdo) {
        self.drive_follows = true;
        let prev = self.csp_prev_target.unwrap_or(self.raw_position());
        self.demand_velocity = (rx.target_position - prev) / DT;
        self.demand_position = rx.target_position;
        self.csp_prev_target = Some(rx.target_position);
        self.planner.position = self.demand_position;
        self.planner.velocity = self.demand_velocity;
        self.target_reached =
            (self.demand_position - self.raw_position()).abs() < 0.25 && self.velocity.abs() < 2.0;
    }

    fn update_motion(&mut self) {
        let coasting = self.state == State::QuickStopActive
            && self.config.quick_stop_option == QuickStopOption::Disable;
        self.torque = 0.0;
        if self.torque_on > 0 && !coasting {
            let pos_err = self.demand_position - self.raw_position();
            let wanted_v = 0.95 * self.demand_velocity + self.config.gain * pos_err;
            let accel = (wanted_v - self.velocity) / 0.004;
            let field = (f64::from(self.torque_on) / FIELD_BUILD_MS).min(1.0);
            let bind_load = self.bind_torque();
            let needed = HOLDING_TORQUE * (1.0 + accel / GRAVITY) + bind_load;
            self.torque = field * needed.clamp(-200.0, 200.0);
        }

        if !self.brake_is_open() {
            self.velocity = 0.0;
            self.torque = self.torque.min(HOLDING_TORQUE);
            return;
        }

        let net_torque = self.torque - self.bind_torque();
        self.velocity += (net_torque / HOLDING_TORQUE - 1.0) * GRAVITY * DT;
        // Clamp downward speed during free-fall coasting so curves stay readable.
        if coasting {
            self.velocity = self.velocity.max(-600.0);
        }
        self.mech_position += self.velocity * DT;

        if let Some(limit) = self.config.obstacle {
            let user_pos = self.raw_position();
            if user_pos > limit {
                self.mech_position = limit + self.zero_offset;
                self.velocity = 0.0;
            }
        }
    }

    fn bind_torque(&self) -> f64 {
        let Some((from, to, extra)) = self.config.bind else {
            return 0.0;
        };
        let pos = self.raw_position();
        if (from..=to).contains(&pos) && self.velocity.abs() > 1.0 {
            extra * self.velocity.signum()
        } else {
            0.0
        }
    }
}
