use crate::{Buttons, DT, Drive, ENABLE_OPERATION, SHUT_DOWN, SWITCH_ON, Setup, State};

/// What the controller is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    SwitchOn,
    FindSwitch,
    LeaveSwitch,
    Move,
    InPosition,
    Stopped,
}

const TARGET: f64 = 200.0;
/// In mm/s and mm/s².
const MAX_SPEED: f64 = 400.0;
const ACCELERATION: f64 = 2000.0;
const SLOW: f64 = 10.0;

/// Switches the drive on, finds the zero position and moves the axis:
///
#[cfg_attr(doc, doc = include_str!("../tests/snapshots/axis__sequence.svg"))]
#[derive(Debug)]
pub struct Controller {
    setup: Setup,
    pub step: Step,
    /// The controlword of `CiA` 402.
    pub control: u16,
    /// Where the axis should be, and its speed.
    pub setpoint: f64,
    pub speed: f64,
}

impl Controller {
    pub(crate) fn new(setup: Setup) -> Self {
        Self {
            setup,
            step: Step::SwitchOn,
            control: 0,
            setpoint: 0.0,
            speed: 0.0,
        }
    }

    pub(crate) fn cycle(&mut self, drive: &mut Drive, buttons: Buttons) {
        if buttons.stop || matches!(drive.state, State::FaultReactionActive | State::Fault) {
            self.step = Step::Stopped;
        }
        self.control = match (self.step, drive.state) {
            (Step::Stopped, _) | (_, State::SwitchOnDisabled) => SHUT_DOWN,
            (_, State::NotReadyToSwitchOn) => 0,
            (_, State::ReadyToSwitchOn) => SWITCH_ON,
            _ => ENABLE_OPERATION,
        };
        let is_still = self.speed == 0.0;
        let speed = match self.step {
            Step::SwitchOn => {
                if drive.state == State::OperationEnabled {
                    self.step = Step::FindSwitch;
                }
                0.0
            }
            Step::FindSwitch if !drive.switch() => -self.setup.homing_speed,
            Step::FindSwitch => {
                if is_still {
                    self.step = Step::LeaveSwitch;
                }
                0.0
            }
            Step::LeaveSwitch => {
                if !drive.switch() {
                    drive.home();
                    self.setpoint = 0.0;
                    self.step = Step::Move;
                }
                SLOW
            }
            Step::Move => {
                let rest = TARGET - self.setpoint;
                if rest < 0.001 {
                    (self.setpoint, self.speed) = (TARGET, 0.0);
                    self.step = Step::InPosition;
                    return;
                }
                // So fast that it can still stop in time.
                let change = ACCELERATION * DT;
                let cycles = (0.25 + 2.0 * rest / (change * DT)).sqrt() - 0.5;
                (change * cycles).min(MAX_SPEED)
            }
            Step::InPosition => 0.0,
            Step::Stopped => {
                self.speed = 0.0;
                self.setpoint = drive.position;
                return;
            }
        };
        let change = ACCELERATION * DT;
        self.speed += (speed - self.speed).clamp(-change, change);
        self.setpoint += self.speed * DT;
    }
}
