//! Complex arithmetic, polynomial root finding, and smooth branch tracking.

use std::ops::{Add, Div, Mul, Neg, Sub};

/// A complex number `re + im * j`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Complex {
    pub re: f64,
    pub im: f64,
}

impl Complex {
    pub const ZERO: Self = Self { re: 0.0, im: 0.0 };
    pub const ONE: Self = Self { re: 1.0, im: 0.0 };

    #[must_use]
    pub const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    #[must_use]
    pub const fn imag(im: f64) -> Self {
        Self { re: 0.0, im }
    }

    /// `e^(self)`.
    #[must_use]
    pub fn exp(self) -> Self {
        let r = self.re.exp();
        Self::new(r * self.im.cos(), r * self.im.sin())
    }

    #[must_use]
    pub fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }

    /// Phase angle in degrees, in `(-180, 180]`.
    #[must_use]
    pub fn arg_deg(self) -> f64 {
        self.im.atan2(self.re).to_degrees()
    }

    #[must_use]
    pub fn dist_sq(self, other: Self) -> f64 {
        let (dr, di) = (self.re - other.re, self.im - other.im);
        dr * dr + di * di
    }
}

impl Add for Complex {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self::new(self.re + rhs.re, self.im + rhs.im)
    }
}

impl Sub for Complex {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.re - rhs.re, self.im - rhs.im)
    }
}

impl Neg for Complex {
    type Output = Self;
    fn neg(self) -> Self {
        Self::new(-self.re, -self.im)
    }
}

impl Mul for Complex {
    type Output = Self;
    fn mul(self, rhs: Self) -> Self {
        Self::new(
            self.re * rhs.re - self.im * rhs.im,
            self.re * rhs.im + self.im * rhs.re,
        )
    }
}

impl Mul<f64> for Complex {
    type Output = Self;
    fn mul(self, rhs: f64) -> Self {
        Self::new(self.re * rhs, self.im * rhs)
    }
}

impl Div for Complex {
    type Output = Self;
    fn div(self, rhs: Self) -> Self {
        let denom = rhs.re * rhs.re + rhs.im * rhs.im;
        Self::new(
            (self.re * rhs.re + self.im * rhs.im) / denom,
            (self.im * rhs.re - self.re * rhs.im) / denom,
        )
    }
}

/// Evaluates polynomial `coeffs[0]*s^n + coeffs[1]*s^(n-1) + ... + coeffs[n]` at `s`.
#[must_use]
pub fn eval_poly(coeffs: &[f64], s: Complex) -> Complex {
    coeffs
        .iter()
        .fold(Complex::ZERO, |acc, &c| acc * s + Complex::new(c, 0.0))
}

/// Finds all roots of a real polynomial `coeffs[0]*s^n + ... + coeffs[n] = 0` using
/// Durand-Kerner iteration.
#[must_use]
pub fn poly_roots(coeffs: &[f64]) -> Vec<Complex> {
    let Some(first) = coeffs.iter().position(|c| c.abs() > 1e-12) else {
        return Vec::new();
    };
    let c = &coeffs[first..];
    let deg = c.len() - 1;
    if deg == 0 {
        return Vec::new();
    }
    if deg == 1 {
        return vec![Complex::new(-c[1] / c[0], 0.0)];
    }
    let monic: Vec<f64> = c.iter().map(|&x| x / c[0]).collect();
    if deg == 2 {
        let (b, d) = (monic[1], monic[2]);
        let disc = b * b - 4.0 * d;
        return if disc >= 0.0 {
            let r = disc.sqrt();
            vec![
                Complex::new(f64::midpoint(-b, r), 0.0),
                Complex::new(f64::midpoint(-b, -r), 0.0),
            ]
        } else {
            let i = (-disc).sqrt() * 0.5;
            vec![Complex::new(-0.5 * b, i), Complex::new(-0.5 * b, -i)]
        };
    }

    // Cauchy radius gives well-separated asymmetric starting points.
    let radius = 1.0 + monic[1..].iter().map(|x| x.abs()).fold(0.0_f64, f64::max);
    let mut roots: Vec<Complex> = (0..deg)
        .map(|k| {
            #[allow(clippy::cast_precision_loss, reason = "small polynomial degree")]
            let angle = std::f64::consts::TAU * (k as f64 + 0.13) / (deg as f64);
            Complex::new(radius * angle.cos(), radius * angle.sin())
        })
        .collect();

    for _ in 0..80 {
        let mut max_step = 0.0_f64;
        for i in 0..deg {
            let mut denom = Complex::ONE;
            for j in 0..deg {
                if i != j {
                    denom = denom * (roots[i] - roots[j]);
                }
            }
            let delta = eval_poly(&monic, roots[i]) / denom;
            roots[i] = roots[i] - delta;
            max_step = max_step.max(delta.abs());
        }
        if max_step < 1e-12 {
            break;
        }
    }
    for root in &mut roots {
        if root.im.abs() < 1e-9 {
            root.im = 0.0;
        }
    }
    canonical_order(&mut roots);
    roots
}

/// Sorts roots deterministically: highest real part first, then highest imaginary part.
pub fn canonical_order(roots: &mut [Complex]) {
    roots.sort_by(|a, b| b.re.total_cmp(&a.re).then_with(|| b.im.total_cmp(&a.im)));
}

/// Reorders `curr` to match `prev` with minimum total squared distance, so each pole keeps its
/// signal name across a parameter sweep (`rec.over("K")`).
///
/// # Panics
/// If `prev` and `curr` do not have the same length.
#[must_use]
pub fn match_branches(prev: &[Complex], curr: &[Complex]) -> Vec<Complex> {
    assert_eq!(prev.len(), curr.len());
    let n = curr.len();
    let mut best_perm: Vec<usize> = (0..n).collect();
    let mut best_cost = f64::INFINITY;
    let mut perm: Vec<usize> = (0..n).collect();
    permute(&mut perm, 0, &mut |p| {
        let cost: f64 = p
            .iter()
            .enumerate()
            .map(|(i, &j)| prev[i].dist_sq(curr[j]))
            .sum();
        if cost < best_cost {
            best_cost = cost;
            best_perm = p.to_vec();
        }
    });
    best_perm.into_iter().map(|j| curr[j]).collect()
}

fn permute(items: &mut [usize], start: usize, f: &mut impl FnMut(&[usize])) {
    if start == items.len() {
        f(items);
        return;
    }
    for i in start..items.len() {
        items.swap(start, i);
        permute(items, start + 1, f);
        items.swap(start, i);
    }
}
