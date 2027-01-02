#![allow(dead_code)]

//! Custom control-engineering diagram types built on `wavesnap::representation::Representation`.

use wavesnap::representation::{Cut, Output, Representation, Row, Section};
use wavesnap::{Edge, Interpolation, Recording, Symbol};

/// Pole-zero diagram (`Pol-Nullstellenplot`) in the `s`-plane or `z`-plane.
#[derive(Debug, Clone)]
pub struct PoleZeroPlot {
    pub poles: Vec<&'static str>,
    pub zeros: Vec<&'static str>,
    pub reference: Option<&'static str>,
    pub window: Option<[[f64; 2]; 2]>,
}

impl PoleZeroPlot {
    #[must_use]
    pub fn new(poles: impl IntoIterator<Item = &'static str>) -> Self {
        Self {
            poles: poles.into_iter().collect(),
            zeros: Vec::new(),
            reference: None,
            window: None,
        }
    }

    #[must_use]
    pub fn zeros(mut self, zeros: impl IntoIterator<Item = &'static str>) -> Self {
        self.zeros = zeros.into_iter().collect();
        self
    }

    #[must_use]
    pub fn reference(mut self, name: &'static str) -> Self {
        self.reference = Some(name);
        self
    }

    #[must_use]
    pub fn window(mut self, x: [f64; 2], y: [f64; 2]) -> Self {
        self.window = Some([x, y]);
        self
    }
}

impl Representation for PoleZeroPlot {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        let Some((&first, rest)) = self.poles.split_first() else {
            return;
        };
        let mut plane = row.xy_points(
            &format!("{first}.re"),
            &format!("{first}.im"),
            Symbol::Cross,
        );
        for pole in rest {
            plane = plane.points(&format!("{pole}.re"), &format!("{pole}.im"), Symbol::Cross);
        }
        for zero in &self.zeros {
            plane = plane.points(&format!("{zero}.re"), &format!("{zero}.im"), Symbol::Circle);
        }
        if let Some(guide) = self.reference {
            plane = plane.reference(&format!("{guide}.re"), &format!("{guide}.im"));
        }
        if let Some([x, y]) = self.window {
            plane.window(x, y);
        }
    }

    fn check(&self, _: &Recording) -> Result<(), String> {
        if self.poles.is_empty() {
            return Err("a pole-zero plot needs at least one pole".into());
        }
        Ok(())
    }
}

/// Root locus diagram (`Wurzelortskurve`): closed-loop pole branches as gain `K` rises.
#[derive(Debug, Clone)]
pub struct RootLocus {
    pub branches: Vec<&'static str>,
    pub zeros: Vec<&'static str>,
    pub gain_marks: Vec<f64>,
    pub window: Option<[[f64; 2]; 2]>,
}

impl RootLocus {
    #[must_use]
    pub fn new(branches: impl IntoIterator<Item = &'static str>) -> Self {
        Self {
            branches: branches.into_iter().collect(),
            zeros: Vec::new(),
            gain_marks: Vec::new(),
            window: None,
        }
    }

    #[must_use]
    pub fn zeros(mut self, zeros: impl IntoIterator<Item = &'static str>) -> Self {
        self.zeros = zeros.into_iter().collect();
        self
    }

    #[must_use]
    pub fn mark_gain(mut self, k: f64) -> Self {
        self.gain_marks.push(k);
        self
    }

    #[must_use]
    pub fn window(mut self, x: [f64; 2], y: [f64; 2]) -> Self {
        self.window = Some([x, y]);
        self
    }
}

impl Representation for RootLocus {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        let Some((&first, rest)) = self.branches.split_first() else {
            return;
        };
        let mut plane = row.xy(&format!("{first}.re"), &format!("{first}.im"));
        for branch in rest {
            plane = plane.path(&format!("{branch}.re"), &format!("{branch}.im"));
        }
        for zero in &self.zeros {
            plane = plane.points(&format!("{zero}.re"), &format!("{zero}.im"), Symbol::Circle);
        }
        if let Some([x, y]) = self.window {
            plane.window(x, y);
        }
        for &k in &self.gain_marks {
            row.marker(&format!("K = {k}"), Edge::above("K", k));
        }
    }

    fn check(&self, _: &Recording) -> Result<(), String> {
        if self.branches.is_empty() {
            return Err("a root locus needs at least one pole branch".into());
        }
        Ok(())
    }
}

/// Bode diagram: gain in dB and phase in degrees over frequency, with 0 dB and -180 deg limits.
#[derive(Debug, Default, Clone, Copy)]
pub struct BodePlot;

impl Representation for BodePlot {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        row.curve("gain")
            .reference("gain_limit")
            .interpolation(Interpolation::Linear);
        row.curve("phase")
            .reference("phase_limit")
            .interpolation(Interpolation::Linear);
        row.marker("gain crossover (0 dB)", Edge::below("gain", 0.0));
        row.marker("phase crossover (-180°)", Edge::below("phase", -180.0));
    }
}

/// Stability margin summary table paired with a Bode recording.
#[derive(Debug, Default, Clone, Copy)]
pub struct MarginTable;

fn real_at(rec: &Recording, id: wavesnap::data::SignalId, tick: wavesnap::Tick) -> Option<f64> {
    match (rec.value_at(id, tick), &rec.decl(id).kind) {
        #[allow(clippy::cast_precision_loss, reason = "signal value fits f64")]
        (wavesnap::data::Value::Real(v), wavesnap::data::Kind::Real { prec }) => {
            Some((*v as f64) / 10_f64.powi(i32::from(*prec)))
        }
        _ => None,
    }
}

impl Representation for MarginTable {
    fn sections(&self, recording: &Recording) -> Vec<Cut> {
        let mut cuts = Vec::new();
        let (Some(gain_id), Some(phase_id)) = (recording.lookup("gain"), recording.lookup("phase"))
        else {
            return cuts;
        };
        let mut prev_gain = None;
        let mut prev_phase = None;
        for t in 0..recording.end().0 {
            let tick = wavesnap::Tick(t);
            let gain = real_at(recording, gain_id, tick);
            let phase = real_at(recording, phase_id, tick);
            if let (Some(pg), Some(g)) = (prev_gain, gain)
                && pg >= 0.0
                && g < 0.0
            {
                cuts.push(Cut::new(tick, "gain_crossover"));
            }
            if let (Some(pp), Some(p)) = (prev_phase, phase)
                && pp >= -180.0
                && p < -180.0
            {
                cuts.push(Cut::new(tick, "phase_crossover"));
            }
            prev_gain = gain;
            prev_phase = phase;
        }
        cuts
    }

    fn draw(&self, section: &Section, row: &mut Row) {
        row.value("frequency");
        row.value("gain");
        row.value("phase");
        let margin = match section.key() {
            "gain_crossover" => section
                .real("phase")
                .map(|p| format!("phase margin {:.0}°", 180.0 + p))
                .unwrap_or_default(),
            "phase_crossover" => section
                .real("gain")
                .map(|g| format!("gain margin {:.1} dB", -g))
                .unwrap_or_default(),
            _ => "low-frequency start".to_owned(),
        };
        row.note("margin", &margin);
    }
}

/// Nyquist diagram (`Ortskurve`) in the complex plane with unit circle, critical point `(-1, 0)`
/// and a clipped window around the stability region.
#[derive(Debug, Clone, Copy)]
pub struct NyquistPlot {
    pub x: [f64; 2],
    pub y: [f64; 2],
}

impl NyquistPlot {
    #[must_use]
    pub const fn window(x: [f64; 2], y: [f64; 2]) -> Self {
        Self { x, y }
    }
}

impl Representation for NyquistPlot {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        row.xy("L.re", "L.im")
            .reference("unit.re", "unit.im")
            .points("crit.re", "crit.im", Symbol::Cross)
            .window(self.x, self.y);
        row.marker("gain crossover", Edge::below("gain", 0.0));
        row.marker("phase crossover", Edge::below("phase", -180.0));
    }
}
