use crate::{Controller, DT, ENABLE_OPERATION, SHUT_DOWN, SWITCH_ON, Setup};

/// The states of a drive as in `CiA` 402.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    NotReadyToSwitchOn,
    SwitchOnDisabled,
    ReadyToSwitchOn,
    SwitchedOn,
    OperationEnabled,
    FaultReactionActive,
    Fault,
}

/// Following error, as in `CiA` 402.
const FOLLOWING_ERROR: u16 = 0x8611;
const MAX_FOLLOWING_ERROR: f64 = 5.0;
/// How long the brake takes to open and to close, in ms.
const OPENS_IN: u32 = 15;
const CLOSES_IN: u32 = 30;
/// From switching on the torque until the drive follows setpoints, in ms.
const READY_IN: u32 = 60;
/// How long the motor takes to build up its field, in ms.
const FIELD_IN: f64 = 40.0;
/// What the load needs, in mm/s² and in % of the rated torque.
const GRAVITY: f64 = 9810.0;
const HOLDING_TORQUE: f64 = 30.0;

/// A drive with its motor, the load and the holding brake. This is how it switches on:
///
#[cfg_attr(doc, doc = include_str!("../tests/snapshots/axis__power_on.svg"))]
#[derive(Debug)]
pub struct Drive {
    setup: Setup,
    pub state: State,
    pub error: u16,
    /// From the encoder. Zero is where the axis was when the drive was switched on, until it is homed.
    pub position: f64,
    pub speed: f64,
    /// How far the axis is behind its setpoint.
    pub following_error: f64,
    /// In % of the rated torque.
    pub torque: f64,
    /// Whether the brake is told to open.
    pub brake_opens: bool,
    /// Position of the reference switch.
    switch_at: f64,
    /// Cycles since the state, the torque and the brake have changed.
    in_state: u32,
    torque_on: u32,
    brake_since: u32,
}

impl Drive {
    pub(crate) fn new(setup: Setup) -> Self {
        Self {
            setup,
            state: State::NotReadyToSwitchOn,
            error: 0,
            position: 0.0,
            speed: 0.0,
            following_error: 0.0,
            torque: 0.0,
            brake_opens: false,
            switch_at: -40.0,
            in_state: 0,
            torque_on: 0,
            brake_since: CLOSES_IN,
        }
    }

    /// The statusword of `CiA` 402.
    #[must_use]
    pub fn status(&self) -> u16 {
        match self.state {
            State::NotReadyToSwitchOn => 0x0200,
            State::SwitchOnDisabled => 0x0250,
            State::ReadyToSwitchOn => 0x0231,
            State::SwitchedOn => 0x0233,
            State::OperationEnabled => 0x0237,
            State::FaultReactionActive => 0x021F,
            State::Fault => 0x0218,
        }
    }

    /// Whether the axis is at the reference switch or below it.
    #[must_use]
    pub fn switch(&self) -> bool {
        self.position <= self.switch_at
    }

    /// Makes the present position zero.
    pub(crate) fn home(&mut self) {
        self.switch_at -= self.position;
        self.position = 0.0;
    }

    fn brake_is_open(&self) -> bool {
        if self.brake_opens {
            self.brake_since >= OPENS_IN
        } else {
            self.brake_since < CLOSES_IN
        }
    }

    pub(crate) fn cycle(&mut self, controller: &Controller) {
        self.in_state += 1;
        self.brake_since += 1;
        self.following_error = controller.setpoint - self.position;
        let next = self.next_state(controller);
        if next != self.state {
            (self.state, self.in_state) = (next, 0);
        }
        // The motor holds the load before the brake opens, and until it is closed again.
        let enable = matches!(self.state, State::SwitchedOn | State::OperationEnabled)
            && controller.control == ENABLE_OPERATION;
        if enable {
            self.torque_on += 1;
        }
        let opens = enable && self.torque_on > self.setup.brake_opens_after;
        if opens != self.brake_opens {
            (self.brake_opens, self.brake_since) = (opens, 0);
        }
        if !enable && self.brake_since >= self.setup.torque_off_after {
            self.torque_on = 0;
        }
        self.motion(controller);
    }

    fn next_state(&mut self, controller: &Controller) -> State {
        let is_too_far = self.following_error.abs() > MAX_FOLLOWING_ERROR;
        match (self.state, controller.control) {
            (State::NotReadyToSwitchOn, _) if self.in_state >= 25 => State::SwitchOnDisabled,
            (State::SwitchOnDisabled | State::SwitchedOn | State::OperationEnabled, SHUT_DOWN) => {
                State::ReadyToSwitchOn
            }
            (State::ReadyToSwitchOn, SWITCH_ON)
                if self.in_state >= 10 && !self.setup.no_voltage =>
            {
                State::SwitchedOn
            }
            (State::SwitchedOn, ENABLE_OPERATION) if self.torque_on >= READY_IN => {
                State::OperationEnabled
            }
            (State::OperationEnabled, ENABLE_OPERATION) if is_too_far => {
                self.error = FOLLOWING_ERROR;
                State::FaultReactionActive
            }
            (State::FaultReactionActive, _) if self.torque_on == 0 => State::Fault,
            (state, _) => state,
        }
    }

    fn motion(&mut self, controller: &Controller) {
        self.torque = 0.0;
        if self.torque_on > 0 {
            let wanted = 0.9 * controller.speed + self.setup.gain * self.following_error;
            let acceleration = (wanted - self.speed) / 0.004;
            let field = (f64::from(self.torque_on) / FIELD_IN).min(1.0);
            let needed = HOLDING_TORQUE * (1.0 + acceleration / GRAVITY);
            self.torque = field * needed.clamp(-200.0, 200.0);
        }
        if !self.brake_is_open() {
            self.speed = 0.0;
            // The brake holds the load, the motor does as much as without a movement.
            self.torque = self.torque.min(HOLDING_TORQUE);
            return;
        }
        self.speed += (self.torque / HOLDING_TORQUE - 1.0) * GRAVITY * DT;
        self.position += self.speed * DT;
        if let Some(obstacle) = self.setup.obstacle.filter(|at| self.position > *at) {
            (self.position, self.speed) = (obstacle, 0.0);
        }
    }
}
