# Proposal: data and views

Status: a proposal to discuss. Nothing in it is implemented. Once it is, it moves into
`design.md`.

## The promise

A snapshot test passes or fails on data, but people review pictures. So:

> **Approving the picture means approving the data.**

A review has to be easy as well, or nobody looks closely. The effort should follow the size of the
change, not the size of the recording.

wavesnap is for *what a system does over time*. Data without time, such as truth tables, is out of
scope.

## Who does what

- **The developer** decides what is recorded and how it is best shown.
- **A view** arranges data. It decides nothing about passing or failing.
- **The core** does what needs trust: it compares, marks differences, prints exact values, and says
  what a view leaves out.

| | Shown | Not shown |
|---|---|---|
| **Compared** | data | only if the picture says so |
| **Not compared** | legend, title, style; look different from data | |

For the developer this comes down to one rule: **what you give the recorder can fail the test, what
you give the view can't.** Something irrelevant is best not recorded at all.

## Example

The timer TON of IEC 61131-3: `q` follows `in` once `in` has been on for the time `pt`. `et` is the
time elapsed.

```rust
let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
for t in 0..24 {
    rec.tick(t);
    ton.call(/* … */);
    rec.sample_with("", &ton, |s, t| sample!(s, t => { r#in, q, et, pt }));
}

let view = View::new()
    .title("TON: q follows in after pt")
    .phases("in");

assert_snapshot("ton", &rec.finish(), &view);
```

The reviewer sees one row per phase of `in`:

```text
      at      for   in   q                   et
    0 ms    20 ms   0    0                   0 ms
   20 ms    30 ms   1    0                   0 → 10 → 20 ms
   50 ms    30 ms   0    0                   0 ms
   80 ms   100 ms   1    0 → 1 after 50 ms   0 → 50 ms, rising, 4 between
  180 ms    60 ms   0    0                   0 ms

constant: pt = 50 ms
```

If someone writes `>` instead of `>=`, `q` comes one cycle late, and the review shows:

```text
-  80 ms   100 ms   1    0 → 1 after 50 ms   0 → 50 ms, rising, 4 between
+                        0 → 1 after 60 ms
```

Every test names its view, if only as `&View::default()`: choosing the representation is part of
writing the test.

## Data

A **recording** has two kinds of data:

- **Signals** hold a value until it changes: bool, int, real, enum, text.
- **Events** happen at one tick. They keep their order, also within a tick. There are two kinds:
  - a **message** has a sender, a receiver, a name and any number of fields;
  - a **log entry** is a text.

A message is one moment. Where sending and receiving are separate moments that matter, record two.

**Fields** are typed like signals, with the same kinds, units and tolerances, and are recorded with
the same `sample!` mapping. So `speed=50` and `speed=50.0` are different, and a measured value in a
telegram can have a tolerance. A field has one kind wherever a message of that name is sent;
anything else panics, as a bug in the test. A field may be missing from some messages.
`rec.message(from, to, name)` records a message without fields.

Names of messages, fields and participants follow the rules for signal names.

```rust
rec.message_with("plc", "valve", "open", &cmd, |s, c| {
    sample!(s, c => { position: unit("%"), ramp: unit("ms") });
});
```

### What is compared

| Compared: a change fails the test | Not compared |
|---|---|
| values, events and their order | radix, scale, interpolation, guide lines |
| which signals and fields exist, and their kinds | title, legend, markers, rulers |
| units, and the time per tick | panels, their order and options |
| the end of the recording | order of signals and of enum labels |
| | tolerance (it decides *how* to compare) |

Units are compared because they carry meaning: durations of 2 s and 2 ms can both be stored as `2`.

Time is compared exactly. There is no tolerance in time; a shift is explained instead (see
[Changes](#changes)).

## Views

A view is one or more panels with a title and a legend. It is a description, not code.

The panels are a toolbox. Usually one of them is right for a test, and the others add nothing: a
sequence diagram says nothing about a timer. They can be combined, but needn't be.

| Panel | Shows | Good for |
|---|---|---|
| `plot` | signals as curves | courses, timing between signals |
| `phases` | a row per phase of one signal, with its start, duration and the other signals | step sequences, state machines, anything driven by one signal |
| `sequence` | messages as arrows between participants, log entries in between | communication, handshakes |

`View::default()` plots all signals and shows the events, if there are any.

Panels are part of wavesnap, so the review tool can draw them from the file alone. Whoever wants to
see something else can often record it: with `error = setpoint - actual` as a signal, the error is
drawn *and* compared. For drawings of one's own, see the [open question](#open-question).

As the file has all the data, the review tool can also show it in another view than the test's.

### Phase table

A new row starts whenever the chosen signal changes. That is usually the step of a sequence, but any
signal will do, like `in` above. The other signals are columns:

```text
    at    for  seq.step  valve  heater  level                              temp
    0s   0.3s  Idle      -      -       0.0                                20.0
  0.3s   0.8s  Fill      on     -       0.0 → 7.0, rising, 6 between       20.0
  1.1s   1.0s  Heat      -      on      8.0                                20.0 → 56.0, rising, 8 between
```

What a cell shows depends on how the signal behaves during the phase:

| During the phase | Cell |
|---|---|
| constant | `8.0` |
| changes once | `0 → 1 after 50 ms`, as the moment is what matters |
| changes a few times | all values: `0 → 10 → 20 ms` |
| more often, in one direction | `0 → 50 ms, rising, 4 between` |
| more often, up and down | `20.0 → 56.0, up and down, 17.0 to 61.0, 12 between` |

Signals that never change get no column, but one line together: `constant: pt = 50 ms`.

In a change, values left out of a cell are listed below the table if they differ.

### Sequence diagram

```text
            plc                     valve                   heater
  0.3s       ├── open ──────────────►│                       │      position=80 %  ramp=500 ms
  0.4s       │◄─ opened ─────────────┤                       │
  1.1s       ├── close ─────────────►│                       │
  1.1s       ├── on ────────────────────────────────────────►│
```

- Participants are shown in the order the view gives. Messages of others are counted where they are
  left out: `2 messages with hmi`.
- An arrow can also come from a signal, for handshakes over bits:
  `.arrow("plc", "drive", "start", Edge::rise("drive.req"))`. This is only a way of showing the
  signal. The arrow names it, `start (drive.req ↑)`, as the word "start" isn't verified.
- The order between a signal's edge and a message in the same tick isn't recorded. Such rows are
  marked as simultaneous.

## What a review guarantees

### First review: nothing is left out without saying so

Every recorded value is either shown, or left out at a place that says so:

- in a table cell: `20.0 → 56.0, rising, 8 between`
- on an axis: `1 row = 10 °C`
- in time: `showing 0 s to 7 s of 100 s`
- signals and events in no panel: one line with their names

This does not promise that every digit can be read. In a plot, 36.0 and 35.9 look the same.

### Changes

**Every difference is marked, with its exact old and new values.** Something that changed is shown
even if no panel contains it.

Differences are described so that a shift is reported once, where it starts. Here `open` is sent
twice, and everything after it is 0.2 s later:

```text
            plc                     valve                   heater
  0.3s       ├── open ──────────────►│                       │
+ 0.5s       ├── open ──────────────►│                       │      new
  0.6s       │◄─ opened ─────────────┤                       │      was 0.4s; from here +0.2s
  1.3s       ├── close ─────────────►│                       │
  1.3s       ├── on ────────────────────────────────────────►│
```

- **Messages** are matched by sender, receiver and name, in order. A changed field is shown as such,
  `position 80 → 60 %`, not as one message gone and one new.
- **Signals** are compared phase by phase if the view has a phase table: phases are matched by the
  value of the chosen signal, and values are compared relative to the start of their phase. Otherwise
  they are compared by tick.

Among several possible matches, those with equal content win. Otherwise one more `read` in front of
twenty others would make each of them look changed: 21 notes in the prototype instead of 2.

The matching only explains. Whether the test passes is always decided tick by tick.

With many differences, the first ones are listed per signal, then their number and the largest one.
Each place is still marked.

### Accepting

- Only what was shown can be accepted. If a part was outside the window, the prompt says how much.
- Accepting all at once stays possible, but says how many snapshots nobody has looked at.

### Rules the tests check

1. **Views can't change the result.** Comparing takes two recordings and the tolerances, never a
   view. The types ensure it.
2. **A change report is complete.** Applied to the old recording, it gives the new one, except for
   differences within the tolerance. It is empty exactly if the test passes.
3. **A first picture is complete.** Every value is covered by a mark or by a stated omission.
4. **A picture depends only on the file** and the version of wavesnap.

Rule 2 was tried on prototypes, without tolerances: messages with fields, and a phase table with one
signal, on 200 000 random pairs each. The others are untested.

## The file

```text
---
version: 1
source: tests/batch.rs:42
time-unit: cycle
period: 100ms
---
signal heater bool
signal level real prec=1 unit=l
signal seq.step enum
signal temp real prec=1 unit=°C
signal valve bool
field open.position int u8 unit=%
field open.ramp int u16 unit=ms

@0
  heater=0
  level=0.0
  seq.step=Idle
  temp=20.0
  valve=0
@3
  seq.step=Fill
  valve=1
  plc -> valve: open position=80 ramp=500
@4
  level=1.0
  valve -> plc: opened
  * operator confirmed
end @40

tolerance signal temp 0.5

view
title "Batch: fill, heat, drain"
legend seq.step=Heat "until 60 °C"
levels seq.step Idle Fill Heat Drain
phases seq.step
plot temp
sequence plc valve heater
```

- **Data** goes up to `end`. A test fails exactly if this part would change, except for values within
  the tolerance. That is why signals and fields are sorted by name and enum labels aren't listed: the
  order of declarations is not data.
- **Tolerances** repeat what the test says, so that the review tool compares the same way. The test
  is the authority.
- **The view** is everything after `view`.

If a test passes but its tolerances or view changed, these parts of the file are rewritten, as the
image is today. The accepted values stay, so they can't creep. On CI nothing is written: a view
that wasn't committed is out of date there, but the data is right.

The format starts again at version 1, as no earlier one was released.

## Images in pull requests

A reviewer on GitHub sees the committed SVG image. Nothing checks today that it shows the data.
`cargo wavesnap check` redraws all images from their files and reports those that differ. It runs on
CI next to the tests, not in them: after a wavesnap update with a new style, images are out of date,
but no test fails.

This needs the same drawing on every platform. The logarithmic scale uses floating point functions
that may differ in the last digit, so that has to be checked.

## Limits

- **What isn't recorded can't be seen.** That includes rounding, and all but the last value a signal
  gets within one tick: a step passed through in one scan is missing.
- **A step directly followed by itself** looks like one longer step, as only changes are stored.
- **Titles and legends can be wrong.** They are not checked, only recognizable.
- **People overlook things.** The part that matters can only be kept small and visible.

## What changes for the existing code

| Today | Then |
|---|---|
| `Waveform` | `Recording` |
| `assert_waveform(name, &waveform)` | `assert_snapshot(name, &recording, &view)` |
| `rec.radix`, `scale`, `interpolation`, `guide`, `describe`, `marker`, `ruler` | methods of the view |
| the same options in `sample!` | methods of the view; `prec`, `unit` and `tolerance` stay |
| | `rec.message`, `rec.message_with` |
| `rec.unit`, `tolerance`, `log` | stay |
| `Event::rise(..)`, for markers and rulers | `Edge::rise(..)`, as "event" now means a message or log entry |

## Order of work

Each step leaves everything working:

1. Separate data, tolerances and view: types, comparison, file format, rewriting on a pass.
2. Exact values in change reports, stated omissions, and rules 1 and 3 as tests.
3. The phase table, with changes described phase by phase.
4. Messages with fields, and the sequence diagram.
5. `cargo wavesnap check`, and the counts when accepting.
6. Release.

Later: zoomed-out overviews of long recordings, states on the lifelines of a sequence diagram,
messages that take time.

## Rejected

- **Comparing only what the view shows.** Changing the view would change what is tested. A phase
  table would also let a glitch in the middle of a phase pass.
- **Failing when the view changed.** A better legend is no reason to stop a build.
- **A tolerance in time.** It would hide what cyclic control logic is tested for.
- **A list of everything hidden at the end of the picture.** Nobody reads it. Omissions are stated
  where they are.
- **A checksum of the data in the image.** An edited image would keep it. Redrawing finds both.
- **Messages as plain text.** `start speed=50` → `start speed=60` would be one message gone and one
  new, and a number in it could have no tolerance.
- **Drawing options next to the recorded values** (`pressure: prec(2).unit("bar").scale(..)`). It is
  shorter, but blurs the rule that the recorder can fail a test and the view can't.

## Open question

**Can users bring their own drawing**, such as a tank with its level and valves?

wavesnap can't vouch for such a drawing: it could leave something out, and the review tool can't run
the test code that draws it. Proposed: an own drawing *adds* to the review and never replaces
anything.

```rust
View::new().phases("seq.step").drawing("tank", |recording| tank_svg(recording))
```

- It is treated like a legend: shown, marked as "own drawing, not checked", never compared.
- The panels and the list of changes stay, so the promise holds even if the drawing is wrong.
- The test run writes it as an image next to the snapshot. The terminal shows its path, the HTML
  report the image.
- `cargo wavesnap check` can't redraw it, so an outdated own drawing goes unnoticed on CI.

It can be added after the release without breaking anything.
