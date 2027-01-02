//! Shows how recordings and diffs look in your terminal.
//!
//! ```text
//! cargo run -p wavesnap --example render              # colors if stdout is a terminal
//! NO_COLOR=1 cargo run -p wavesnap --example render   # as in CI logs
//! WAVESNAP_ASCII=1 cargo run -p wavesnap --example render
//! COLUMNS=120 cargo run -p wavesnap --example render
//! ```
//!
//! Also writes both as SVG images to `target/wavesnap-demo/` (open them in a browser).

use std::time::Duration;

use wavesnap::render::{TermOptions, document, document_diff, terminal, terminal_diff};
use wavesnap::{Edge, Plot, Radix, Recorder, Recording, Scale, Timebase, View, diff};

/// A pump that starts at `start`: level ramps up, pressure jumps, flow spans decades.
fn pump(start: u64, fault: Option<u64>) -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
    let on = rec.bool("pump.on");
    let level = rec.int::<u16>("pump.level");
    let pressure = rec.real("pump.pressure", 2);
    let flow = rec.int::<u32>("pump.flow");
    let state = rec.enumeration("pump.state", ["Idle", "Starting", "Run", "Fault"]);
    let status = rec.int::<u16>("plc.status");
    rec.unit(pressure, "bar");
    rec.unit(flow, "l/h");
    for t in 0..30 {
        rec.tick(t);
        let running = t >= start;
        let since = t.saturating_sub(start);
        rec.set(on, running);
        rec.set(
            level,
            if running {
                u16::try_from(since.min(8)).unwrap() * 40
            } else {
                0
            },
        );
        rec.set(
            pressure,
            if running {
                1.5 - 0.1 * f64::from(u8::try_from(since % 3).unwrap())
            } else {
                0.0
            },
        );
        rec.set(
            flow,
            if running {
                10u32.pow(u32::try_from(since.min(5)).unwrap())
            } else {
                0
            },
        );
        let s = match (running, since) {
            _ if fault.is_some_and(|f| t >= f) => "Fault",
            (false, _) => "Idle",
            (true, 0..=1) => "Starting",
            _ => "Run",
        };
        rec.set(state, s);
        rec.set(status, if running { 0x8001 } else { 0x0001 });
    }
    rec.finish()
}

/// All signals, the flow on a logarithmic axis, and how long the pump takes to start.
fn view() -> View {
    let plot = Plot::all().scale("pump.flow", Scale::SymLog).ruler(
        "run-up",
        Edge::rise("pump.on"),
        Edge::becomes("pump.state", "Run"),
    );
    View::of(plot)
        .title("A pump starts and builds up pressure")
        .radix("plc.status", Radix::Hex)
        .explain("plc.status", "bit 0: ready, bit 15: running")
}

fn main() {
    let view = view();
    let opts = TermOptions::from_env_for(&std::io::stdout());

    let accepted = pump(3, None);
    let new = pump(6, Some(24));

    println!("── recording ──────────────────────────────────────────────\n");
    print!("{}", terminal(&accepted, &view, &opts));
    println!("\n── diff: pump starts 3 cycles later and faults at 24 ─────\n");
    print!(
        "{}",
        terminal_diff(&accepted, &new, &diff(&accepted, &new), &view, &opts)
    );

    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/wavesnap-demo");
    std::fs::create_dir_all(&dir).expect("create target/wavesnap-demo");
    let diff = diff(&accepted, &new);
    for (name, image) in [
        ("pump.svg", document(&accepted, &view)),
        (
            "pump.diff.svg",
            document_diff(&accepted, &new, &diff, &view),
        ),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, image.text).expect("write image");
        println!("\nwrote {}", path.canonicalize().unwrap_or(path).display());
    }
}
