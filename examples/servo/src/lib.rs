//! A vertical servo axis, simulated in cycles of 1 ms: a controller, and a drive with motor, load and holding
//! brake. Lengths are in mm.

mod controller;
mod drive;

pub use controller::{Controller, Step};
pub use drive::{Drive, State};

/// Seconds per cycle.
const DT: f64 = 0.001;

/// Values of the controlword of `CiA` 402.
const SHUT_DOWN: u16 = 0x06;
const SWITCH_ON: u16 = 0x07;
const ENABLE_OPERATION: u16 = 0x0F;

/// What can be set, and what can go wrong.
#[derive(Debug, Clone, Copy)]
pub struct Setup {
    /// Of the position controller, in 1/s.
    pub gain: f64,
    /// Speed towards the reference switch, in mm/s.
    pub homing_speed: f64,
    /// From switching on the torque to opening the brake, in ms.
    pub brake_opens_after: u32,
    /// From closing the brake to switching off the torque, in ms. The brake needs 30 ms.
    pub torque_off_after: u32,
    /// The drive doesn't switch on, as its DC link has no voltage.
    pub no_voltage: bool,
    /// The axis can't move beyond this position.
    pub obstacle: Option<f64>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            gain: 60.0,
            homing_speed: 80.0,
            brake_opens_after: 40,
            torque_off_after: 40,
            no_voltage: false,
            obstacle: None,
        }
    }
}

/// What the operator does.
#[derive(Debug, Clone, Copy, Default)]
pub struct Buttons {
    pub stop: bool,
}

/// The controller and the drive.
#[derive(Debug)]
pub struct Axis {
    pub controller: Controller,
    pub drive: Drive,
}

impl Axis {
    #[must_use]
    pub fn new(setup: Setup) -> Self {
        Self {
            controller: Controller::new(setup),
            drive: Drive::new(setup),
        }
    }

    /// The drive works with what the controller has sent in the cycle before.
    pub fn cycle(&mut self, buttons: Buttons) {
        self.drive.cycle(&self.controller);
        self.controller.cycle(&mut self.drive, buttons);
    }
}
