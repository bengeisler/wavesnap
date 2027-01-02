//! A pusher that follows a cam: its position depends on the angle of the machine.

use std::collections::VecDeque;

/// Where the pusher should be at this angle of the master, in mm: out from 60° to 180°, back from 220° to 340°.
#[must_use]
pub fn cam(master: f64) -> f64 {
    let smooth = |x: f64| {
        let x = x.clamp(0.0, 1.0);
        x * x * x * (10.0 - 15.0 * x + 6.0 * x * x)
    };
    100.0 * (smooth((master - 60.0) / 120.0) - smooth((master - 220.0) / 120.0))
}

/// The machine with its pusher.
#[derive(Debug, Clone)]
pub struct Machine {
    /// In ° per ms.
    speed: f64,
    /// The setpoints that are on their way to the drive.
    setpoints: VecDeque<f64>,
    /// The angle of the machine, in °.
    pub master: f64,
    /// Where the pusher is, in mm.
    pub slave: f64,
}

impl Machine {
    /// `delay` is how long a setpoint takes to the pusher, in ms.
    #[must_use]
    pub fn new(rpm: f64, delay: usize) -> Self {
        Self {
            speed: rpm * 360.0 / 60_000.0,
            setpoints: vec![0.0; delay].into(),
            master: 0.0,
            slave: 0.0,
        }
    }

    /// Goes on by 1 ms.
    pub fn cycle(&mut self) {
        self.master += self.speed;
        self.setpoints.push_back(cam(self.master));
        self.slave = self.setpoints.pop_front().unwrap_or_default();
    }
}
