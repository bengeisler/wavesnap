# Proposal: data and representations

Status: a proposal to discuss. Nothing in it is implemented; parts were tried in a prototype, see
[What was tried](#what-was-tried). Once it is built, it moves into `design.md`.

## The promise

A snapshot test passes or fails on data, but people review pictures. So:

> **Approving the picture means approving the data.**

A review has to be easy as well, or nobody looks closely. For that, the developer who writes the test
chooses the representation that suits it: a table, curves, a sequence diagram, or one of their own.

wavesnap is for *what a system does over time*. Data without time, such as truth tables, is out of
scope.

## The idea

```text
 test ──► Recording ──► compare with the accepted one ──► pass or fail
              │                       │
              └──► Representation ──► picture, with every change marked ──► review
```

- **The recording** is the data. Only it decides whether the test passes.
- **A representation** divides the recording into sections and arranges what each one shows. It is an
  open interface; the ones that come with wavesnap use the same as everyone else's.
- **The core** does what needs trust. It writes the values, matches the sections of the accepted and
  the new recording, marks changes, explains shifts, and names what isn't shown.

For the developer this comes down to one rule: **what you give the recorder can fail the test, what
you give the representation can't.** Something irrelevant is best not recorded at all.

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

let view = View::of(Table::of(["in", "q"])).title("TON: q follows in after pt");
assert_snapshot("ton", &rec.finish(), &view);
```

Every change of `in` or `q` starts a row, so a cell always holds exactly one value:

```text
  at      for    in  q
  0 ms    20 ms  0   0
  20 ms   30 ms  1   0
  50 ms   30 ms  0   0
  80 ms   50 ms  1   0
  130 ms  50 ms  1   1
  180 ms  60 ms  0   0
constant: pt = 50 ms
not shown: et
```

If someone writes `>` instead of `>=`, `q` comes one cycle late:

```text
- 80 ms   50 ms  1   0
+         60 ms
- 130 ms  50 ms  1   1
+ 140 ms  40 ms          was 130 ms
```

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

```rust
rec.message_with("plc", "valve", "open", &cmd, |s, c| {
    sample!(s, c => { position: unit("%"), ramp: unit("ms") });
});
```

Names of messages, fields and participants follow the rules for signal names.

### What is compared

| Compared: a change fails the test | Not compared |
|---|---|
| values, events and their order | the representation and its options |
| which signals and fields exist, and their kinds | title and legend |
| units, and the time per tick | order of signals and of enum labels |
| the end of the recording | tolerance (it decides *how* to compare) |

Units are compared because they carry meaning: durations of 2 s and 2 ms can both be stored as `2`.

Time is compared exactly. There is no tolerance in time; a shift is explained instead (see
[Changes](#changes)).

## Representations

### The interface

A representation answers two questions: where does a new section start, and what does it show?

```rust
pub trait Representation {
    fn sections(&self, rec: &Recording) -> Vec<Cut>;
    fn draw(&self, section: &Section, row: &mut Row);
}
```

This is the whole sequence diagram:

```rust
impl Representation for Sequence {
    fn sections(&self, rec: &Recording) -> Vec<Cut> {
        rec.cuts_at_messages()
    }

    fn draw(&self, section: &Section, row: &mut Row) {
        row.start(section);
        for message in section.messages() {
            row.arrow(section, message);
        }
    }
}
```

**Sections** follow each other without gaps or overlaps: the representation gives only the places
where one starts. So every tick and every event is in exactly one section, whatever it returns. Each
start has a **key**, such as `Heat` or `plc>valve:open`, by which a section is recognized in the other
recording. A bad key makes a report longer, never incomplete.

**A row** offers building blocks:

| Block | Shows |
|---|---|
| `start`, `duration` | when the section starts, how long it lasts |
| `value(signal)`, `last(signal)` | the value at the start or the end of the section |
| `bar(signal, range)` | the last value, also as the length of a bar |
| `curve(signal)` | the course during the section |
| `arrow(message)` | a message between two participants, with its fields |
| `log(entry)` | a log entry |
| `note(text)` | a text of the representation's own; looks different from data |

A representation names what to show and where; **the core reads the value and writes it.** It may look
at values to decide what to draw, but a value it writes itself is a note, and looks like one.

The building blocks are the closed part of the design. Each output (terminal, SVG, HTML) has to know
all of them. Something that can't be composed from them, such as a freely drawn plant picture, needs
a new block in the core.

### Included representations

| | A section is | Good for |
|---|---|---|
| `Table::of([signals])` | the time between two changes of these signals | step sequences, state machines, timers |
| `Plot::of([signals])` | the whole recording | courses, timing between signals |
| `Sequence::of([participants])` | the time from one message or log entry to the next | communication, handshakes |

They are a toolbox: usually one of them is right for a test, and the others add nothing. If two are
needed, `View::of(a).and(b)` shows them below each other. `View::default()` plots all signals and
shows the events, if there are any.

Every test names its view: choosing the representation is part of writing the test.

Options of a drawing belong to the representation, not to the recorder: `Plot` has the logarithmic
scale, interpolation, guide lines, markers and rulers, and a view has the radix of integers.

### One's own

A representation is an ordinary type that implements the trait. It can live next to a test or in its
own crate. A tank display:

```rust
struct Tank;

impl Representation for Tank {
    fn sections(&self, rec: &Recording) -> Vec<Cut> {
        rec.cuts_at_changes(["step"])
    }

    fn draw(&self, section: &Section, row: &mut Row) {
        row.start(section);
        row.value(section, "step");
        row.bar(section, "level", 0.0..=10.0);
        row.bar(section, "temp", 0.0..=100.0);
    }
}
```

```text
  at       step   level              temp
  0 ms     Idle   ░░░░░░░░░░ 0.0 l   ██░░░░░░░░ 20.0 °C
  300 ms   Fill   ███████░░░ 7.0 l   ██░░░░░░░░ 20.0 °C
  1100 ms  Heat   ████████░░ 8.0 l   █████░░░░░ 56.0 °C
```

**Why it can be trusted:** a bad representation can be confusing, but it can't silently hide a change,
as reporting changes isn't its job. What remains to be reviewed, once, is whether it is easy to
understand. `wavesnap::verify(&Tank, &recording)` helps its author: it changes every value and event
of a recording once and checks that each change is reported.

## What a review guarantees

### First review: nothing is left out without saying so

Below the picture, the core names what it doesn't show completely:

- `constant: pt = 50 ms`: a signal that never changes and has no place in the picture
- `not shown: et`: a signal in no section; the same for messages and log entries
- `shown in part: level`: some of its values are missing, such as those between the start and the end
  of a section
- `approximate: et`: only as a curve or bar. In a curve, 36.0 and 35.9 look the same.

### Changes

**Every difference is marked, with its exact old and new values.** Something that changed is reported
even if the representation doesn't show it:

```text
  1100 ms  Heat   ████████░░ 8.0 l   █████░░░░░ 56.0 °C
  ↳ temp at 1500 ms: 36.0 → 33.0 °C
```

**A shift is reported once, where it starts.** Sections are matched by their key, in order, and
compared relative to their own start. Here `open` is sent twice, and everything after it is 0.2 s
later:

```text
            plc                     valve                   heater
  0.3s       ├── open ──────────────►│                       │
+ 0.5s       ├── open ──────────────►│                       │      new
  0.6s       │◄─ opened ─────────────┤                       │      was 0.4s; from here +0.2s
  1.3s       ├── close ─────────────►│                       │
```

- Among several possible matches, those with equal content win. Otherwise one more `read` in front of
  twenty others would make each of them look changed.
- A signal that is the same tick by tick is never reported as changed, even if the sections around it
  moved. The report then says `did not move: et`, as the reader would otherwise assume that it did.
- With many differences, the first ones are listed per signal, then their number and the largest one.

The matching only explains. Whether the test passes is always decided tick by tick.

### Accepting

- Only what was shown can be accepted. If a part was outside the window, the prompt says how much.
- Accepting all at once stays possible, but says how many snapshots nobody has looked at.

### Rules the tests check

For every included representation, and for some deliberately bad ones:

1. **A representation can't change the result.** Comparing takes two recordings and the tolerances.
   The types ensure it.
2. **A report is complete.** Applied to the old recording, it gives the new one, except for differences
   within the tolerance. It is empty exactly if the test passes. The report is data; its text is only
   written from it.
3. **A picture names its gaps.** Every value is shown, or its signal is named below the picture.
4. **A picture depends only on** the recording, the view and the version of wavesnap.

## Files

| File | |
|---|---|
| `ton.wave` | the accepted data and the tolerances |
| `ton.svg` | its picture |
| `ton.wave.new`, `ton.svg.new` | waiting for review |
| `ton.review` | while pending: the picture of the change, for `cargo wavesnap` |

**Pictures are drawn by the test**, as only the test has the representation. The review tool shows the
finished picture from `ton.review`. This contains rows and blocks with their values, not characters
or pixels, so the tool can fit it to the window. It is thrown away after the review, so its format may
change with every version; the tool and the library have to match.

`cargo wavesnap show` and `diff` work on `.wave` files alone and use the included representations.

If a test passes but its picture changed, because of a new legend or a new version of wavesnap, the
image is rewritten, as today. The `.wave` file isn't touched.

### The data file

```text
---
version: 1
source: tests/batch.rs:42
time-unit: cycle
period: 100ms
---
signal level real prec=1 unit=l
signal seq.step enum
signal temp real prec=1 unit=°C
field open.position int u8 unit=%
field open.ramp int u16 unit=ms

@0
  level=0.0
  seq.step=Idle
  temp=20.0
@3
  seq.step=Fill
  plc -> valve: open position=80 ramp=500
@4
  level=1.0
  valve -> plc: opened
  * operator confirmed
end @40

tolerance signal temp 0.5
```

- A test fails exactly if the part up to `end` would change, except for values within the tolerance.
  That is why signals and fields are sorted by name and enum labels aren't listed: the order of
  declarations is not data.
- The tolerances repeat what the test says, so that `cargo wavesnap diff` compares the same way. The
  test is the authority. If only they changed, the test passes and rewrites them; the accepted values
  stay, so they can't creep.
- On CI nothing is written.

The format starts again at version 1, as no earlier one was released.

### Images in pull requests

A reviewer on GitHub sees the committed SVG image. Nothing checks today that it shows the data. With
`WAVESNAP_IMAGES=check`, tests also fail if an image isn't what they would draw. That is meant for a
separate job on CI: after an update of wavesnap with a new style, images are out of date, but the
tests themselves still pass.

This needs the same drawing on every platform. The logarithmic scale uses floating point functions
that may differ in the last digit, so that has to be checked.

## Limits

- **What isn't recorded can't be seen.** That includes rounding, and all but the last value a signal
  gets within one tick: a step passed through in one scan is missing.
- **A step directly followed by itself** looks like one longer step, as only changes are stored.
- **The order between a signal's change and a message in the same tick** isn't recorded.
- **Titles, legends and notes can be wrong.** They are not checked, only recognizable.
- **People overlook things.** The part that matters can only be kept small and visible.

## What was tried

A prototype of the core, about 170 dense lines, with six representations outside it: table, plot,
sequence diagram, tank, a table with summarized rows, and one that shows nothing but the time.

- Each takes 5 to 12 lines. The core knows none of them.
- Rule 2 held for each on 50 000 pairs of random recordings with four signals and messages.
- Each change to a single value or message of an example was reported, 208 of 208.

Not tried: tolerances, log entries, writing and reading `ton.review`, rule 3, and long recordings.
Matching takes time proportional to the product of both numbers of sections, so thousands of rows
need a shortcut, such as skipping what is equal at both ends.

## What changes for the existing code

| Today | Then |
|---|---|
| `Waveform` | `Recording` |
| `assert_waveform(name, &waveform)` | `assert_snapshot(name, &recording, &view)` |
| `rec.radix`, `scale`, `interpolation`, `guide`, `describe`, `marker`, `ruler` | options of the view or of `Plot` |
| the same options in `sample!` | also there; `prec`, `unit` and `tolerance` stay |
| `rec.unit`, `tolerance`, `log` | stay |
| | `rec.message`, `rec.message_with` |
| `Event::rise(..)`, for markers and rulers | `Edge::rise(..)`, as "event" now means a message or log entry |

## Order of work

Each step leaves everything working:

1. Separate data from drawing options: types, comparison, file format.
2. The core: sections, rows, blocks, reports, and the rules above as tests. `Plot` moves onto it.
3. `ton.review` and the review tool.
4. `Table`.
5. Messages with fields, and `Sequence`.
6. Checking images, and the counts when accepting.
7. Release.

Later: free shapes as a block, arrows for the edges of signals, states on the lifelines of a sequence
diagram, messages that take time, overviews of long recordings.

## Rejected

- **A fixed set of views, described in the file.** The review tool could redraw them from the file
  alone, but nobody could add one.
- **Own drawings only as an unchecked extra.** With the core reporting changes, that distinction isn't
  needed.
- **Rows that summarize**, such as `0 → 50 ms, 4 between`. One row per change needs no explanation.
- **Comparing only what the picture shows.** Changing the representation would change what is tested.
- **Failing when the picture changed.** A better legend is no reason to stop a build.
- **A tolerance in time.** It would hide what cyclic control logic is tested for.
- **A checksum of the data in the image.** An edited image would keep it. Redrawing finds both.
- **Messages as plain text.** `start speed=50` → `start speed=60` would be one message gone and one
  new, and a number in it could have no tolerance.
- **Drawing options next to the recorded values** (`pressure: prec(2).unit("bar").scale(..)`). It is
  shorter, but blurs the rule about the recorder and the representation.
