//! Draws the pictures of differences in the documentation, as a doctest can only draw a recording. On CI, it checks
//! that they are up to date.

use std::f64::consts::TAU;
use std::time::Duration;
use std::{env, fs};

use wavesnap::render::document_pair;
use wavesnap::render::{Document, document_diff};
use wavesnap::{
    Edge, Interpolation, Plot, Recorder, Recording, Register, SequenceDiagram, Symbol, Timebase,
    View, XyPlot, diff, sample,
};

fn draw(name: &str, accepted: &Recording, new: &Recording, view: &View) {
    let diff = diff(accepted, new);
    write(name, &document_diff(accepted, new, &diff, view));
}

fn write(name: &str, picture: &Document) {
    let path = format!(
        "{}/src/snapshots/diff__{name}.svg",
        env!("CARGO_MANIFEST_DIR")
    );
    if fs::read_to_string(&path).is_ok_and(|text| text == picture.text) {
        return;
    }
    assert!(env::var_os("CI").is_none(), "{path} is out of date");
    fs::write(&path, &picture.text).unwrap();
}

/// The boiler on the first page, which turns off at 65 °C.
#[test]
fn boiler() {
    struct Boiler {
        heater: bool,
        temperature: f64,
    }
    let run = |off: f64| {
        let mut boiler = Boiler {
            heater: false,
            temperature: 62.0,
        };
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(1)));
        for t in 0..180 {
            if boiler.temperature < 60.0 {
                boiler.heater = true;
            } else if boiler.temperature > off {
                boiler.heater = false;
            }
            boiler.temperature += if boiler.heater { 0.2 } else { -0.1 };
            rec.tick(t);
            rec.sample_with("", &boiler, |s, boiler| {
                sample!(s, boiler => { heater, temperature: prec(1).unit("°C") });
            });
        }
        rec.finish()
    };
    let view = View::default().title("The heater keeps the water between 60 and 65 °C");
    draw("boiler", &run(65.0), &run(67.0), &view);
}

/// The tank of `assert_agree`, which is empty after 40 s, and its simulation after 45 s.
#[test]
fn tank() {
    let record = |rows: &[(f64, f64)]| {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(1)));
        rec.sample_rows(
            rows,
            |row| Duration::from_secs_f64(row.0),
            |s, row| {
                s.field("level", row.1).prec(1).unit("l").tolerance(4.0);
            },
        );
        rec.finish()
    };
    let measured = [
        (0.0, 100.9),
        (3.1, 84.2),
        (6.0, 73.5),
        (9.2, 58.4),
        (12.1, 49.3),
        (15.0, 38.2),
        (18.2, 30.8),
        (21.1, 21.9),
        (24.0, 17.1),
        (27.1, 9.8),
        (30.0, 6.6),
    ];
    let level = |t: f64| 100.0 * (1.0 - t / 45.0).powi(2);
    let simulated: Vec<(f64, f64)> = (0..=30).map(f64::from).map(|t| (t, level(t))).collect();
    let (measured, simulated) = (record(&measured), record(&simulated));
    let picture = document_pair(
        ("measured", &measured),
        ("simulated", &simulated),
        &View::default(),
    );
    write("tank", &picture);
}

/// A motor that speeds up and gets a load later on, and its simulation without the friction.
#[test]
fn difference() {
    let record = |friction: f64| {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        let (speed, torque) = (rec.real("speed", 0), rec.real("torque", 2));
        rec.unit(speed, "rpm");
        rec.unit(torque, "Nm");
        rec.tolerance(torque, 0.2);
        for t in 0..100_u32 {
            let speed_now = f64::from(t.saturating_sub(10).min(20)) * 75.0;
            let accelerates = if (10..30).contains(&t) { 2.0 } else { 0.0 };
            let load = if t >= 65 { 1.5 } else { 0.0 };
            rec.tick(t.into());
            rec.set(speed, speed_now);
            let turns = if speed_now > 0.0 { friction } else { 0.0 };
            let ripple = 0.05 * f64::from(t).sin() * f64::from(u8::from(friction > 0.0));
            rec.set(torque, accelerates + load + turns + ripple);
        }
        rec.finish()
    };
    let (measured, simulated) = (record(0.4), record(0.0));
    let plot = Plot::of(["speed", "torque"]).difference("torque");
    let view = View::of(plot);
    let picture = document_pair(("measured", &measured), ("simulated", &simulated), &view);
    write("difference", &picture);
}

/// A pressure that settles at another value.
#[test]
fn tolerance() {
    let run = |to: f64| {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
        let pressure = rec.real("pressure", 3);
        rec.unit(pressure, "bar");
        rec.tolerance(pressure, 0.2);
        for t in 0..60_u32 {
            rec.tick(t.into());
            rec.set(pressure, to * (1.0 - (-f64::from(t) / 12.0).exp()));
        }
        rec.finish()
    };
    draw("tolerance", &run(1.5), &run(1.8), &View::default());
}

/// A speed that may differ by 5 %, or by 20 rpm if that is more.
#[test]
fn tolerance_percent() {
    let run = |to: f64| {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
        let speed = rec.real("speed", 0);
        rec.unit(speed, "rpm");
        rec.tolerance(speed, 20.0);
        rec.tolerance_percent(speed, 5.0);
        for t in 0..60_u32 {
            rec.tick(t.into());
            rec.set(speed, to * f64::from(t.saturating_sub(5).min(40)) / 40.0);
        }
        rec.finish()
    };
    draw(
        "tolerance_percent",
        &run(1500.0),
        &run(1620.0),
        &View::default(),
    );
}

/// A command that has to be repeated.
#[test]
fn sequence() {
    let run = |opened: u64, is_retried: bool| {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        rec.tick(30);
        rec.message("plc", "valve", "open");
        if is_retried {
            rec.tick(60);
            rec.message("plc", "valve", "open");
        }
        rec.tick(opened);
        rec.message("valve", "plc", "opened");
        rec.tick(opened + 2);
        rec.message("plc", "pump", "start");
        rec.finish()
    };
    draw(
        "sequence",
        &run(50, false),
        &run(80, true),
        &View::of(SequenceDiagram::all()),
    );
}

/// The poles and the zero of a controller in the z-plane. Its cycle is 100 ms, and then 200 ms.
#[test]
fn poles() {
    let run = |cycle: f64, zero: f64| {
        let mut rec = Recorder::new(Timebase::ticks());
        let mut signals = |name: &str| {
            let both = [format!("{name}.re"), format!("{name}.im")];
            both.map(|path| {
                let signal = rec.real(&path, 3);
                rec.tolerance(signal, 0.02);
                signal
            })
        };
        let all = ["p0", "p1", "z0"].map(&mut signals);
        let unit = signals("unit");
        // Where a pole at -2.2 ± 2.7i is then.
        let (length, angle) = ((-2.2 * cycle).exp(), 2.7 * cycle);
        let (re, im) = (length * angle.cos(), length * angle.sin());
        for t in 0..=90_u32 {
            rec.tick(t.into());
            for ([x, y], place) in all.into_iter().zip([(re, im), (re, -im), (zero, 0.0)]) {
                rec.set(x, place.0);
                rec.set(y, place.1);
            }
            let around = TAU * f64::from(t) / 90.0;
            rec.set(unit[0], around.cos());
            rec.set(unit[1], around.sin());
        }
        rec.finish()
    };
    let plot = XyPlot::points_of("p0.re", "p0.im", Symbol::Cross)
        .points("p1.re", "p1.im", Symbol::Cross)
        .points("z0.re", "z0.im", Symbol::Circle)
        .reference("unit.re", "unit.im");
    draw("poles", &run(0.1, -0.35), &run(0.2, -0.62), &View::of(plot));
}

/// The tasks of `Plot::levels`, with and without priority inheritance.
#[test]
fn levels() {
    let states = ["waits", "ready", "runs"];
    let run = |tasks: [(&str, &str); 3], free: usize| {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_micros(100)));
        let signals = tasks.map(|(name, _)| rec.enumeration(name, states));
        for t in 0..44 {
            rec.tick(t as u64);
            for (signal, (_, work)) in signals.into_iter().zip(tasks) {
                let level = "_#".find(&work[t..=t]).map_or(0, |i| i + 1);
                rec.set(signal, states[level]);
            }
            match t {
                0 => rec.message("timer", "task.hmi", "released"),
                4 => rec.log("hmi takes the bus"),
                6 => rec.message("timer", "task.motion", "released"),
                8 => rec.log("motion needs the bus"),
                10 => rec.message("timer", "task.plc", "released"),
                _ if t == free => rec.message("task.hmi", "task.motion", "bus"),
                _ => {}
            }
        }
        rec.finish()
    };
    let with = [
        (
            "task.motion",
            "      ##      ######                        ",
        ),
        ("task.plc", "          __________###############         "),
        ("task.hmi", "######__######_____________________######   "),
    ];
    let without = [
        (
            "task.motion",
            "      ##                     ######         ",
        ),
        ("task.plc", "          ###############                   "),
        ("task.hmi", "######__##_______________####______######   "),
    ];
    let view = View::of(Plot::all().levels("task", states));
    draw("levels", &run(with, 14), &run(without, 29), &view);
}

/// The statusword of `Register`, if the drive needs longer until it can operate.
#[test]
fn register() {
    let states = [
        (0x4F, 0x40, "Switch on disabled"),
        (0x6F, 0x21, "Ready to switch on"),
        (0x6F, 0x23, "Switched on"),
        (0x6F, 0x27, "Operation enabled"),
        (0x4F, 0x08, "Fault"),
    ];
    let register = Register::new().bit(3, "fault").states("state", states);
    let run = |operation: u64| {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
        let word = rec.int::<u16>("statusword");
        rec.bits(word, &register);
        let values = [(0, 0x0250), (20, 0x0231), (40, 0x0233), (operation, 0x0237)];
        for (t, value) in values.into_iter().chain([(95, 0x0218)]) {
            rec.tick(t);
            rec.set(word, value);
        }
        rec.tick(120);
        rec.finish()
    };
    let plot = Plot::of(["statusword.state", "statusword.fault"]);
    draw("register", &run(60), &run(72), &View::of(plot));
}

/// The harmonics of `Plot::interpolation`, if the 5th one rises and the 7th one falls.
#[test]
fn stems() {
    let run = |harmonics: [(u8, f64); 7]| {
        let mut rec = Recorder::new(Timebase::ticks());
        let order = rec.int::<u8>("order");
        rec.over("order");
        let current = rec.real("current", 1);
        rec.unit(current, "%");
        rec.tolerance(current, 1.5);
        for number in 0..=20 {
            rec.tick(u64::from(number));
            rec.set(order, number);
            let found = harmonics.iter().find(|(order, _)| *order == number);
            rec.set(current, found.map_or(0.0, |(_, percent)| *percent));
        }
        rec.finish()
    };
    let accepted = [
        (1, 100.0),
        (5, 31.0),
        (7, 18.5),
        (11, 8.0),
        (13, 6.5),
        (17, 4.0),
        (19, 3.0),
    ];
    let mut new = accepted;
    (new[1].1, new[2].1, new[3].1) = (46.0, 6.0, 9.0);
    let view = View::of(Plot::all().interpolation("current", Interpolation::Stem));
    draw("stems", &run(accepted), &run(new), &view);
}

/// A message takes longer, and another one doesn't get lost anymore.
#[test]
fn send() {
    let run = |target_at: u64, is_lost: bool| {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
        let (mut target, mut actual, mut heartbeat) = (None, None, None);
        for t in 0..13 {
            rec.tick(t);
            match t {
                0 => target = Some(rec.send("plc", "drive", "target")),
                2 => actual = Some(rec.send("drive", "plc", "actual")),
                8 => heartbeat = Some(rec.send("plc", "drive", "heartbeat")),
                _ => {}
            }
            let arrives = [
                (target_at, &mut target),
                (3, &mut actual),
                (if is_lost { u64::MAX } else { 9 }, &mut heartbeat),
            ];
            for (at, message) in arrives {
                if let Some(message) = message.take_if(|_| at == t) {
                    rec.arrive(message);
                }
            }
        }
        rec.finish()
    };
    let view = View::of(SequenceDiagram::all());
    draw("send", &run(4, true), &run(6, false), &view);
}

/// A chuck with three jaws presses a shaft out of shape.
#[test]
fn polar() {
    let run = |pressed: f64| {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.over("angle");
        let (angle, runout) = (rec.real("angle", 0), rec.real("runout", 2));
        rec.unit(angle, "deg");
        rec.unit(runout, "um");
        rec.tolerance(runout, 0.5);
        for t in 0..=180_u32 {
            let now = f64::from(2 * t);
            rec.tick(t.into());
            rec.set(angle, now);
            let off = 1.5 * (now - 35.0).to_radians().cos();
            let pressed = pressed * (3.0 * now).to_radians().cos();
            rec.set(runout, 6.0 + off + pressed);
        }
        rec.finish()
    };
    let view = View::of(XyPlot::polar("angle", "runout"));
    draw("polar", &run(0.0), &run(1.2), &view);
}

/// A TON compares with `>` instead of `>=`, so it turns on one cycle too late.
#[test]
fn ruler_in() {
    let run = |is_late: bool| {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        let (on, q) = (rec.bool("in"), rec.bool("q"));
        let (et, pt) = (rec.int::<u16>("et"), rec.int::<u16>("pt"));
        rec.unit(et, "ms");
        rec.unit(pt, "ms");
        for t in 0..24_u16 {
            let (is_on, time) = ((8..18).contains(&t), 10 * t.saturating_sub(8));
            rec.tick(t.into());
            rec.set(on, is_on);
            rec.set(pt, 50);
            rec.set(et, if is_on { time.min(50) } else { 0 });
            rec.set(q, is_on && if is_late { time > 50 } else { time >= 50 });
        }
        rec.finish()
    };
    let plot = Plot::all().reference("et", "pt");
    let plot = plot.ruler_in("pt", "delay", Edge::rise("in"), Edge::rise("q"));
    draw("ruler_in", &run(false), &run(true), &View::of(plot));
}

/// A motor is blocked, so the currents of all phases get higher.
#[test]
fn together() {
    let run = |is_blocked: bool| {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_micros(125)));
        let phases = ["i.u", "i.v", "i.w"].map(|name| rec.real(name, 1));
        for phase in phases {
            rec.unit(phase, "A");
            rec.tolerance(phase, 1.0);
        }
        for t in 0..=320_u32 {
            rec.tick(t.into());
            let height = if is_blocked && t >= 160 { 15.0 } else { 10.0 };
            for (phase, shift) in phases.into_iter().zip([0.0, 1.0, 2.0]) {
                let angle = TAU * (f64::from(t) / 160.0 - shift / 3.0);
                rec.set(phase, height * angle.sin());
            }
        }
        rec.finish()
    };
    let view = View::of(Plot::all().together(["i"]));
    draw("together", &run(false), &run(true), &view);
}
