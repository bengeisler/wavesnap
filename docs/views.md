# Proposal: data and representations

Status: a proposal, being built. Done so far: data and view are separated, the new `.wave` format,
snapshots in doctests, the first examples, the list of differences, and the interface for
representations with `Plot`, `Table` and `Sequence` (steps 1 to 5 of the
[order of work](#order-of-work)). Once it is complete, it moves into `design.md`.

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
              │                       └──► differences ──┐
              │                                          ├──► review
              └──► Representation ──► picture ───────────┘
```

- **The recording** is the data. Only it decides whether the test passes.
- **The list of differences** says which signals differ, and where. The core writes it from the data
  alone, the same for every representation. So nothing that fails a test can go unnoticed.
- **The picture** makes it understandable. A **representation** divides the recording into sections and
  arranges what each one shows; the core writes the values, marks the changes and names what isn't
  shown. Representations are an open interface; the ones that come with wavesnap use the same as
  everyone else's.

A review always shows both. The list is one line per signal that differs, below the picture.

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

If someone writes `>` instead of `>=`, `q` comes one cycle late. The review shows:

```text
q: 1 moved from 130 ms to 140 ms

- 80 ms   50 ms  1   0
+         60 ms
- 130 ms  50 ms  1   1
+ 140 ms  40 ms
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
anything else panics, as a bug in the test. A field may be missing from some messages. Messages and log
entries of one tick keep one common order.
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

Time is compared exactly. There is no tolerance in time; a delay is seen in the picture.

## Representations

### The interface

A representation answers two questions: where does a new section start, and what does it show?

```rust
pub trait Representation: Debug + Send + Sync {
    fn output(&self) -> Output;                          // Text (the default) or Drawing
    fn sections(&self, recording: &Recording) -> Vec<Cut>;
    fn draw(&self, section: &Section, row: &mut Row);
}
```

**Text** is a table of cells: a Markdown file, an HTML page for its differences. **A drawing** is an SVG
image. A representation is always the same of the two, as a snapshot would otherwise change the type of
its file with the data.

This is a sequence diagram. It needs no sections, as each arrow gets a row of its own:

```rust
impl Representation for Sequence {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, section: &Section, row: &mut Row) {
        row.start();
        row.after();
        for (index, _) in section.messages() {
            row.arrow(index);
        }
    }
}
```

**Sections** follow each other without gaps or overlaps: the representation gives only the places
where one starts. So every tick and every event is in exactly one section, whatever it returns. Each
start has a **key**, such as `Heat` or `plc>valve:open`, by which a section is recognized in the other
recording. With a bad key, the picture shows more rows as gone and new than necessary. The list of
differences isn't affected.

**A row** offers building blocks:

| Block | Shows |
|---|---|
| `start`, `after`, `duration` | when the section starts, how long after the one before, how long it lasts |
| `span(from, to)` | the time between two moments, such as a request and its response |
| `value(signal)`, `last(signal)` | the value at the start or the end of the section |
| `bar(signal, range)` | the last value, also as the length of a bar |
| `curve(signal)` | the course during the section, as a line |
| `band(signal)` | the same as a band with the values written in it, as in a Gantt chart |
| `arrow(message)`, `participants(names)` | a message between two participants, with its fields; who stands where |
| `log(entry)` | a log entry, across all participants |
| `explain(message, text)` | a text of the view's own below an arrow |
| `note(text)` | a text of the representation's own; looks different from data |

- A representation names what to show and where; **the core reads the value and writes it.** It may look
  at values to decide what to draw, but a value it writes itself is a note, and looks like one.
- **Moments** come from the recording, such as a message or a signal's change. So `span` is computed by
  the core, too.
- **A cell says so if it isn't the whole truth:** if a signal changes during the section, `value` and
  `last` write `0.0 …` and `… 7.0`.
- A section can have several lines, for example one per arrow. A block is never dropped: what doesn't
  fit on the screen is cut visibly.
- **A signal that isn't there** is drawn as absent. That happens all the time, as the accepted
  recording is drawn with today's representation.

The building blocks are the closed part of the design. Each output (terminal, SVG, HTML) has to know
all of them. Something that can't be composed from them, such as a freely drawn plant picture, needs
a new block in the core.

### Included representations

| | A section is | Good for |
|---|---|---|
| `Table::of([signals])` | the time between two changes of these signals | step sequences, state machines, timers |
| `Plot::of([signals])` | the whole recording | courses, timing between signals |
| `Sequence::of([participants])` | the time from one message or log entry to the next | communication, handshakes |

They are a toolbox: usually one of them is right for a test, and the others add nothing.
`View::default()` plots all signals and lists the events, if there are any.

Every test names its view: choosing the representation is part of writing the test.

Options of a drawing belong to the representation, not to the recorder: `Plot` has the logarithmic
scale, interpolation, guide lines, markers and rulers, and a view has the radix of integers.

### Many names

Real names are long and there are many of them. Fields are broken into as many lines as they need, and
nothing is ever cut or runs into something else. Where that isn't enough, a view can abbreviate:

```rust
View::of(Sequence::all()).abbreviate("main_controller", "PLC").abbreviate("control_word", "STW")
```

- **The author of the test chooses them.** Automatic ones would be hard to understand, and a new field
  could change all others.
- **wavesnap writes the legend**, with the full names and units, so it can't be wrong or incomplete.
- Two names with the same abbreviation, or one that is a name itself, are an error.
- The data file and the list of differences have the full names.

### One's own

A representation is an ordinary type that implements the trait. It can live next to a test or in its
own crate. A tank display:

```rust
struct Tank;

impl Representation for Tank {
    fn sections(&self, recording: &Recording) -> Vec<Cut> {
        recording.cuts_at_changes(["step"])
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        row.start();
        row.value("step");
        row.bar("level", 0.0, 10.0);
        row.bar("temp", 0.0, 100.0);
    }
}
```

```text
  at       step   level                temp
  0 ms     Idle   ░░░░░░░░░░   0.0 l   ██░░░░░░░░   20.0 °C
  300 ms   Fill   ███████░░░ … 7.0 l   ██░░░░░░░░   20.0 °C
  1100 ms  Heat   ████████░░   8.0 l   █████░░░░░ … 56.0 °C
shown in part: level, temp
not shown: valve, heater
```

**Why it can be trusted:** a bad representation can be confusing, but it can't hide a change, as the
list of differences doesn't depend on it. What remains to be reviewed, once, is whether it is easy to
understand.

The trait is public from the first release, but marked as likely to change before 1.0: only
representations written by others will show what it lacks.

## What a review guarantees

### First review: nothing is left out without saying so

Below the picture, the core names what it doesn't show completely:

- `constant: pt = 50 ms`: a signal that never changes and has no place in the picture
- `not shown: et`: a signal in no section; the same for messages and log entries
- `shown in part: level`: some of its values are missing, such as those between the start and the end
  of a section
- `approximate: et`: only as a curve or bar. In a curve, 36.0 and 35.9 look the same.

### Changes

**The picture shows them, the list names them.** Curves are drawn over each other, with the stretches
where they differ marked. Below, in the terminal:

```text
q: differs 110–130 ms
et: differs 50–130 ms, 180–240 ms (by at most 50 ms)
```

- One line per signal that differs. It says where to look, also in a long recording, and names signals
  that the picture doesn't show. An image has close-ups instead, where curves are too close to each other or
  a stretch is too narrow.
- For reals and for ints with a tolerance, it says by how much at most. In a curve, 36.0 and 35.9 look
  the same. Other ints may be step numbers or status words, where a distance means nothing.
- A line names five stretches, then how many more there are and where the last one is.
- Units, kinds, log entries, the end and the time per tick have their own lines: `temp: unit °C → K`.
- With a tolerance, stretches within it are left out. The image shows it as a band around the accepted
  curve, and every deviation in red and green. In the terminal, a signal that is nowhere outside has a line that says so.
- Signals are compared at the same time. Nothing is shifted to make it match.
- The exact values are in the review tool, under the time cursor, and in the `.wave` files.

Messages are a sequence, not a course. They are compared like the lines of a text: added, removed or
changed. A sequence diagram shows it at the arrows. As in a table, only the time after the one before (Δ)
is compared, so a delay is marked once. Pictures without arrows have a line per message:
`plc -> valve: open at 300 ms: ramp 500 → 700`.

**The picture marks the changes.** Sections are matched by their key, in order; those with equal content
are preferred. Differing cells show both values, and gone and new sections are marked. If something
changed in a section that the picture doesn't show, the section says so: `↳ temp`.

Matching sections only affects the picture. Whether the test passes is always decided tick by tick.

### Accepting

- Only what was shown can be accepted. If a line was shortened or part of the picture was outside the
  window, the prompt says so.
- Accepting all at once stays possible, but says how many snapshots nobody has looked at.
- What is accepted is what was reviewed: the review file names the two recordings it belongs to by their
  hashes. If a test has written a new one since, it has to be reviewed again.

### Rules the tests check

1. **A representation can't change the result.** Comparing takes two recordings and the tolerances.
   The types ensure it.
2. **The list of differences is complete.** Every signal that differs has a line, and so does everything
   else that differs. It is empty exactly if the test passes. This is one function, so it is tested
   once, not per representation.
3. **A picture names its gaps.** Every value is shown, or its signal is named below the picture. Tested
   with the included representations and with deliberately bad ones.
4. **A picture depends only on** the recording, the view and the version of wavesnap.

## Files

| File | |
|---|---|
| `ton.wave` | the accepted data and the tolerances |
| `ton.svg` or `ton.md` | its picture, depending on the representation |
| `ton.wave.new`, `ton.svg.new` or `ton.md.new` | waiting for review |
| `ton.diff.svg` or `ton.diff.html` | while pending: the change as a picture |
| `ton.review` | while pending: the picture of the change, for `cargo wavesnap` |

**Pictures are drawn by the test**, as only the test has the representation. `ton.review` has what came out
of it: the blocks of every section, not characters or pixels. So the review tool can draw the same
picture, fit it to its window, zoom, and read values in curves. The file is thrown away after the review,
so its format may change with every version.

It names the recordings it belongs to by their hashes. If the tool can't use it, because it was installed
in another version or the test has run again, it says so and draws all signals as curves. The list of
differences is always right, as the tool makes it from the two `.wave` files.

`cargo wavesnap show` and `diff` work on `.wave` files alone and use the default view. Titles, markers
and drawing options aren't in these files, so they don't show them.

If a test passes but its picture changed, because of a new legend or a new version of wavesnap, the
image is rewritten, as today. The `.wave` file isn't touched, unless a tolerance has changed.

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
- The tolerances repeat what the test says. The test is the authority; the review uses those of the new
  recording. A passing test writes them if they have changed, but never the values, so those can't creep.
- On CI nothing is written.

The format starts again at version 1, as no earlier one was released.

### Where the differences are shown

A failing test prints them, below the picture. The review tool and the HTML report
show them as well. They are not part of `ton.svg`: that image shows one state, and is still there when
the change is long merged.

### Comparing images

The images are made to be laid over each other, as in the onion skin view of GitHub:

- **What didn't change stays in place.** The width of a tick and the ends of the y-axis have fixed steps, so a
  recording that is a bit longer only adds to the right. A table can't do this: a new row moves the rows below
  it, and a view side by side suits it better.
- **A change that isn't visible leaves a sign.** A small mark in the corner, such as `data 3f9a2c`, is a
  hash of the recording. If only the mark differs, the picture doesn't show what changed. The changed
  lines of the `.wave` file do.

The mark also shows if an image belongs to another recording, after a forgotten commit or a bad merge.
A test that may not write files, as on CI, fails then: the image is wrong, not just old-fashioned. A new
style or legend doesn't change the mark. An image edited on purpose isn't noticed.

### Accepted by someone else

If an agent writes the code, it also accepts the snapshots. All tests pass, and the reviewer only has the diff of
the pull request: hundreds of changed lines, and two images side by side. Even worse, two ways to break
something don't change any image: a tolerance so large that the test passes, and a deleted test.

So a branch can be compared with `main`, which someone has approved: `--base main`. The tests run once more,
against the snapshots where the branch started. The result is the usual review, in the terminal or as a page for
the pull request. At the top is what is checked less than before: larger tolerances with the difference they hide,
signals and snapshots that are gone. The pictures have the old tolerance: with a larger one, everything looks
fine, as in the test.

Left out on purpose: images of the differences in the repository, as they are outdated with the next commit; and a
rule that agents may not accept, as nothing can enforce it.

### Other tools

Everything a review needs is in files: the accepted and the new recording, both images and
`ton.review`. So `cargo wavesnap` is only one way to look at them. An editor extension can show the same,
for example both images as an onion skin next to the list of differences.

### In the documentation

A doctest can use a snapshot, and the documentation can show its image. So a function block shows its own
timing diagram, and the diagram can't be out of date, as the test would fail:

```rust
/// On-delay timer (TON): `q` turns on once `in` has been on for `pt`.
///
#[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__ton.svg"))]
///
/// ```
/// // … record the timer
/// assert_snapshot("ton", &rec.finish(), &view);
/// ```
pub struct Ton { /* … */ }
```

- The image becomes part of the page, so it also works on docs.rs, and follows the light or dark theme.
- The condition on `include_str!` lets the test run before there is an image, and keeps normal builds
  independent of it.
- In the 2024 edition, snapshots of doctests are in `src/snapshots`, named `doc__<name>`, so a name can be
  used once per crate. Today they are lost: rustdoc compiles these doctests in a temporary directory, and
  the snapshots end up there. In older editions they are named after the source file, `lib__<name>`, as
  for other tests. That works already.

## Testing wavesnap

Three rules:

1. **Test what the reviewer sees:** the printed text and the image, not the data behind them.
2. **Every promise in this document has a test,** written before the code.
3. **wavesnap doesn't prove itself.** A broken comparison would hide its own bugs. Its output is checked with
   `insta`, and simple, independent code is the reference.

| What | How |
|---|---|
| The list of differences is complete | random pairs of recordings: every signal that differs has a line, and there are none exactly if the test passes |
| A picture names its gaps | one value is changed: the picture changes, or the signal is named as incomplete |
| No representation can do harm | a lasting collection of bad ones |
| Images can be laid over each other | a value is changed, or the recording gets longer: everything else stays in place |
| Style never fails a test | the same data with another title, legend or representation passes |
| It is easy to understand | the examples below |
| Recording, comparing, files and documentation work together | the same examples, as doctests with embedded images |
| Failing, printing the list, accepting, passing | one test of the command line tool, as doctests can't run it |

- **The random data is tested, too:** all difficult cases have to occur in it, such as renamed signals,
  several messages in one tick, or recordings with only messages.
- **Mutation testing** (`cargo-mutants`) of the comparison and the list of differences after each step of
  the work: it breaks the code in many places and shows where no test notices. It is too slow for every run.
- What exists stays: the model test of the builder, the corpus of the file format, and fuzzing.

### Examples

Textbook examples of automation. Each is a page of the documentation with its code and its picture:

1. The timers of IEC 61131-3: TON, TOF, TP
2. Its edge detection: R_TRIG, F_TRIG
3. More to come, among them a step sequence and a handshake with messages, as those need the table and the
   sequence diagram

## Limits

- **What isn't recorded can't be seen.** That includes rounding, and all but the last value a signal
  gets within one tick: a step passed through in one scan is missing.
- **A step directly followed by itself** looks like one longer step, as only changes are stored.
- **The order between a signal's change and a message in the same tick** isn't recorded.
- **Titles, legends and notes can be wrong.** They are not checked, only recognizable.
- **People overlook things.** The part that matters can only be kept small and visible.

## What was tried

Two prototypes, without tolerances:

- **A list of changes in words**, such as `20 ms earlier: et from 110 ms`. Together with the old
  recording, its text gave the new one, for 300 000 pairs of random recordings. It was built, and
  thrown away: it was exact, but nobody could tell from it what had happened. The picture shows that at
  a glance.
- **Representations:** six of them (table, plot, sequence diagram, tank and two unusual ones) were written
  outside the core in 5 to 12 lines each.

An earlier version made the report from the sections of the representation. A review showed that its text
could hide a change behind a bad key, and that it explained shifts badly if several things run in
parallel. Hence the separate list.

Not tried: `span` and `band`.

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
2. The list of differences, in the output of failing tests and in the review tool.
3. The core of the pictures: sections, rows, blocks. `Plot` moves onto it. Still missing: the blocks `span` and
   `band`.
4. `Table`.
5. Messages with fields, and `Sequence`. Very many, such as cyclic telegrams, are an overview over time.
6. `ton.review` (done), and the counts when accepting.
7. The examples, as far as they aren't there yet.
8. Release.

Timers and edge detection come with step 1, including snapshots in doctests.

Costly to change afterwards are only the `.wave` format and what fails a test. The interface for
representations can change in any 0.x version.

Later: several representations in one view, free shapes as a block, arrows for the edges of signals,
states on the lifelines of a sequence diagram, messages that take time, overviews of long recordings, an
extension for VS Code.

## Rejected

- **A fixed set of views, described in the file.** The review tool could redraw them from the file
  alone, but nobody could add one.
- **Own drawings only as an unchecked extra.** With the core reporting changes, that distinction isn't
  needed.
- **Rows that summarize**, such as `0 → 50 ms, 4 between`. One row per change needs no explanation.
- **Comparing only what the picture shows.** Changing the representation would change what is tested.
- **Failing when the picture changed.** A better legend is no reason to stop a build.
- **Recognizing shifts.** It has to guess what belongs together, and what it reports is hard to follow.
- **A tolerance in time.** It would hide what cyclic control logic is tested for.
- **Reporting changes through the representation.** Its sections and keys would decide how well a change
  is explained, and a bad one could hide it.
- **Failing if an image isn't exactly what would be drawn now.** Every new style would fail all tests.
- **Messages as plain text.** `start speed=50` → `start speed=60` would be one message gone and one
  new, and a number in it could have no tolerance.
- **Drawing options next to the recorded values** (`pressure: prec(2).unit("bar").scale(..)`). It is
  shorter, but blurs the rule about the recorder and the representation.
