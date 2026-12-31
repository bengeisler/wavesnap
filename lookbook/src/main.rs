//! Draws a page with what wavesnap can do: `make lookbook`.
//!
//! The texts are here, one function per chapter, and in `page.html`. The recordings are in `plant.rs`.
//! `review-*.ansi` are screens of `cargo wavesnap review`, captured with `tmux capture-pane -e -p`.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "made-up recordings with small numbers"
)]

mod html;
mod plant;

use std::{env, fs};

use wavesnap::render::{TermOptions, document, document_diff, terminal, terminal_diff};
use wavesnap::{Edge, Interpolation, Plot, Radix, Recording, Scale, Sequence, Table, View, diff};

use html::{Page, over, screen, table};
use plant::{Fault, What, batch, decades, drive, long, motor, peak, pressure};

const GOOD: Fault = Fault {
    inlet_late: 0,
    weak_heater: false,
    no_ack: false,
};
const BAD: Fault = Fault {
    inlet_late: 6,
    weak_heater: true,
    no_ack: true,
};

fn main() {
    let dir = env::args().nth(1).expect("where to write the page");
    let mut page = Page::default();
    views(&mut page);
    changes(&mut page);
    signals(&mut page);
    tolerance(&mut page);
    close_ups(&mut page);
    log(&mut page);
    messages(&mut page);
    overlay(&mut page);
    terminals(&mut page);
    examples(&mut page);
    page.end();

    let plot = View::of(Plot::of(["step", "level", "temp"]));
    let first = changed(
        &batch(GOOD, What::Signals),
        &batch(BAD, What::Signals),
        &plot,
    );
    // The colors of the images, for the switch between light and dark.
    let colors = |start: &str| {
        let (_, rest) = first.split_once(start).expect("a style");
        rest.split_once('}').expect("a style").0.to_owned()
    };
    let light = colors("<style>.wavesnap{");
    let dark = colors("(prefers-color-scheme:dark){.wavesnap{");
    let text = include_str!("page.html")
        .replace("/*LIGHT*/", &light)
        .replace("/*DARK*/", &dark)
        .replace("<!--FIRST-->", &first)
        .replace("<!--CHAPTERS-->", &page.0);
    fs::create_dir_all(&dir).expect("a directory");
    let path = format!("{dir}/index.html");
    fs::write(&path, text).expect("written");
    println!("{path}");
}

fn views(page: &mut Page) {
    page.chapter(
        "views",
        "One process, three views",
        "A tank is filled, heated and drained. Pick the view that fits the question.",
    );
    let signals = batch(GOOD, What::Signals);
    page.picture("Plot: how do the signals run?", &image(&signals, &plot()));
    page.picture(
        "Table: which steps are there, and how long do they take?",
        &screen(&terminal(&signals, &rows(), &TermOptions::default())),
    );
    page.picture(
        "Sequence diagram: who says what to whom?",
        &image(&batch(GOOD, What::Messages), &arrows()),
    );
}

fn changes(page: &mut Page) {
    page.chapter(
        "changes",
        "What changed?",
        "The inlet closes late, the heater is weak, and an answer is missing. \
         Red was accepted, green is new, and the background is colored where the test fails.",
    );
    let (old, new) = (batch(GOOD, What::Signals), batch(BAD, What::Signals));
    page.picture("Plot", &changed(&old, &new, &plot()));
    page.picture("Table", &table(&changed(&old, &new, &rows())));
    let (old, new) = (batch(GOOD, What::Messages), batch(BAD, What::Messages));
    page.picture("Sequence diagram", &changed(&old, &new, &arrows()));
}

fn signals(page: &mut Page) {
    page.chapter(
        "signals",
        "Whatever a signal is",
        "Bits, states, numbers, words and texts, each with a fitting axis.",
    );
    let star = || Edge::becomes("state", "Star");
    let delta = || Edge::becomes("state", "Delta");
    let plot = Plot::all()
        .guide("target", "speed")
        .interpolation("speed", Interpolation::Linear)
        .marker("switch over", delta())
        .ruler("in star", star(), delta());
    page.picture(
        "A motor starts: a guide line for the target, a marker, a measured time, a status word in hex",
        &image(&motor(), &View::of(plot).radix("status", Radix::Hex)),
    );
    page.picture(
        "A leak over six decades, on a logarithmic axis",
        &image(
            &decades(),
            &View::of(Plot::all().scale("leak", Scale::SymLog)),
        ),
    );
}

fn tolerance(page: &mut Page) {
    page.chapter(
        "tolerance",
        "How much may it differ?",
        "Loose while the pressure rises, tight once it has settled.",
    );
    let view = View::of(Plot::all().interpolation("pressure", Interpolation::Linear));
    page.picture(
        "Every deviation is visible. Only what leaves the band fails.",
        &changed(&pressure(0.0, 0.0), &pressure(0.03, 0.16), &view),
    );
}

fn close_ups(page: &mut Page) {
    page.chapter(
        "close-ups",
        "Too small to see?",
        "Two minutes, 12 000 cycles, three faults. What would be missed is drawn again, close up.",
    );
    page.picture("", &changed(&long(false), &long(true), &View::default()));
}

fn log(page: &mut Page) {
    page.chapter(
        "log",
        "When did it happen?",
        "Log entries go through all signals, so you see what they did at that moment.",
    );
    page.picture(
        "The warning is new, and the temperature is reached later",
        &changed(
            &batch(GOOD, What::Log),
            &batch(BAD, What::Log),
            &View::of(Plot::of(["step", "temp"])),
        ),
    );
}

fn messages(page: &mut Page) {
    page.chapter(
        "messages",
        "Who said what?",
        "Telegrams with their fields, in full or abbreviated.",
    );
    let participants = [
        ("hmi_panel", "HMI"),
        ("main_controller", "PLC"),
        ("safety_controller", "SAFE"),
        ("infeed_drive", "DRV"),
    ];
    let fields = [
        ("control_word", "STW"),
        ("speed_setpoint", "n_set"),
        ("ramp_up_time", "t_up"),
        ("status_word", "ZSW"),
        ("actual_speed", "n_act"),
    ];
    let view = View::of(Sequence::of(participants.map(|(name, _)| name)))
        .radix("control_word", Radix::Hex)
        .radix("status_word", Radix::Hex);
    page.picture("In full", &image(&drive(false), &view));
    let short = (participants.into_iter().chain(fields))
        .fold(view, |view, (name, short)| view.abbreviate(name, short));
    page.picture(
        "Abbreviated, with a legend: the guard door is open, so the drive doesn't start",
        &changed(&drive(false), &drive(true), &short),
    );
}

fn overlay(page: &mut Page) {
    page.chapter(
        "overlay",
        "One over the other",
        "Images keep their scale. Laid over each other, as on GitHub, only what changed moves.",
    );
    let view = View::default();
    page.picture(
        "<label>accepted <input id=\"fade\" type=\"range\" value=\"50\"> new</label>",
        &over(
            &image(&peak(10.0, 60), &view),
            &image(&peak(11.6, 64), &view),
        ),
    );
}

fn terminals(page: &mut Page) {
    page.chapter(
        "terminal",
        "Where you work",
        "The same pictures in the output of a failing test, and in a tool to review them.",
    );
    let (old, new) = (peak(10.0, 60), peak(11.6, 64));
    let opts = TermOptions::default().width(104).color(true);
    page.picture(
        "The output of a failing test",
        &screen(&terminal_diff(
            &old,
            &new,
            &diff(&old, &new),
            &View::default(),
            &opts,
        )),
    );
    page.picture(
        "<code>cargo wavesnap review</code>: move through time, zoom, accept or reject",
        &screen(include_str!("review-plot.ansi")),
    );
    page.picture(
        "Tables and sequence diagrams as well",
        &screen(include_str!("review-sequence.ansi")),
    );
}

fn examples(page: &mut Page) {
    macro_rules! example {
        ($name:literal) => {
            include_str!(concat!("../../wavesnap/src/snapshots/doc__", $name, ".svg"))
        };
    }
    page.chapter(
        "examples",
        "Textbook examples",
        "From the documentation, where each has its code and its test.",
    );
    for (caption, svg) in [
        (
            "PID controller, without and with anti-windup",
            example!("pid"),
        ),
        ("Trapezoidal motion profile", example!("motion_profile")),
        ("SPI transfer", example!("spi")),
        ("Debouncing a button", example!("debounce")),
        ("Starting an EtherCAT device", example!("ethercat")),
    ] {
        page.picture(caption, svg);
    }
}

/// The views of [`batch`].
fn plot() -> View {
    View::of(Plot::of([
        "step", "inlet", "heater", "outlet", "level", "temp",
    ]))
}

fn rows() -> View {
    View::of(Table::of([
        "step", "inlet", "heater", "outlet", "level", "temp",
    ]))
}

fn arrows() -> View {
    View::of(Sequence::of(["mes", "plc", "valve", "heater"]))
}

fn image(recording: &Recording, view: &View) -> String {
    document(recording, view).text
}

fn changed(old: &Recording, new: &Recording, view: &View) -> String {
    document_diff(old, new, &diff(old, new), view).text
}
