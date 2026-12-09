# wavesnap — waveform snapshot testing: the design

## Goal
`insta`-style snapshot testing for **signals over time**. Test records a waveform → compared against an accepted
snapshot ("pilot") → on mismatch: show pilot with the new trace overlaid, review & accept via CLI.

Primary use case: PLC-style logic (scan cycles, timers, motors, sensors). Must stay domain-agnostic for crates.io.

## Principles
- **Data is the truth, pictures are views.** Compare data, never pixels.
- Snapshot files are text, git-diffable, reviewable in PRs.
- Zero-config default; renders (SVG/PNG) opt-in.
- Deterministic output (stable ordering, float formatting).

## Core abstractions
Pipeline — each arrow is a pure function over public data types, except `Recorder` and `Store`:
```
 code ──Recorder──► Waveform ──format::write──► .wave ──format::parse──► Waveform
 Sample ┘              │                                                    │
                       └──────────────── diff(old, new) ◄──────────────────┘
                                             │
                                            Diff ──layout──► Scene ──► terminal / svg / html
 runtime: assert(name, Waveform) = Store::load pilot → diff → Outcome → panic w/ terminal render
```

### Time
```rust
struct Tick(u64);                                  // monotonic, discrete
struct Timebase { unit: TimeUnit, period: Option<Duration> }   // "1 tick = 10ms"; display only
```

### Signals
```rust
struct SignalPath(Box<str>);        // "pump.motor.on"; dots = grouping; charset restricted
enum Kind {
    Bool,
    Int { signed: bool, bits: u8 },
    Enum { variants: Vec<Box<str>> },   // declared up front or learned while recording
    Real { prec: u8 },                  // quantized, see Value::Real
    Text,
}
struct SignalDecl {
    path: SignalPath,
    kind: Kind,
    display: Display,      // hex/dec/bin, unit "bar" — persisted, never affects compare
    compare: CompareHint,  // tolerance, ignore — persisted as echo, authority = code (see Compare)
}
```

### Values
```rust
enum Value {
    Undefined,             // before first sample, None, fault
    Bool(bool),
    Int(i128),
    Enum(u32),             // index into Kind::Enum::variants
    Real(i64),             // fixed point: value × 10^prec → exact equality, deterministic text
    Text(Box<str>),
}
```
- Fixed-point reals: quantizing happens once at record time, after that only integer math.
- Every signal implicitly starts `Undefined` at tick 0.

### Waveform (immutable data)
```rust
struct Waveform {
    timebase: Timebase,
    end: Tick,                       // explicit length: a trailing stretch without changes still counts
    signals: Vec<SignalDecl>,        // declaration order
    traces: Vec<Trace>,              // parallel to signals
}
struct Trace(Vec<(Tick, Value)>);    // change points, strictly increasing ticks, no repeats
```
- Columnar in memory (per signal) → cheap diff and render. File is time-ordered → merge on write.
- Public, read-only accessors: `signals()`, `trace(id)`, `value_at(id, tick)`, `changes_in(range)`.
- Constructed only via `Recorder` or `format::parse` → invariants hold by construction.

### Recorder (mutable, builds a Waveform)
```rust
let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
let on: Signal<bool> = rec.bool("pump.on");
let lvl: Signal<u8>  = rec.int::<u8>("tank.level");     // width/signedness from the Rust type
let p:  Signal<Real> = rec.real("pump.pressure", 2);
rec.unit(p, "bar");       // hints are set after declaring (no builder chain on a Copy handle)
rec.tolerance(p, 0.05);
rec.tick(t);              // advance cursor; must be ≥ previous
rec.set(on, true);        // last write within a tick wins (no zero-width glitches)
rec.sample_with("pump", &pump, sample_pump);   // see "Typed state input"
let w: Waveform = rec.finish();
```
- `Signal<T>`: `Copy` handle (index + type marker). `T: SignalType` maps Rust type → `Kind` + `Value`
  (bool, ints, `Real`, `&str`/`String`; user enums via `Sampler::label`/`debug`, see "Typed state input").
- `sample`: signals declared on first sample; a field appearing later → declared late (Undefined before).

### WaveformBuilder (crate-private)
The single owner of all `Waveform` invariants. Untyped (`Value`), no floats, no strings→values parsing.
```
Recorder (typed handles, f64→fixed point, Sample) ─┐
Parser   (text→Value, line spans)                 ├─► WaveformBuilder ──finish──► Waveform
proptest strategies (cfg(test))                   ─┘
```
```rust
pub(crate) struct WaveformBuilder { timebase, signals: Vec<SignalDecl>, traces: Vec<Trace>,
                                    by_path: HashMap<SignalPath, SignalId>, cursor: Tick }
impl WaveformBuilder {
    fn declare(&mut self, decl: SignalDecl) -> Result<SignalId, BuildError>;   // any time, also late
    fn lookup(&self, path: &str) -> Option<SignalId>;                          // parser needs it
    fn intern_variant(&mut self, id: SignalId, label: &str) -> Result<u32, BuildError>;
    fn advance(&mut self, to: Tick) -> Result<(), BuildError>;                 // to ≥ cursor
    fn set(&mut self, id: SignalId, v: Value) -> Result<SetOutcome, BuildError>;
    fn finish(self, end: Tick) -> Result<Waveform, BuildError>;
}
enum SetOutcome { Changed, Unchanged, Replaced }   // caller decides what's an error
```

**Invariants it owns**
- Paths: valid charset, unique, and **no leaf/group conflict** (`a.b` as a signal and `a.b.c` → error;
  renders couldn't show `a.b` as both a row and a group).
- Kinds: `prec ≤ 9`; `Int.bits` in `1..=128`; enum labels unique.
- Values fit their kind: int in range for `bits`/`signed`, enum index < len.
- Per trace: ticks strictly increasing, no value equal to its predecessor → **canonical by construction**,
  so derived `PartialEq` on `Waveform` is meaningful (structural). Semantic equality = `diff`.
- Every signal starts `Undefined` at tick 0: setting `x` at 0 is `Unchanged`, no change point stored.
- `end` is **exclusive**: the waveform covers `[0, end)`, `end > last change tick`.

**Same-tick writes** (cursor not advanced since the last `set`):
- New value replaces the pending change point → `Replaced`.
- If it now equals the value *before* this tick, the change point is removed (net no change).
  Example: `on` is `0`, at tick 5 set `1` then `0` → no change at 5.

**Policies stay with the callers** — the builder reports, callers decide:
| Event | Recorder | Parser |
|---|---|---|
| `Unchanged` | ignore | error (non-canonical) |
| `Replaced` | ignore (last write wins) | error (duplicate assignment) |
| `advance` to same tick | no-op | error (`@t` must strictly increase) |
| unknown enum label | `intern_variant` | error (not in declaration) |
| `BuildError` | panic, `#[track_caller]` (misuse = bug) | `ParseError` with the current line's span |

**Hot path:** `set` is O(1) amortized: handle = index, compare with the last change point, push/replace.
Path hashing only happens in `declare`/`lookup`.

**Testing** (all in-crate `#[cfg(test)]`; the builder is private)

*0. One invariant checker, used everywhere*
- `Waveform::check_invariants() -> Result<(), String>` (crate-private) re-verifies every rule above.
- Called by every test below, by `debug_assert!` in `finish` and `parse`, and by the fuzz target.

*1. Model types: table tests at the boundaries*
- `SignalPath`: valid (`a`, `valves.0`, `a_b.c1`) / invalid (empty, `.a`, `a.`, `a..b`, `a-b`, `ä`, space).
- `Kind`: `prec` 0/9/10, `bits` 0/1/128/129, duplicate enum labels.
- Int range: `bits=1` signed `-1..=0` / unsigned `0..=1`, `bits=128` extremes, off-by-one either side.
- **Quantization `f64 → Real(i64)`** (Recorder side, the only float math in the crate):
  - table: ties (`0.125` prec 2), binary-inexact (`1.005` prec 2), `-0.0 → 0`, `±inf`/`NaN`, overflow → panic
  - property: `quantize(dequantize(i)) == i` for all `i`
  - property: monotonic, `a ≤ b ⇒ q(a) ≤ q(b)`

*2. Builder: named example tests, one per rule.* They double as documentation:
- same-tick revert removes the change point; `x` at tick 0 is `Unchanged`
- late `declare` → `value_at` is `Undefined` before
- leaf/group conflict in **both** declaration orders (`a.b` then `a.b.c`, and the reverse)
- `intern_variant` dedupes; `finish` with `end == last change` → error, `last + 1` ok, empty waveform with `end 0` ok

*3. Builder: model-based proptest* (the main safety net)
- Ops: `Declare(kind)`, `Advance(Δ ∈ 0..3)`, `Set(signal, value)`, `Finish(end Δ)`, including **invalid ops**
  (backwards advance, wrong-kind value, out-of-range int, unknown signal).
- **Tiny value domains** (bool, int with 3 values, enum with 2 labels) so repeats and same-tick reverts happen
  constantly. Random `i128`s would never repeat.
- Reference model: dense table `value[tick][signal]` + a log of writes per tick. Dumb on purpose, obviously right.
- Checks after every op and at the end:
  1. builder returns `Err` ⇔ model says invalid (and the same error kind)
  2. `SetOutcome` equals the model's classification
  3. `value_at(s, t) == model[t][s]` for all `t < end`
  4. `check_invariants()` passes
- Large ticks are covered by a separate test (`Advance(u64::MAX - 1)`), since a dense model can't hold them.

*4. Recorder: thin layer*
- Typed handles convert correctly (`Signal<bool>`, ints of each width, `Real`, `&str`, enums).
- Every misuse panics: `#[should_panic(expected = "...")]` per case.
- One test that `#[track_caller]` works: catch the panic and assert its location is the test file, not `record.rs`.

*5. Occasionally: `cargo mutants` on `waveform/builder.rs`*
- It's the invariant core: surviving mutants show untested rules. Not in CI.

**Decided**
- **Quantization: round half to even, on the exact binary value.** Implemented via `format!("{:.prec$}")` +
  integer parse; tie tests pin it in case std formatting ever changes. Verified on rustc 1.101 nightly:
  `0.125→0.12`, `0.375→0.38`, `2.5→2`, `3.5→4`, `1.005→1.00`, `-0.0→"-0.00"` (→ `0` after the integer parse).
- **`NaN`/`±inf` → panic**, like any other misuse. Want a gap? Set `Undefined` explicitly.
- `NaN`/`±inf` passed to `set`: **panic** (proposed, consistent with misuse) or record as `Undefined`?

**Decided**
- **Recorder misuse panics** (`#[track_caller]`, message names the signal and tick): tick going backwards,
  value out of range, `prec > 9`, invalid/conflicting path. Misuse is a bug in the test.
  `sample()` panics too: with the derive, a type mismatch can only come from a buggy hand-written impl.
- **Builder stays private for now.** It will likely become public later as an untyped API for importers
  (VCD/CSV). Until then, keep its API free of parser/recorder specifics so that's a small step.

### Typed state input: `Sampler` + `sample!` (decided)
Feed whole state structs. **Nothing in production code:** no trait impls, no attributes, no dependency.
The mapping lives in test code. (A derive was considered and rejected: it puts test concerns and a dependency
on domain types. serde was rejected: pervasive data model, can't express prec/unit, heavy.)

```rust
// test code
fn sample_pump(s: &mut Sampler, p: &Pump) {
    s.field("on", p.on);                              // bool → bool
    s.field("level", p.level);                        // u8 → int, 8 bit unsigned
    s.field("pressure", p.pressure).prec(2).unit("bar").tolerance(0.05);
    s.field("setpoint", p.setpoint).prec(1);          // Option<f64>: None → Undefined
    s.field("valves", &p.valves);                     // [bool; 8] → valves.0 … valves.7
    s.field("message", &p.message);                   // String/&str → text
    s.label("state", &p.state);                       // impl Display → enum
    s.debug("mode", &p.mode);                         // impl Debug → enum ("Run", "Fault(3)")
    s.nest_with("motor", &p.motor, sample_motor);     // group pump.motor.*
}
rec.sample_with("pump", &pump, sample_pump);

// same, via macro: names from field idents, kind picked by type
wavesnap::sample!(s, p => { on, level, pressure: prec(2).unit("bar").tolerance(0.05), setpoint: prec(1),
                            valves, message, state, mode: debug, motor: nest(sample_motor) });
```

**`field` — the type picks the kind** (sealed trait `SampleValue`):
| Type | Signal |
|---|---|
| `bool` | bool |
| `u8..u64`, `i8..i128` | int, width from type |
| `f32`/`f64` | real — `.prec(n)` required, **panic on first sample** if missing |
| `String`, `&str` | text |
| `Option<T>` | as `T`; `None` → `Undefined` (kind still known from the type) |
| `[T; N]`, `[T]`, `Vec<T>` | `name.0` … ; shrinking → missing elements `Undefined` |
| `&T` | as `T` |
- Returns a guard; `.prec()`, `.unit()`, `.radix()` chain on it; the write happens on drop.
  Options apply at declaration (first sample); later ones are ignored.
- `#[track_caller]` doesn't work in `Drop` → the guard captures `Location::caller()` and panics name it.

**Labels:** `label` (Display) and `debug` (Debug), both decided. A single `field` can't also take
"anything Display": primitives implement Display too → overlapping impls, no specialization on stable.
Formatting goes into a reused buffer; interned only if it differs from the last label of that slot.

**`sample!` macro** (decided: build now): names via `stringify!`, field kind via *autoref specialization*:
`(&&&Wrap(&v)).sample(s, name)` resolves to `SampleValue` → else `Display` (label) → else `Debug`.
Works because the macro expands at the call site where types are concrete. Modifiers: `prec(..)`, `unit(..)`,
`radix(..)` → `field`; `label`, `debug` → forced; `nest(f)` → `nest_with`.

**Performance:** `Sampler` caches signal ids by visit position (per `sample_with` prefix) and only compares
the full path string. Order change → lookup by path, cache slot updated.

**Tolerance — decided: chained only**, like every other option: `.tolerance(0.05)` (macro: `prec(2).tolerance(0.05)`).
The sampling function is test code, so test policy may live there. (A separate `rec.tolerance_for(path, tol)` with
override semantics was built and dropped for simplicity.) Typed handles keep `rec.tolerance(signal, tol)`.

### Snapshot file
```rust
struct Snapshot { header: Header, waveform: Waveform }
struct Header { version: u32, source: Option<Location>, expression: Option<String>,
                description: Option<String>, extra: Vec<(String, String)> }  // unknown keys preserved
mod format { fn write(&Snapshot, &mut impl Write); fn parse(&str) -> Result<Snapshot, ParseError> }
```
- `ParseError` carries line/column → CLI points at the broken line.

### Compare — decided
**Implemented** (`diff.rs`, `wavesnap::diff`; rules in its rustdoc). Tests: examples + properties (identical → empty,
symmetric, spans = per-tick brute force, **empty ⇔ file body + timebase unchanged** without tolerances). Pairs for
the properties: identical, one value replaced, one "tweak" (wider int / finer prec with rescaled values, unit, radix,
timebase, later end, reversed order), unrelated. Found by mutation testing: unrelated pairs alone never hit "same
signal, other int width"; the tweak pairs were added for that. 7 planted bugs, all caught by a property.

```rust
fn diff(old: &Waveform, new: &Waveform) -> Diff     // compare hints (tolerance) taken from `new`
pub struct Diff { signals: Vec<SignalDiff>, end: Option<(Tick, Tick)>, notes: Vec<Note> }
pub struct SignalDiff { path: SignalPath, change: Change }
enum Change { Added, Removed, Changed { kind: Option<(Kind, Kind)>, spans: Vec<Range<Tick>> } }
```
- **Fail rule (A): the test fails iff writing `new` would change the file**, header excluded, with one exception:
  real values within tolerance count as equal. So unit/radix/tol hints, timebase, signal order and kind changes
  all fail once and get accepted in review → files never go stale. Header (`source:` moves with every edit
  above the test) is never compared; it is refreshed whenever the snapshot is rewritten anyway.
  `Diff::is_empty()` = pass. Non-value differences (hints, timebase, order) are `notes`, but still fail.
- **Matching by path:** added / removed / both. Output order: `new` declaration order, removed signals
  interleaved at their old position.
- **Kind changed** (`int u8`→`u16`, `prec=2`→`3`): fails; values are still compared where meaningful
  (ints numerically, reals by exact value across precs, enums by label) so the render shows real differences.
  Different categories (bool vs text) → differ everywhere.
- **Enum label list alone is not compared** (it records first-seen order): values compare by label. Exception
  to rule A; the list is refreshed when the snapshot is rewritten for another reason.
- **Values:** exact; reals `|old − new| ≤ tolerance` (tolerance from the test). `x` equals only `x`.
  Computed by merging change points (O(changes)), never per tick → 10¹² ticks cost nothing.
- **End:** values compared on `[0, min(end))`; the rest is "only in old/new". Different `end` fails.
- **No timing tolerance** (edge ±N ticks) in v1; span-based result keeps it addable.
- `spans` = maximal stretches where the traces differ → renderer highlights them and draws the overlay.
  The diff holds no values; the renderer reads both waveforms.
- **Writing:** pass (including tolerance-only differences) → no file written, so files don't creep.
  Fail → full new snapshot to `<name>.wave.new`; `cargo wavesnap review` shows the diff.

### Render — decided (terminal first), reworked after review
**Implemented** (`render.rs` + `render/{layout,term}.rs`; public: `render::{TermOptions, terminal, terminal_diff}`).
First version showed ints/reals as value boxes and labelled every change on the axis: hard to read. Reworked:
- **One representation: every signal is a braille staircase plot** (2×4 dots per cell) with y labels in the gutter:
  ints/reals `plot_rows` high (default 4), labelled at min and max (scientific `1.7e38` beyond 10 chars); bools two
  levels `0`/`1`; enums one level per variant (new's variant order, accepted-only labels on top); texts one level per
  distinct text in order of first appearance (accepted before new at equal ticks), labelled directly if all ≤ 12
  chars, else `#n` plus one legend line per text. ≤ 8 levels: one row each, line at the same height in every row;
  more: 4 levels per row. Undefined = gap. Accepted and new share one y-axis; different categories get one each.
  Blank lines only around tracks taller than two rows (always in diffs).
- **`scale=symlog`** display hint (ints/reals; `Recorder::scale`, `Field::scale`, written as `scale=symlog`):
  `sign(x)·log10(1+|x|)`, linear within ±1.
- Time axis at the bottom: `└┬───┬`, round steps (1/2/5·10ⁿ), time unit (+ period) under the labels, `⋯` for folds,
  labels that would be cut are skipped.
- Diff: tags `accepted`/`new`/`added`/`removed`, `━` bar under differing ticks. With colors, every plot overlays
  accepted (dim) and new (red where it differs); without colors, stacked. Per-cell colors.
- Demo: `cargo run -p wavesnap --example render` (`NO_COLOR=1`, `COLUMNS=…`, `WAVESNAP_ASCII=1`).
- Folding/windowing unchanged (never < 1 column per tick). Insta snapshots in `src/render/snapshots/`.

### SVG — decided, implemented
- `render::{svg, svg_diff}` (`render/svg.rs`), drawing the same `Picture` as the terminal (shared model in
  `render/plot.rs`: tracks, sides, y-axes with positions + labels, details; `term.rs` maps it to braille rows).
- Vector staircase per side; diff = accepted thick gray underneath, new blue on top, differing spans shaded red; legend
  on top. Grid line + label per y tick (labels closer than 12px dropped, min/max always kept). Symlog axes get
  decade ticks (`10`, `1000`, `1e7`) in both renderers. Same time-axis folding/windowing (400 columns → 800px).
- Deterministic: one-decimal coordinates, fixed element order, no timestamps → committed next to snapshots.
  Colors via CSS variables with a `prefers-color-scheme: dark` variant (GitHub dark mode).
- Embeddable in rustdoc (`#[doc = include_str!("../tests/snapshots/x.svg")]`): all CSS scoped to the root's
  `wavesnap` class (variables `--ws-*`), so inlining doesn't restyle the page; `:root[data-theme=light|dark|ayu]`
  rules follow rustdoc's theme switch (transparent background there); `max-width:100%` scales to the column; a
  line break after the root tag makes the whole SVG one raw-HTML block in Markdown.
- Files: `<name>.svg` (committed), `<name>.svg.new` + `<name>.diff.svg` while pending. Match → pending files removed,
  missing or outdated `.svg` (re)written (not with `WAVESNAP_UPDATE=no`), so renderer changes reach committed
  images on the next test run. CLI accept moves `.svg.new`,
  accept/reject delete `.diff.svg`. Failure report prints the diff image path.
- Checked visually via Quick Look (`qlmanage -t`); `cargo run -p wavesnap --example render` writes
  `target/wavesnap-demo/{pump,pump.diff}.svg`.

### Runtime — decided
**Implemented** (`runtime.rs`; `assert_waveform`, `check`, `Outcome` with `passed()`/`report()`). Unit tests run
the file logic in a temp dir; `tests/runtime.rs` checks path resolution end to end against
`tests/snapshots/runtime__pump.wave`. The accept hint until `cargo wavesnap review` exists: rerun with
`WAVESNAP_UPDATE=always` or rename `.wave.new` → `.wave`.
```rust
#[track_caller] pub fn assert_waveform(name: &str, w: &Waveform)   // panics with a rendered report
#[track_caller] pub fn check(name: &str, w: &Waveform) -> Outcome
```
- Name required (deriving it from the thread name breaks under some runners). `source:` = caller `file:line`.
- File: `<test file dir>/snapshots/<test file stem>__<name>.wave`. `Location::file()` is workspace-relative →
  resolved by walking up from the runtime `CARGO_MANIFEST_DIR` until the path exists.
- `WAVESNAP_UPDATE`: default `new` (fail, write `.wave.new`), `always` (write `.wave`, pass), `no` (fail, write
  nothing); `CI` set → `no`. Pass → stale `.wave.new` removed. Match → accepted file not rewritten.

### Module layout (`wavesnap`)
`time`, `signal`, `value`, `waveform`, `record` (+ `record/sample.rs`), `format`, `diff`,
`render::{layout, terminal}`, `runtime`.

### Decisions on the abstractions
- **Int width: `i128` is enough.** Wider bit vectors are out of scope. Signed: 1..=128 bits,
  **unsigned: 1..=127 bits** (`u128` values above `i128::MAX` don't fit). Recorder supports `u8..u64`, `i8..i128`.
- **`Recorder::set` with an unchanged value is a no-op**, checked against the last change point before pushing.
- **Enum variants are learned on the fly** (my choice: `sample` and hand-written code can't always know them upfront).
  - Optional seed list at declaration: `rec.enumeration("state", ["Idle", "Run", "Fault"])`. Seeded variants
    come first, unseen ones are appended in first-seen order.
  - `Enum(u32)` indices are therefore **not stable across runs** → diff compares by label, never by index.
  - Variant list in the file = seed + seen. Differences only in the list (not in values) → no diff (see Compare).
- **No pluggable storage.** `Waveform` stays a plain in-memory `Vec` per signal.

## Snapshot format (`.wave` text)
```
---
version: 1
source: tests/pump.rs:42
time-unit: cycle
period: 10ms
---
signal pump.on bool
signal pump.pressure real prec=2 unit=bar
signal state enum Idle Run Fault

@0
  pump.on=0
  pump.pressure=0.00
  state=Idle
@12
  pump.on=1
@15
  pump.pressure=1.20
  state=Run
end @100
```
- Location: `<test file dir>/snapshots/<name>.wave`, pending as `.wave.new`.
- Optional sidecars, regenerated on accept: `.svg` / `.png` (see data format → embedding).
  GitHub renders SVG in PRs → visual review for free.
- **Decided: no ASCII preview in `.wave`.** Too noisy in diffs; `cargo wavesnap show` covers it.

## Parser & writer

### Guiding rule: optimize for `git diff`
The file is reviewed in PRs, so the layout should make one semantic change show up as one changed line.
That's why the format looks the way it does:
1. **One assignment per line** under an `@tick` line. With all changes on one line, any single change rewrites the
   whole tick line; a big `sample` at `@0` would be one 2000-char line.
2. **No column alignment.** Padding depends on the longest name or tick → adding one long signal
   realigns every line → whole-file diff.
3. **Absolute ticks, not deltas.** With deltas, moving one event also changes the next one's delta.
- Plus: **`end @N`** as last line. It keeps data in the body and the header pure metadata.

### Writer
**Implemented** (`format.rs` + `format/{write,escape}.rs`; spec = rustdoc of `wavesnap::format`). Details settled
while implementing:
- int kind spelled with signedness and width: `signal level int u8`, `int i16` (`u1..u127`, `i1..i128`).
- Header key order: `version`, `source`, `expression`, `description`, `time-unit` (always written),
  `period` (if set), then extra keys in insertion order. Extra keys: `[a-z0-9][a-z0-9-]*`, not reserved.
- `period` in the largest exact unit: `10ms`, `1500us`, `7ns`, zero = `0s`.
- Hints after kind params, only when not default: `unit=`, `radix=hex|bin`, `tol=<decimal>` (reals, formatted with prec).
- Blank line after the declarations always (also with zero signals); `end @N` always last.
- Escaping extended: besides `\"` `\\` `\n` `\t` also `\r`, and `\u{hex}` for other control chars and
  whitespace other than a plain space (e.g. NBSP) → nothing invisible or ambiguous in quoted values.
- Property `one_change_is_one_line` checks the *content* of the changed line, not just the count: a writer that
  merges a tick's changes into one line still changes exactly one line, and a count-only check missed that
  (found by mutation testing).
- `fn write(&Snapshot, &mut impl fmt::Write)` + `Display` for `Snapshot`. Output is a **pure function** of the data:
  - known header keys in fixed order, then `extra` in stored order
  - signals in declaration order; within a tick, assignments in declaration order
  - merge of per-signal traces: sorted unique ticks × per-signal cursors (heap later if needed)
  - reals from fixed point via integer math (`125, prec 2 → 1.25`), **no float formatting anywhere**
  - ints always decimal (hex is a display hint, renderer only)
  - `\n` line endings, UTF-8, trailing newline
- Value quoting via one shared `escape()` function, also used for header values (multi-line `expression`).

### Parser — three layers, hand-written, zero deps
**Implemented** (`format/{lex,line,parse,error}.rs`; read via `text.parse::<Snapshot>()`). Details settled while
implementing:
- **Canonical check by writing back:** after parsing, the snapshot is written and compared line by line with the
  input. The first differing line is the error (`not in canonical form`, help: the writer's line). This rejects
  every non-writer spelling (`007`, unneeded quotes, hint order, a missing `time-unit`, …) without a rule each,
  and guarantees `parse(s) = Ok(x)` ⇒ `write(x) == s` (modulo trailing whitespace/CRLF). Errors with a better
  message stay explicit: repeated value, duplicate/out-of-order change in a tick, empty tick, tick not increasing.
- Layers as planned, but the line layer is a per-line `Cursor` scanner rather than a token list: whitespace is
  significant, so callers ask for each separator.
- Version: only `version: 1` is read; higher → "please upgrade", anything else → invalid. Migration hook not
  needed until v2.
- `ParseError` is public with `line()`, `column()` (chars), `message()`, `with_path()`; the kind enum is
  crate-private (users get the rendered text). Boxed, so `Result<_, ParseError>` stays small.
- Rendering: rustc style, tabs as 4 spaces, control chars as `�`, optional `= help:` line.
- Missing final newline is an error (writer always writes one).
- `radix` only on ints, `prec`/`tol` only on reals; negative `tol` rejected.

1. **Lexer (per line):** tokens = bare word, quoted string (with escapes), `=`, `@number`. Every token carries a
   column span. The same lexer is used for header, declarations and body.
2. **Line parser:** a state machine over sections `Header → Declarations → Body → End`.
   Each line becomes a typed `Line` enum (`HeaderKv`, `Signal`, `Tick`, `Assign`, `End`).
3. **Builder:** checks the meaning: known signal, value fits its kind, enum label in list, ticks strictly
   increasing, digits match `prec`, no assignment repeating the previous value.
   → **one shared internal `WaveformBuilder`** for both `Recorder` and parser = one place for invariants.

Why hand-written and not `nom`/`winnow`/`pest`: the grammar is line-based and tiny, we want precise
error messages, and zero deps keeps the lib light. A combinator crate would save maybe 100 lines.

### Strictness
- Parser accepts **only the canonical form**, except trailing whitespace and `\r\n` (Windows checkouts with autocrlf).
- No comments in v1. Files are generated; comments would be lost on the next accept.
- Unknown header keys → preserved (forward compatibility). Unknown `signal` kind or line type → error.
- `version` is read first: newer than supported → dedicated error ("written by a newer wavesnap, please upgrade").
  Older → dispatch to a per-version parser (migration hook).

### Errors
```rust
struct ParseError { line: u32, span: Range<u32>, kind: ParseErrorKind }
```
- `Display` renders a rustc-style snippet: `--> pump_startup.wave:14:3`, the line, a `^^^` caret.
- Stop at the first error; files are generated, so error recovery doesn't pay off.
- Never panic on any input.

### Testing
**Implemented:** corpus in `wavesnap/tests/format/` (insta `.snap` next to each invalid file), properties
P1/P3/P4 plus "trailing whitespace/CRLF tolerated" in `format/parse.rs`, fuzz target `wavesnap/fuzz`
(`cargo +nightly fuzz run parse fuzz/corpus/parse tests/format/valid tests/format/invalid`; first run: 4M execs,
no findings). Every error kind has an invalid file named `<kind>[--detail].wave`; a unit test checks each file
fails with its kind and every kind has a file. Mutation check: disabling the canonical check fails the corpus
and the mutation property.

Four layers, cheapest first:

**1. Unit tests (table-driven, in-module)**
- `escape`/`unescape`: bare vs quoted decision, every escape sequence, `x`, empty string, unicode, `=`.
- Fixed-point formatting: `(i64, prec) → text` incl. negatives, `-0.05` (sign with zero integer part),
  `prec 0`, `i64::MIN/MAX`, max prec.
- Int: `i128::MIN/MAX`.
- Lexer: token kinds and **column spans** (errors depend on them).

**2. Corpus tests (files in `wavesnap/tests/format/`)**
```
valid/     *.wave                  → write(parse(s)) == s, byte-identical
invalid/   *.wave + *.err          → parse fails, rendered error == .err
compat/v1/ *.wave                  → frozen forever once released; must keep parsing
```
- One test per file via `datatest-stable` (by the nextest author, works with nextest, `harness = false`)
  → a failing file shows up by name, not as "corpus test failed".
- Expected errors: compare the rendered rustc-style message as text. The `.err` files are maintained via insta as
  a dev-dep (pragmatic: text snapshots are insta's job, not ours).
- **Every `ParseErrorKind` needs a case:** a test fn with an exhaustive `match` maps each kind to its corpus file
  → adding a kind without a test fails to compile.

**3. Property tests (`proptest`)**
- Strategy builds arbitrary `Waveform`s **through `WaveformBuilder`** → invariants hold, and shrinking yields
  minimal waveforms. It biases toward edge cases: names needing nothing special, values needing quotes, `x`, empty
  text, tick 0, huge ticks, many signals in one tick, enum labels learned late.
- Properties:
  - **P1 round trip:** `parse(write(w)) == w`.
  - **P2 one change = one line:** change a single value in `w` → `write` output differs in exactly one line.
    Our guiding rule as an executable test; it catches alignment or line-merging regressions.
    (New value must differ from its neighbors in the trace, otherwise change points legitimately merge.)
  - **P3 never panics:** `parse` on (a) arbitrary strings, (b) **structured mutations** of valid files
    (delete/duplicate/swap lines, flip a byte, truncate). (b) finds far more than (a).
  - **P4 strict:** whitespace mutations (extra space, missing indent, tab) → `Err`, except trailing whitespace and CRLF,
    which parse to the same `w`.
- `PROPTEST_CASES` low locally (default 256), high in CI.

**4. Fuzzing (`cargo-fuzz`, nightly) — decided: from the start, together with the parser**
- Target: `parse(&[u8])` → no panic, and if `Ok`, P1 holds. Seeded with `valid/` + `invalid/` corpus.
- Lives in `wavesnap/fuzz/`, **excluded from the workspace** (cargo-fuzz convention; avoids nightly-only
  deps in the regular build). The workspace's `members` don't include it.
- Runs locally / in a scheduled CI job, not on every push. Crashes get minimized and added to `invalid/` or
  `valid/` as regression cases.

**Gaps this exposed**
- **Max `prec` — decided: `prec ≤ 9`.** `i64` holds ~18 digits → 9+ remain for the integer part.
  `prec > 9` → error at declaration (Recorder) and at parse.
- **Waveform equality** must be semantic: derived `PartialEq` works only if enum variant lists keep their order
  through write/parse. Writer must emit them in stored order (it does).

**Dev-deps — decided:** `proptest`, `datatest-stable`, `insta`. None of them reach users.

### Code layout
`format.rs` + `format/{lex.rs, line.rs, parse.rs, write.rs, escape.rs, error.rs}` (no `mod.rs`: module file next to its folder).
`WaveformBuilder` lives in `waveform/builder.rs` (crate-private).

### Decided
- Assignments indented by **2 spaces**.
- Kind keyword **`real`** (matches `Kind::Real`; it's fixed point, not an `f64`). Keywords: `bool`, `int`, `enum`, `real`, `text`.
- Enum variants **space-separated**, quoting rules apply.

## Data format — discussion
Three separate concerns, each needing its own answer:

| Concern | Answer |
|---|---|
| **In**: how data gets into a `Waveform` | manual API + **`Sampler` / `sample!`** (`rec.sample_with("pump", &pump, f)`) |
| **Store**: canonical file, what gets compared | **one fixed format**: event list `.wave` |
| **Out**: how it's shown | renderers (terminal/SVG/HTML) + exporters (CSV/VCD/JSON) |

### Serde → input, not storage — superseded
Originally: serde on the input side. **Dropped** in favor of our own `Sample` trait + derive (see "Typed state input"):
serde's data model is pervasive (arrays, nested `Option`s get awkward), it can't express prec/unit/tolerance,
and it's a heavy dependency.

### Candidate storage formats
| Format | + | − |
|---|---|---|
| YAML/JSON per tick | tooling | verbose, repeats unchanged values, diffs bad |
| CSV wide (col = signal) | spreadsheet/pandas | no metadata (types, units), wide lines with many signals, sparse changes |
| VCD | standard, Surfer/GTKWave | cryptic IDs, poor git diffs, no enum labels |
| **Event list (own)** | compact, change-only, line diff = "what changed when" | own parser, no ecosystem |

→ Event list as canonical. CSV/VCD/JSON as **exports** (`cargo wavesnap export`), not storage.

### User-selectable storage? No.
- Every format needs read + write + diff support, in the lib and in the CLI.
- Comparison semantics drift between formats (float formatting, ordering).
- Fragments the ecosystem: snapshot files from different projects stop being interchangeable.
- Flexibility belongs at input (`Sample`) and output (renderers/exporters).

### Embed data in graphics? Only a reference.
- Full data in SVG/PNG → two sources of truth, drift, bloat.
- Instead embed `snapshot path + content hash` → CLI detects stale renders, can locate the source.
- Optional, later: `--embed-data` for standalone sharing (an image posted in an issue can be re-diffed).
- Undecided whether renders get committed at all, or only generated on demand / in CI.

### "Printer" abstraction
Two levels, which shouldn't be mixed:
1. **Value formatting per signal** (hex/dec/bin, enum labels, unit, precision): this is what users need most.
   Display hints live in the signal declaration, and they **never affect comparison** (exception: precision, see below).
2. **Renderer** (whole waveform/diff → terminal/SVG/HTML): make `Waveform` and `Diff` public, read-only data
   so users can write their own. A public `Render` trait waits until ≥2 internal impls have shaped it (semver cost).

### Further points
- **Floats — decided: both.**
  - *Quantize* at record time to the declared precision (`prec=2`, set in code). This is what gets stored:
    no `1.2000000000000002` noise, same result on every platform.
  - *Tolerance* at compare time (set in code), applied to the quantized values: equal if `|a − b| ≤ tol`.
    The default `tol = 0` means exact match after quantizing.
  - A change of `prec` between pilot and new → metadata diff, values compared after re-quantizing to the coarser one.
- **Compare config comes from code, not from the file.** If tolerance lived in `.wave`, accepting a snapshot could
  silently loosen it. The file may echo it for information only.
- **Undefined value — decided: `x`** in the file. Before first sample, `Option::None`, sensor fault. All kinds.
- **Signal order — decided: declaration order**, persisted in the file and used in all renders.
  Reordering alone shows up as a metadata diff, not a value diff.
- **Renames** show up as remove + add. Accept that, or add aliasing?
- **Size**: long simulations (100k ticks × 50 signals). Need recording windows, a size warning, maybe RLE for periodic
  signals (clocks).
- **Escaping — decided:** values containing space, `"`, `=`, `\` or control chars are written as `"…"` with
  `\"`, `\\`, `\n`, `\t` escapes. Plain values stay bare. A bare `x` always means undefined → a text/enum
  value that is literally `x` (or empty) is written quoted. Signal paths: `[A-Za-z0-9_]` segments joined by `.`.
- **Format versioning**: `version:` header + migration path in CLI (`cargo wavesnap migrate`).
- **Roundtrip API**: parse `.wave` back into `Waveform` → snapshots usable as test stimulus / golden input.
- **Redaction**: mask nondeterministic signals or time ranges (compare-time option).
- **Header syntax — decided: own flat `key: value` lines** (no nesting, no deps). Same hand-written line parser as the
  body. Unknown keys are preserved and ignored → forward compatible.

## Diff semantics
- Per signal: equal / changed / added / removed.
- Changed → list of divergence intervals `[t0, t1)` + first divergence time.
- Analog: within tolerance = equal.
- Metadata-only change (period, unit) → separate diff category.
- Future: time-shift detection ("same shape, +2 cycles late").

## Rendering
| Target | Purpose | Diff display |
|---|---|---|
| Terminal (Unicode) | `cargo test` output, CLI | pilot dim, new overlaid in color; differing columns highlighted |
| SVG | sidecar, PRs | pilot grey, new red where diverging, shaded divergence bands |
| PNG | docs/CI artifacts (feature `png`, via resvg) | same as SVG |
| HTML | interactive review | zoom/pan, cursor + values, toggle pilot/new, jump to next diff |

Terminal sketch:
```
pump.on        ____┌──────────┐______
pump.pressure  ▁▁▁▁▁▂▄▆▇▇▇▇▇▇▇▅▃▁▁▁
state          Idle│Run        │Idle
```
- bool: line; int/enum: bus with `╳` transitions + labels; analog: block/braille sparkline.
- Width: fit terminal, window around first divergence, compress idle stretches (`┄ 400 ┄`).

## Test runtime (like insta)
- **Function-first API**, macro optional sugar (see "Macros vs functions" below):
  - `wavesnap::assert(&w, "pump_startup")` — `#[track_caller]`, explicit name required.
  - `assert_waveform!(w, "pump_startup")` — thin wrapper, adds expression text only.
- Env `WAVESNAP_UPDATE = no | new | always`; CI auto-detect → fail, never write.
- Mismatch: print terminal diff, write `.wave.new`, fail test.
- Non-panicking collect-all mode for many snapshots per test.
- **Test runner: cargo-nextest** (decided). Each test runs in its own process, so there's no in-process global state.
  Pending state lives only on disk (`.wave.new`), and the CLI scans for it. Config: `.config/nextest.toml`.
  - Doctests aren't run by nextest → run `cargo test --doc` separately.

## Macros vs functions
Findings on insta/expect-test:
- Macros grab call-site context: `module_path!`, `file!/line!/column!`, `stringify!(expr)`. This makes zero-config naming possible.
- Inline snapshots (`@"…"`) need macros, and the tool rewrites source. rustfmt skips macro bodies, so formatting and indentation drift (insta #951). The rewrite logic has bugs of its own (insta #833, #857).
- Duplicate/loop assertions need `allow_duplicates!`. Async needs a separate variant (PR #955).
- Every entry point is a macro, and no assertion function exists → harder to wrap, compose or call from helpers.
- Conceptual critique (forum, expect-test thread): auto-accept hides regressions unless diffs are reviewed.
- Not found in sources but likely (my assessment): rust-analyzer support inside macros is weaker, errors are worse, and debugging an expansion is opaque.

Consequences for wavesnap:
- No inline snapshots (waveforms are too wide anyway) → main reason for macros is gone.
- `#[track_caller]` + `Location::caller().file()` → snapshot dir next to the test file. That's enough.
- **Explicit names required** → no function-name inference, no auto-numbering (`name-2`), so loops, helpers, async and threads all work.
- A macro, if any, only adds `stringify!` for the metadata header.

## CLI (`cargo wavesnap`)
**Step 1 implemented** (`cargo-wavesnap/src/{main,pending,review}.rs`): `test` (since removed), `pending`, `review`,
`accept`/`reject [FILTER]` (substring of the path), `show`, `diff` (exit 1 if different). Pending = `*.wave.new`
under the workspace root (`cargo locate-project --workspace`, `--root` overrides), skipping `target/` and hidden
dirs. `review` reads single keys on a terminal (`console`, raw mode; lines when piped): `a`/`r`/`s`/`q`, uppercase
`A`/`R`/`S` for all remaining. Width from the terminal (`console`) unless `COLUMNS` is set. Exit codes 0/1/2. Test failure
messages now point to `cargo wavesnap review`. Unit tests + binary tests on temp dirs; checked live on this repo.

- Step 1:
  - `test` — run `cargo test`, then summary of pending snapshots
  - `review` — interactive: show diff, `a`ccept / `r`eject / `s`kip
  - `accept` / `reject` [filter]
  - `pending` — list
  - `show <file>` — render single snapshot in terminal
  - `diff <old> <new>` — terminal diff of any two files
- Step 2:
  - `report --html [--open]` — single self-contained HTML for all pending (inline SVG + small JS, no server)
  - `render --svg|--png`
- Later: TUI review (ratatui) with scroll/zoom; VCD export → open in Surfer/GTKWave.

**Step 2 (HTML report) implemented** (`cargo-wavesnap/src/report.rs`): one self-contained page
(`target/wavesnap/report.html`), no server, no external resources. Per pending snapshot: badge, path, source, the diff
image (or the waveform image if new) as a base64 `data:` URI (keeps the SVG's CSS apart, follows light/dark), zoom
1×/2×/4× with horizontal scroll, LCS line diff of the `.wave` files (collapsible; skipped above 5000 lines), accept/reject
commands with copy buttons. Accepting stays a CLI action (a static page can't touch files). `--open` uses
`open`/`xdg-open`/`start`. Separate `render` stays for the future (`--svg|--png` of single files).

**TUI implemented** (`cargo-wavesnap/src/tui.rs`, ratatui 0.30 + crossterm, CLI only): `review` opens it on a
terminal; `review --plain` keeps the prompt (also when piped). Left: pending list (• pending, ✓ accepted, ✗ rejected,
new/chg). Right: path, source, the diff drawing (scrolls; time axis pinned), readout of the focused signal at the
cursor (`accepted X  new Y`, red if different), notes. Keys: a/r/s, A/R (this and following), j/k/Tab, ↑↓ signal,
←→ cursor (view follows), H/L or Shift+←→ pan, +/- zoom around the cursor (halving/doubling; out to everything →
fitted view), 0 fit, n/N next/previous difference, o overlay/stacked, c context, ? help, q/Esc quit. The cursor
starts at the first difference. Library additions for it: `TermOptions::{range, context, overlay}`,
`render::{draw, draw_diff, Drawing}` (plot lines per signal, axis, notes, `plot_x`, ticks per column, shown range),
`Axis::range` (explicit range, up to 64 columns per tick, no folding), `SignalDecl::format_value`.
Tested as a state machine (`App::handle`) plus `TestBackend` screen snapshots.

**Findings from dogfooding on `rt-core` (OnDelay timer), implemented:** constant numeric signals are drawn one row
high (terminal) / one level high (SVG); `Duration` is a `SampleValue` (real seconds, unit `s`, 3 decimals unless set;
exact from nanoseconds, half to even); linear axes get labels at round values in between (1/2/5·10ⁿ, powers of two
for hex/bin ints; ≥ half a step from the ends, which keep priority). Outdated `.svg` images of matching snapshots
are rewritten on the next test run (formerly only when the snapshot changed).

**One unit per picture (second dogfooding round):** time axis and duration values used different units (cycles vs
seconds), so checking a snapshot meant converting in your head.
- Time axis: with a known period, labelled in time, in the largest of s/ms/us/ns the whole span covers ≥ 10 times;
  caption `ms (10ms/cycle)`. Without a period, tick numbers as before (`tick`, `cycle`). Display only; `.wave` files
  keep tick positions.
- `Duration` without `unit`/`prec`: recorded in nanoseconds, `Recorder::finish` picks the largest of s/ms/us/ns in
  which all values (and the tolerance) are whole and rescales to `prec=0` (`preset=50 unit=ms`). Chosen from the
  values, not the period: the period is display-only, the unit is compared. Explicit `unit`/`prec` keep the old
  behavior (seconds, 3 decimals). Tick counts belong in int signals, not `Duration`.

**Markers, rulers, description (format version 2):**
- Attached to signal *edges*, not ticks, so they can't go stale: `Event::rise/fall/change(path)`,
  `Event::becomes(path, value)`; a change from `x` is no edge. `rec.marker(label, at)`,
  `rec.ruler(label, from, to)`, resolved in `finish` (signals may come later; errors panic at the declaration).
- Ruler pairing: each `from` to the first `to` at or after it (strictly after for the same trigger), unless `from`
  occurs again first. Lengths in the time-axis unit (`50 ms`) or ticks (`5 cycles`).
- File: `marker <label> <event>` / `ruler <label> <from> <to>` after the signal lines; events `path:rise`,
  `path=Run`. Only declarations are stored; positions and lengths are derived when rendering. Files with them are
  `version: 2`, others stay `version: 1` (older readers keep working).
- `description` moved from `Header` (metadata) to `Waveform` (`rec.describe`): it is compared like everything
  else in the file (rule A), so changing it fails once and gets reviewed.
- Diff: `Note::Description`, `Note::Annotations { removed, added }` (file lines); a ruler whose length changed
  shows `50 ms → 60 ms` in the diff picture.
- Render: description on top; one lane per marker/ruler above the plots (`▼`, `├── 50 ms ──┤`); SVG adds dashed
  guide lines through all plots. `Drawing` gained `description` and `lanes`; the TUI pins them above the scrolling
  plots. Rustdoc captions of the timer images were replaced by the snapshots' descriptions.

**Interpolation (found while snapshotting analog scaling):** `Interpolation::{Step, Linear}` display hint for int
and real signals (`rec.interpolation(sig, Interpolation::Linear)`, field `.interpolation(..)`, file `interp=linear`).
Step stays the default: a value computed once per cycle really holds for the cycle. Linear: each tick's value is a
point at the start of its tick, joined by straight lines; the last sample of a run (before `x` or the end) holds to
the end of its tick; flat stretches are one SVG segment. Terminal: lines through the braille dot grid without gaps
on steep slopes. Each side of a diff uses its own declaration's hint; a changed hint is a note (rule A).

**Guides (found with the two-point controller):** a band limit plotted as its own signal is hard to relate to
the measured value. Display hint `guide: Option<SignalPath>` on an int/real signal (`rec.guide(limit, value)`,
field `.guide("full.path")`, file `guide=value`): drawn as a dashed line (SVG) / dim dotted line, left braille
dot column only (terminal, distinct without colors) in the target's number plots, which scale to include it,
with a `guides: …` legend; its own track goes away. Guides are real signals (compared, may change over time, e.g.
a setpoint step). Tolerant: a missing, non-numeric or self target, or a target that is a guide itself, just
leaves the signal in its own plot. In a diff, a differing guide keeps its own track; guides come from the new
waveform.
Guide values are y labels with top priority (then the axis ends, then round values; labels too close to a placed
one are dropped), and SVG number plots with guides are twice as tall so the labels fit.

## Crate layout
- `wavesnap-core` — model, format (parse/write), diff. No heavy deps.
- `wavesnap-render` — ascii, svg (hand-written), png (feature), html (feature).
- `wavesnap` — public facade, macros, test runtime.
- `cargo-wavesnap` — CLI binary.

**Decided:** start with 2 crates (`wavesnap`, `cargo-wavesnap`), split when it hurts.
(A `wavesnap-derive` crate was considered and dropped: no derive, see "Typed state input".)

## Milestones
1. ~~Model + `.wave` writer/parser (unit, corpus, property tests, fuzz target) + diff + `wavesnap::assert` + terminal render.~~ Done.
2. ~~CLI: `pending`, `review`, `accept`, `reject`, `show`, `diff`.~~ Done.
3. ~~SVG sidecars + diff SVG.~~ Done.
4. ~~HTML report.~~ Done: `cargo wavesnap report [--open] [--output FILE]`.
5. PNG, VCD/CSV export, ~~TUI~~ (done).

## Open questions
- **Deferred: review in an editor or browser.** Preferred: a VS Code extension (pending snapshots in a tree view, diff image
  next to the test, Accept/Reject buttons, using `cargo wavesnap` underneath). Alternative considered: `cargo wavesnap
  serve`, a local std-only HTTP server with accept/reject buttons on the report page (127.0.0.1, token in URL).
- ~~Separate repo?~~ Decided: stay in this repo for now, extract before publishing.
- Name.
- ~~Commit SVG sidecars by default or gitignore them?~~ Decided: commit (`<name>.svg`); `<name>.diff.svg` only while pending.
- Inline snapshots (in source, like `insta`'s `@"..."`)? Probably not — waveforms are too wide.
- ~~Time~~ Decided: **ticks only** in v1. Irregular timestamps can be mapped to ticks by the user.
- ~~Arrays~~ Decided: **one signal per element**, `valves.0` … `valves.7` (the derive maps `[T; N]` the same way).
- Redaction/masking of nondeterministic signals or time ranges?
- MSRV / edition 2024?

---
Main questions:


- what format does the data have?
  - should we use something like a yaml representation, like insta does it? this would make it easy to work with serde-annotated structs
  - should we use a tabular format, like csv?
  - should we let the user choose?
  - should we really embed the data in the graphic?
  - should we have a "Printer" abstraction that controls how the data is printed - and while providing some concrete implementations of this abstraction, also make it available to the user?
  - what points did I miss here?
- where are the data and the renderings stored?
- what is checked in?
- what is causing the snapshot to fail or pass?
