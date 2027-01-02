//! Plants, controllers, transfer functions, and a 2-mass elastic drive simulation.

use std::collections::VecDeque;
use std::f64::consts::{PI, TAU};

use crate::complex::{Complex, eval_poly, poly_roots};

/// A rational transfer function `G(s) = num(s) / den(s) * exp(-s * dead_time)`.
#[derive(Debug, Clone)]
pub struct TransferFn {
    /// Numerator polynomial coefficients, highest power of `s` first.
    pub num: Vec<f64>,
    /// Denominator polynomial coefficients, highest power of `s` first.
    pub den: Vec<f64>,
    /// Pure transport dead time `T_t`, in seconds.
    pub dead_time: f64,
}

impl TransferFn {
    /// Second-order PT2 plant: `K * wn² / (s² + 2*zeta*wn*s + wn²)`.
    #[must_use]
    pub fn pt2(gain: f64, wn: f64, zeta: f64) -> Self {
        Self {
            num: vec![gain * wn * wn],
            den: vec![1.0, 2.0 * zeta * wn, wn * wn],
            dead_time: 0.0,
        }
    }

    /// Second-order plant with a left-half-plane zero at `-zero_freq`:
    /// `K * (wn² / zero_freq) * (s + zero_freq) / (s² + 2*zeta*wn*s + wn²)`.
    #[must_use]
    pub fn pt2_with_zero(gain: f64, wn: f64, zeta: f64, zero_freq: f64) -> Self {
        let scale = gain * wn * wn / zero_freq;
        Self {
            num: vec![scale, scale * zero_freq],
            den: vec![1.0, 2.0 * zeta * wn, wn * wn],
            dead_time: 0.0,
        }
    }

    /// Adds a transport dead time `T_t` (in seconds).
    #[must_use]
    pub fn with_dead_time(mut self, dead_time: f64) -> Self {
        self.dead_time = dead_time;
        self
    }

    /// Series connection `self * other`.
    #[must_use]
    pub fn series(&self, other: &Self) -> Self {
        Self {
            num: poly_mul(&self.num, &other.num),
            den: poly_mul(&self.den, &other.den),
            dead_time: self.dead_time + other.dead_time,
        }
    }

    /// Evaluates `G(j * omega)`.
    #[must_use]
    pub fn eval_jw(&self, omega: f64) -> Complex {
        let s = Complex::imag(omega);
        let base = eval_poly(&self.num, s) / eval_poly(&self.den, s);
        if self.dead_time > 0.0 {
            base * Complex::imag(-omega * self.dead_time).exp()
        } else {
            base
        }
    }

    /// Open-loop poles (roots of `den(s)`).
    #[must_use]
    pub fn poles(&self) -> Vec<Complex> {
        poly_roots(&self.den)
    }

    /// Open-loop zeros (roots of `num(s)`).
    #[must_use]
    pub fn zeros(&self) -> Vec<Complex> {
        poly_roots(&self.num)
    }

    /// Closed-loop poles for unity feedback with scalar gain `k`: `den(s) + k * num(s) = 0`.
    #[must_use]
    pub fn closed_loop_poles(&self, k: f64) -> Vec<Complex> {
        let char_poly = poly_add(
            &self.den,
            &self.num.iter().map(|&c| c * k).collect::<Vec<_>>(),
        );
        poly_roots(&char_poly)
    }
}

/// Multiplies two polynomials (highest degree first).
#[must_use]
pub fn poly_mul(a: &[f64], b: &[f64]) -> Vec<f64> {
    let mut out = vec![0.0; a.len() + b.len() - 1];
    for (i, &x) in a.iter().enumerate() {
        for (j, &y) in b.iter().enumerate() {
            out[i + j] += x * y;
        }
    }
    out
}

/// Adds two polynomials (highest degree first).
#[must_use]
pub fn poly_add(a: &[f64], b: &[f64]) -> Vec<f64> {
    let n = a.len().max(b.len());
    let mut out = vec![0.0; n];
    for (i, &x) in a.iter().enumerate() {
        out[n - a.len() + i] += x;
    }
    for (i, &y) in b.iter().enumerate() {
        out[n - b.len() + i] += y;
    }
    out
}

/// One point of a frequency sweep `L(j * 2 * pi * f)`.
#[derive(Debug, Clone, Copy)]
pub struct FreqPoint {
    pub frequency: f64,
    pub gain_db: f64,
    pub phase_deg: f64,
    pub re: f64,
    pub im: f64,
}

/// Evaluates `eval(omega)` over logarithmically spaced frequencies (R20 series) with unwrapped phase.
#[must_use]
pub fn sweep_frequency(
    f_min: f64,
    f_max: f64,
    start_phase_deg: f64,
    eval: impl Fn(f64) -> Complex,
) -> Vec<FreqPoint> {
    const R20: [f64; 20] = [
        1.0, 1.12, 1.25, 1.4, 1.6, 1.8, 2.0, 2.24, 2.5, 2.8, 3.15, 3.55, 4.0, 4.5, 5.0, 5.6, 6.3,
        7.1, 8.0, 9.0,
    ];
    let decades = [0.01, 0.1, 1.0, 10.0, 100.0, 1000.0];
    let mut last_phase = start_phase_deg;
    let mut out = Vec::new();
    for decade in decades {
        for step in R20 {
            let f = decade * step;
            if f < f_min || f > f_max {
                continue;
            }
            let val = eval(TAU * f);
            let mag = val.abs().max(1e-9);
            let gain_db = 20.0 * mag.log10();
            let raw = val.arg_deg();
            let turns = ((raw - last_phase) / 360.0).round();
            let phase_deg = raw - 360.0 * turns;
            last_phase = phase_deg;
            out.push(FreqPoint {
                frequency: f,
                gain_db,
                phase_deg,
                re: val.re,
                im: val.im,
            });
        }
    }
    out
}

/// Second-order PT2 plant simulated in time domain with optional actuator saturation.
#[derive(Debug, Clone)]
pub struct Pt2Sim {
    pub wn: f64,
    pub zeta: f64,
    pub position: f64,
    pub velocity: f64,
    pub effort: f64,
    pub max_effort: Option<f64>,
}

impl Pt2Sim {
    #[must_use]
    pub fn new(wn: f64, zeta: f64, max_effort: Option<f64>) -> Self {
        Self {
            wn,
            zeta,
            position: 0.0,
            velocity: 0.0,
            effort: 0.0,
            max_effort,
        }
    }

    /// Advances the plant by `dt` seconds using RK4 for accuracy.
    pub fn step(&mut self, input: f64, dt: f64) {
        let u = match self.max_effort {
            Some(limit) => input.clamp(-limit, limit),
            None => input,
        };
        self.effort = u;
        let deriv = |y: f64, v: f64| -> (f64, f64) {
            let a = self.wn * self.wn * (u - y) - 2.0 * self.zeta * self.wn * v;
            (v, a)
        };
        let (y0, v0) = (self.position, self.velocity);
        let (k1y, k1v) = deriv(y0, v0);
        let (k2y, k2v) = deriv(y0 + 0.5 * dt * k1y, v0 + 0.5 * dt * k1v);
        let (k3y, k3v) = deriv(y0 + 0.5 * dt * k2y, v0 + 0.5 * dt * k2v);
        let (k4y, k4v) = deriv(y0 + dt * k3y, v0 + dt * k3v);
        self.position += dt / 6.0 * (k1y + 2.0 * k2y + 2.0 * k3y + k4y);
        self.velocity += dt / 6.0 * (k1v + 2.0 * k2v + 2.0 * k3v + k4v);
    }
}

/// Discrete-time PI speed controller with a digital biquad notch filter and optional bus delay.
#[derive(Debug, Clone)]
pub struct NotchFilter {
    pub b: [f64; 3],
    pub a: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl NotchFilter {
    /// Notch filter targeting `freq_hz` for a controller running with period `dt_s`.
    #[must_use]
    pub fn new(freq_hz: f64, dt_s: f64, depth: f64, width: f64) -> Self {
        let w = (PI * freq_hz * dt_s).tan();
        let w2 = w * w;
        let scale = 1.0 + width * w + w2;
        let mid = 2.0 * (w2 - 1.0) / scale;
        Self {
            b: [
                (1.0 + depth * width * w + w2) / scale,
                mid,
                (1.0 - depth * width * w + w2) / scale,
            ],
            a: [mid, (1.0 - width * w + w2) / scale],
            x: [0.0; 2],
            y: [0.0; 2],
        }
    }

    pub fn call(&mut self, input: f64) -> f64 {
        let out = self.b[0] * input + self.b[1] * self.x[0] + self.b[2] * self.x[1]
            - self.a[0] * self.y[0]
            - self.a[1] * self.y[1];
        self.x = [input, self.x[0]];
        self.y = [out, self.y[0]];
        out
    }

    /// Evaluates the digital filter transfer function `H(e^(j*omega*ts))` at `omega`.
    #[must_use]
    pub fn eval_jw(&self, omega: f64, ts: f64) -> Complex {
        let z_inv = Complex::imag(-omega * ts).exp();
        let z_inv2 = z_inv * z_inv;
        let num = Complex::new(self.b[0], 0.0) + z_inv * self.b[1] + z_inv2 * self.b[2];
        let den = Complex::ONE + z_inv * self.a[0] + z_inv2 * self.a[1];
        num / den
    }

    /// Poles of `H(z)` in the z-plane.
    #[must_use]
    pub fn poles(&self) -> Vec<Complex> {
        poly_roots(&[1.0, self.a[0], self.a[1]])
    }

    /// Zeros of `H(z)` in the z-plane.
    #[must_use]
    pub fn zeros(&self) -> Vec<Complex> {
        poly_roots(&[self.b[0], self.b[1], self.b[2]])
    }
}

/// Two-mass elastic drive: motor inertia + flexible shaft/belt + load inertia.
#[derive(Debug, Clone)]
pub struct TwoMassDrive {
    pub motor_speed: f64,
    pub load_speed: f64,
    pub twist: f64,
    pub torque: f64,
    delay: VecDeque<f64>,
    pub kp: f64,
    pub ki: f64,
    pub integral: f64,
    pub notch: Option<NotchFilter>,
    pub ctrl_dt: f64,
}

impl TwoMassDrive {
    pub const J_MOTOR: f64 = 0.002;
    pub const J_LOAD: f64 = 0.004;
    pub const STIFFNESS: f64 = 337.0;
    pub const DAMPING: f64 = 0.06;
    pub const FRICTION: f64 = 0.01;
    pub const DRIVE_TAU: f64 = 0.0011;

    #[must_use]
    pub fn new(ctrl_dt: f64, notch: Option<NotchFilter>, delay_cycles: usize) -> Self {
        Self {
            motor_speed: 0.0,
            load_speed: 0.0,
            twist: 0.0,
            torque: 0.0,
            delay: VecDeque::from(vec![0.0; delay_cycles.max(1)]),
            kp: 0.35,
            ki: 4.375,
            integral: 0.0,
            notch,
            ctrl_dt,
        }
    }

    /// Exact open-loop frequency response `L(j*omega) = C(j*omega) * H_notch(e^(j*omega*Ts)) * G_plant(j*omega)`.
    #[must_use]
    pub fn open_loop_jw(&self, omega: f64) -> Complex {
        let s = Complex::imag(omega);
        // PI controller: kp + ki / s (bilinear-like discrete approx close to continuous below Nyquist).
        let ctrl = Complex::new(self.kp, 0.0) + Complex::new(self.ki, 0.0) / s;
        let notch = self
            .notch
            .as_ref()
            .map_or(Complex::ONE, |n| n.eval_jw(omega, self.ctrl_dt));
        // Bus delay + ZOH half-cycle phase lag.
        #[allow(clippy::cast_precision_loss, reason = "small delay count")]
        let delay_s = (self.delay.len() as f64 + 0.5) * self.ctrl_dt;
        let delay = Complex::imag(-omega * delay_s).exp();
        // Drive current loop 1 / (1 + tau*s).
        let actuator = Complex::ONE / (Complex::ONE + s * Self::DRIVE_TAU);
        // 2-mass mechanics: motor speed / motor torque.
        let k_s = Complex::new(Self::STIFFNESS, 0.0) + s * Self::DAMPING;
        let z_load = s * Self::J_LOAD + Complex::new(Self::FRICTION, 0.0);
        let num = z_load + k_s;
        let den =
            (s * Self::J_MOTOR + Complex::new(Self::FRICTION, 0.0)) * (z_load + k_s) + k_s * z_load;
        let mech = num / den;
        ctrl * notch * delay * actuator * mech
    }

    /// Runs one controller cycle (`ctrl_dt`), integrating mechanics at 50 µs substeps.
    pub fn step(&mut self, setpoint: f64) {
        let error = setpoint - self.motor_speed;
        self.integral += error * self.ctrl_dt;
        let raw_cmd = self.kp * error + self.ki * self.integral;
        let cmd = match &mut self.notch {
            Some(notch) => notch.call(raw_cmd),
            None => raw_cmd,
        };
        let applied = self.delay.pop_front().unwrap_or(0.0);
        self.delay.push_back(cmd);

        let substeps = 20_u32;
        let dt = self.ctrl_dt / f64::from(substeps);
        for _ in 0..substeps {
            self.torque += (applied - self.torque) * dt / Self::DRIVE_TAU;
            let shaft =
                Self::STIFFNESS * self.twist + Self::DAMPING * (self.motor_speed - self.load_speed);
            self.motor_speed +=
                (self.torque - shaft - Self::FRICTION * self.motor_speed) * dt / Self::J_MOTOR;
            self.load_speed += (shaft - Self::FRICTION * self.load_speed) * dt / Self::J_LOAD;
            self.twist += (self.motor_speed - self.load_speed) * dt;
        }
    }
}
