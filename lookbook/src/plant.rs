//! A tank that is filled, heated and drained, and other things worth recording.

use std::time::Duration;

use wavesnap::{Recorder, Recording, Timebase, sample};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Idle,
    Fill,
    Heat,
    Drain,
}

pub struct Plant {
    step: Step,
    inlet: bool,
    heater: bool,
    outlet: bool,
    level: f64,
    temp: f64,
}

/// What goes wrong.
#[derive(Clone, Copy)]
pub struct Fault {
    pub inlet_late: u64,
    pub weak_heater: bool,
    pub no_ack: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum What {
    Signals,
    Messages,
    Log,
}

pub fn batch(fault: Fault, what: What) -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
    let mut p = Plant {
        step: Step::Idle,
        inlet: false,
        heater: false,
        outlet: false,
        level: 0.0,
        temp: 20.0,
    };
    let (mut since, mut close_at) = (0_u64, u64::MAX);
    let messages = what == What::Messages;
    for t in 0..280 {
        rec.tick(t);
        let before = p.step;
        p.step = match p.step {
            Step::Idle if t == 20 => Step::Fill,
            Step::Fill if p.level >= 80.0 => {
                close_at = t + fault.inlet_late;
                Step::Heat
            }
            Step::Heat if p.temp >= 60.0 => Step::Drain,
            Step::Drain if p.level <= 0.0 => Step::Idle,
            step => step,
        };
        if p.step != before {
            since = t;
        }
        p.inlet = p.step == Step::Fill || (p.step == Step::Heat && t < close_at);
        p.heater = p.step == Step::Heat;
        p.outlet = p.step == Step::Drain;
        if p.inlet {
            p.level += 1.0;
        }
        if p.outlet {
            p.level = (p.level - 1.6).max(0.0);
        }
        if p.heater {
            p.temp += (75.0 - p.temp) * if fault.weak_heater { 0.013 } else { 0.016 };
        }
        if what != What::Messages {
            rec.sample_with("", &p, |s, p| sample!(s, p => { step, inlet, heater, outlet, level: prec(1).unit("l").tolerance(0.5), temp: prec(1).unit("°C").tolerance(0.5) }));
        }
        let changed = p.step != before;
        if messages && changed {
            match p.step {
                Step::Fill => rec.message_with("plc", "valve", "open", &100_u8, |s, v| {
                    s.field("position", *v).unit("%");
                }),
                Step::Heat => {
                    rec.message_with("plc", "valve", "close", &0_u8, |s, v| {
                        s.field("position", *v).unit("%");
                    });
                    rec.message_with("plc", "heater", "heat", &(60_u8, 12_u8), |s, v| {
                        s.field("setpoint", v.0).unit("°C");
                        s.field("power", if fault.weak_heater { 9 } else { v.1 })
                            .unit("kW");
                    });
                }
                Step::Drain => rec.message_with("heater", "plc", "reached", &p.temp, |s, v| {
                    s.field("temp", *v).prec(1).unit("°C").tolerance(0.5);
                }),
                Step::Idle => rec.message("plc", "mes", "batch_done"),
            }
        }
        if messages
            && t == since
                + 4
                + if p.step == Step::Heat {
                    fault.inlet_late
                } else {
                    0
                }
            && !(fault.no_ack && p.step == Step::Fill)
            && matches!(p.step, Step::Fill | Step::Heat)
        {
            rec.message(
                "valve",
                "plc",
                if p.step == Step::Fill {
                    "opened"
                } else {
                    "closed"
                },
            );
        }
        if what == What::Log {
            if changed && p.step == Step::Fill {
                rec.log("operator: start batch");
            }
            if p.step == Step::Heat && t == since + 90 {
                rec.log("warning: heating takes long");
            }
            if changed && p.step == Step::Drain {
                rec.log("temperature reached");
            }
        }
    }
    rec.finish()
}

/// Pressure in a line; loose while it rises, tight once it has settled.
pub fn pressure(noise: f64, overshoot: f64) -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
    let p = rec.real("pressure", 2);
    rec.unit(p, "bar");
    for t in 0..60_u64 {
        rec.tick(t);
        let rising = (6..28).contains(&t);
        rec.tolerance(p, if rising { 0.25 } else { 0.08 });
        let ideal = if t < 6 {
            0.5
        } else {
            1.8 - 1.3 * (-(t as f64 - 6.0) / 8.0).exp()
        };
        let bump = if (40..46).contains(&t) {
            overshoot
        } else {
            0.0
        };
        rec.set(
            p,
            ideal + noise * if rising { 5.0 } else { 1.0 } * (t as f64 * 2.3).sin() + bump,
        );
    }
    rec.finish()
}

/// Two minutes with three faults that are easily missed.
pub fn long(bad: bool) -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
    let valve = rec.bool("valve");
    let p = rec.real("pressure", 2);
    rec.unit(p, "bar");
    let count = rec.int::<u32>("count");
    for t in 0..12_000_u64 {
        rec.tick(t);
        rec.set(
            valve,
            (t / 1500) % 4 == 1 && !(bad && (7900..7903).contains(&t)),
        );
        let x = (t % 6000) as f64 / 1000.0;
        rec.set(
            p,
            8.0 * (-(x - 2.5) * (x - 2.5)).exp()
                + if bad && (3000..3040).contains(&t) {
                    0.12
                } else {
                    0.0
                },
        );
        rec.set(count, (t / 40) as u32 + u32::from(bad && t >= 9000));
    }
    rec.finish()
}

/// A motor starting, with everything a plot can have.
pub fn motor() -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(20)));
    let start = rec.bool("start");
    let state = rec.enumeration("state", ["Off", "Star", "Delta"]);
    let (speed, target) = (rec.real("speed", 0), rec.real("target", 0));
    for s in [speed, target] {
        rec.unit(s, "rpm");
    }
    let current = rec.real("current", 1);
    rec.unit(current, "A");
    let word = rec.int::<u16>("status");
    let note = rec.text("display");
    for t in 0..150_u64 {
        rec.tick(t);
        let on = (10..120).contains(&t);
        let delta = (60..120).contains(&t);
        rec.set(start, on);
        rec.set(
            state,
            if delta {
                "Delta"
            } else if on {
                "Star"
            } else {
                "Off"
            },
        );
        let run = |from: u64, tau: f64| 1.0 - (-((t - from) as f64) / tau).exp();
        let v = if t < 10 {
            0.0
        } else if t < 60 {
            1100.0 * run(10, 14.0)
        } else if t < 120 {
            1069.0 + 381.0 * run(60, 9.0)
        } else {
            1450.0 * (-((t - 120) as f64) / 10.0).exp()
        };
        rec.set(speed, v);
        rec.set(target, if on { 1450.0 } else { 0.0 });
        rec.set(
            current,
            if !on {
                0.0
            } else if delta {
                9.0 + 34.0 * (-((t - 60) as f64) / 5.0).exp()
            } else {
                8.0 + 30.0 * (-((t - 10) as f64) / 12.0).exp()
            },
        );
        rec.set(
            word,
            if delta {
                0x0F37
            } else if on {
                0x0B33
            } else {
                0x0250
            },
        );
        rec.set(
            note,
            if delta {
                "running"
            } else if on {
                "starting…"
            } else {
                "ready"
            },
        );
    }
    rec.finish()
}

/// Leakage over six decades.
pub fn decades() -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(1)));
    let flow = rec.int::<i64>("leak");
    rec.unit(flow, "Pa/s");
    for t in 0..60_u64 {
        rec.tick(t);
        rec.set(
            flow,
            if t < 8 {
                0
            } else {
                (10_f64.powf(6.0 - (t - 8) as f64 / 9.0)) as i64
            },
        );
    }
    rec.finish()
}

/// Telegrams between a control and a drive.
pub fn drive(refused: bool) -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
    let (hmi, plc, safety, drive) = (
        "hmi_panel",
        "main_controller",
        "safety_controller",
        "infeed_drive",
    );
    rec.tick(10);
    rec.message_with(hmi, plc, "start_batch", &(), |s, ()| {
        s.field("recipe_number", 12_u16);
        s.field("target_quantity", 500_u16).unit("pcs");
    });
    rec.tick(11);
    rec.message_with(plc, safety, "request_enable", &(), |s, ()| {
        s.label("zone", "infeed");
        s.field("guard_door_closed", !refused);
    });
    rec.tick(13);
    if refused {
        rec.message_with(safety, plc, "enable_refused", &(), |s, ()| {
            s.field("reason", 3_u8);
        });
        rec.tick(14);
        rec.message(plc, hmi, "batch_failed");
        return rec.finish();
    }
    rec.message_with(safety, plc, "enable_granted", &(), |s, ()| {
        s.field("validity_time", 2000_u16).unit("ms");
    });
    rec.tick(14);
    rec.message_with(plc, drive, "set_speed", &(), |s, ()| {
        s.field("control_word", 0x047F_u16);
        s.field("speed_setpoint", 1450_u16).unit("rpm");
        s.field("ramp_up_time", 1200_u16).unit("ms");
    });
    rec.tick(135);
    rec.message_with(drive, plc, "drive_status", &(), |s, ()| {
        s.field("status_word", 0x0F37_u16);
        s.field("actual_speed", 1450_u16).unit("rpm").tolerance(10);
    });
    rec.tick(136);
    rec.message(plc, hmi, "batch_running");
    rec.finish()
}

/// Two runs for laying images over each other.
pub fn peak(height: f64, len: u64) -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
    let step = rec.enumeration("step", ["Idle", "Press", "Hold"]);
    let ram = rec.bool("ram");
    let force = rec.real("force", 1);
    rec.unit(force, "kN");
    let release = len / 2;
    for t in 0..len {
        rec.tick(t);
        rec.set(
            step,
            if t < 8 {
                "Idle"
            } else if t < release {
                "Press"
            } else {
                "Hold"
            },
        );
        rec.set(ram, (8..release).contains(&t));
        let x = (t as f64 - 24.0) / 9.0;
        rec.set(force, 2.0 + height * (-x * x).exp());
    }
    rec.finish()
}
