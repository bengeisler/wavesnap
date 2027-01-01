//! The simulation of a motor with its speed controller. The test compares it with a measurement.

use serde::Deserialize;

/// What the drive and the simulation know at one moment. The names are those of the columns in the measurement.
#[derive(Debug, Clone, Deserialize)]
pub struct Row {
    /// In seconds.
    pub time: f64,
    pub state: String,
    /// In rpm.
    pub setpoint: f64,
    /// In rpm.
    pub speed: f64,
    /// In Nm.
    pub torque: f64,
}

/// What the simulation knows about the motor.
#[derive(Debug, Clone, Copy)]
pub struct Motor {
    /// In Nm, as soon as the motor turns.
    pub friction: f64,
}

impl Default for Motor {
    fn default() -> Self {
        Self { friction: 0.85 }
    }
}

/// The motor goes to 1500 rpm within 100 ms. After 400 ms, it gets a load of 2 Nm.
#[must_use]
pub fn simulate(motor: Motor) -> Vec<Row> {
    /// A cycle of the simulation, and how long the motor stands still before, in ms.
    const CYCLE: f64 = 0.1;
    const START: f64 = 60.0;
    let (mut speed, mut integral, mut torque) = (0.0_f64, 0.0, 0.0);
    let mut rows = Vec::new();
    for cycle in 0..7400_u32 {
        let time = f64::from(cycle) * CYCLE;
        let setpoint = 1500.0 * ((time - START) / 100.0).clamp(0.0, 1.0);
        let state = match setpoint {
            0.0 => "Standstill",
            1500.0 => "AtSpeed",
            _ => "Accelerating",
        };
        let error = setpoint - speed;
        integral += error * CYCLE / 60.0;
        let wanted = (0.02 * (error + integral)).clamp(-8.0, 8.0);
        torque += (wanted - torque) * CYCLE / 2.0;
        let load = if time - START > 400.0 { 2.0 } else { 0.0 };
        let friction = motor.friction * (speed / 30.0).tanh();
        speed += (torque - load - friction) * CYCLE * 4.775;
        rows.push(Row {
            time: time / 1000.0,
            state: state.to_owned(),
            setpoint,
            speed,
            torque,
        });
    }
    rows
}
