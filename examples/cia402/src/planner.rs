//! Trapezoidal trajectory planner, used both inside the drive (PP) and by a PLC (CSP).

use crate::DT;

/// Moves a demand position towards a target with bounded velocity, acceleration and deceleration.
#[derive(Debug, Clone, Copy)]
pub struct Planner {
    pub position: f64,
    pub velocity: f64,
    pub target: f64,
    pub max_velocity: f64,
    pub accel: f64,
    pub decel: f64,
}

impl Planner {
    #[must_use]
    pub fn new(position: f64, max_velocity: f64, accel: f64, decel: f64) -> Self {
        Self {
            position,
            velocity: 0.0,
            target: position,
            max_velocity,
            accel,
            decel,
        }
    }

    /// Advances the demand by one cycle (`DT`). Returns `true` when at the target and stopped.
    pub fn step(&mut self) -> bool {
        let dist = self.target - self.position;
        if dist.abs() < 0.005 && self.velocity.abs() <= self.decel * DT * 1.1 {
            self.position = self.target;
            self.velocity = 0.0;
            return true;
        }
        let dir = dist.signum();
        let moving_away = self.velocity * dir < 0.0;
        let step_d = self.decel * DT;
        let cycles = (0.25 + 2.0 * dist.abs() / (step_d * DT)).sqrt() - 0.5;
        let v_stop = (step_d * cycles).max(0.0);
        let wanted = dir * self.max_velocity.min(v_stop);
        let slowing = moving_away || wanted.abs() < self.velocity.abs();
        let max_change = if slowing {
            self.decel * DT
        } else {
            self.accel * DT
        };
        self.velocity += (wanted - self.velocity).clamp(-max_change, max_change);
        self.position += self.velocity * DT;
        false
    }

    /// Decelerates smoothly to standstill with `decel`, ignoring `target`.
    pub fn brake(&mut self, decel: f64) -> bool {
        let dv = decel * DT;
        if self.velocity.abs() <= dv {
            self.velocity = 0.0;
            return true;
        }
        self.velocity -= self.velocity.signum() * dv;
        self.position += self.velocity * DT;
        false
    }
}
