//! The speed control of an axis with a toothed belt: a controller with a notch filter, and a simulation of the axis.

use std::f64::consts::PI;
use std::time::Duration;

/// A PI controller for the speed of the motor, with a notch filter behind it.
#[derive(Debug, Clone)]
pub struct Controller {
    notch: Notch,
    /// Time between two calls.
    cycle: Duration,
    integral: f64,
}

impl Controller {
    /// In Nm per rad/s.
    const GAIN: f64 = 0.35;
    /// In s.
    const INTEGRAL_TIME: f64 = 0.08;

    #[must_use]
    pub fn new(cycle: Duration, notch: Notch) -> Self {
        Self {
            notch,
            cycle,
            integral: 0.0,
        }
    }

    /// Calculates the torque in Nm. `error` is the setpoint minus the speed, in rad/s.
    pub fn call(&mut self, error: f64) -> f64 {
        self.integral += error * self.cycle.as_secs_f64() / Self::INTEGRAL_TIME;
        self.notch.call(Self::GAIN * (error + self.integral))
    }
}

/// A filter that weakens one frequency, and leaves the others mostly as they are.
#[derive(Debug, Clone)]
pub struct Notch {
    /// Factors for the last inputs and outputs.
    b: [f64; 3],
    a: [f64; 2],
    inputs: [f64; 2],
    outputs: [f64; 2],
}

impl Notch {
    /// What is left of the frequency.
    const DEPTH: f64 = 0.1;

    /// Weakens `frequency`, in Hz. `cycle` is the time between two calls.
    #[must_use]
    pub fn new(frequency: f64, cycle: Duration) -> Self {
        let w = (PI * frequency * cycle.as_secs_f64()).tan();
        let scale = 1.0 + w + w * w;
        let middle = 2.0 * (w * w - 1.0) / scale;
        Self {
            b: [
                (1.0 + Self::DEPTH * w + w * w) / scale,
                middle,
                (1.0 - Self::DEPTH * w + w * w) / scale,
            ],
            a: [middle, (1.0 - w + w * w) / scale],
            inputs: [0.0; 2],
            outputs: [0.0; 2],
        }
    }

    fn call(&mut self, input: f64) -> f64 {
        let output = self.b[0] * input + self.b[1] * self.inputs[0] + self.b[2] * self.inputs[1]
            - self.a[0] * self.outputs[0]
            - self.a[1] * self.outputs[1];
        self.inputs = [input, self.inputs[0]];
        self.outputs = [output, self.outputs[0]];
        output
    }
}

/// A motor moves a load with a belt. The belt is like a spring, so motor and load can oscillate against each other, with
/// 80 Hz.
#[derive(Debug, Clone, Default)]
pub struct Axis {
    /// Of the motor, in rad/s.
    pub speed: f64,
    load_speed: f64,
    /// How far the belt is stretched, in rad.
    stretch: f64,
    /// What the drive has received, and what the motor already has, in Nm.
    wanted: f64,
    torque: f64,
}

impl Axis {
    /// Goes on by one cycle. The drive only gets `torque` at its end.
    pub fn run(&mut self, torque: f64, cycle: Duration) {
        const STEP: Duration = Duration::from_micros(50);
        // In kg m².
        const MOTOR: f64 = 0.002;
        const LOAD: f64 = 0.004;
        // Of the belt, in Nm per rad and per rad/s.
        const STIFFNESS: f64 = 337.0;
        const DAMPING: f64 = 0.06;
        // In Nm per rad/s.
        const FRICTION: f64 = 0.01;
        // Time constant of the drive, in s.
        const DRIVE: f64 = 0.0011;

        let dt = STEP.as_secs_f64();
        for _ in 0..cycle.as_micros() / STEP.as_micros() {
            self.torque += (self.wanted - self.torque) * dt / DRIVE;
            let belt = STIFFNESS * self.stretch + DAMPING * (self.speed - self.load_speed);
            self.speed += (self.torque - belt - FRICTION * self.speed) * dt / MOTOR;
            self.load_speed += belt * dt / LOAD;
            self.stretch += (self.speed - self.load_speed) * dt;
        }
        self.wanted = torque;
    }
}
