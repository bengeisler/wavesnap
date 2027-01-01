# The design of wavesnap

How wavesnap works and why it is the way it is. For how to use it, see the
[README](../README.md) and the [API documentation](https://docs.rs/wavesnap). Rules that a user
can rely on (the file format, what counts as a difference) are specified there, not here. Where it
is going is in [views.md](views.md).

## Goal

Snapshot testing, as `insta` does it for values, for *signals over time*. A test makes a
recording, which is compared with an accepted snapshot. If they differ, the test fails with a
drawing of both, and the change is accepted or rejected in a review.

It is made for cyclic control logic (scan cycles, timers, motors, sensors), but nothing in it is
domain specific.

## Principles

- **Data is the truth, pictures are views.** What a test gives the recorder can make it fail, what it
  gives the view can't.
- **Snapshots are text**, made to be read in a pull request.
- **Same input, same output**, on every platform: stable order, no float formatting, no timestamps.
- **Nothing in production code.** The mapping from state to signals lives in the test.
- **The library has no dependencies.** The command line tool may have some.

## Overview

```text
 test code ──Recorder──► Recording ──write──► .wave file ──parse──► Recording
                             │                                           │
                             └────────────► diff(old, new) ◄─────────────┘
                                                  │
                                 View ──────────► Diff ──► terminal drawing, SVG image
```

Every arrow except the `Recorder` is a pure function over public, read-only data. The test runtime
(`assert_snapshot`) and `cargo wavesnap` connect them to files.

| Module | |
|---|---|
| `time`, `signal`, `value`, `recording` | the data model |
| `recording/builder` | builds recordings; the one place that enforces the invariants |
| `record` | `Recorder`, and `Sampler` with `sample!` for whole structs |
| `representation` | the interface for showing recordings: sections, rows and their blocks |
| `view`, `table`, `sequence` | `View`, and the included representations `Plot`, `Table` and `Sequence` |
| `annotation` | edges of signals; where markers and rulers occur |
| `format` | the `.wave` format: writer, parser, errors |
| `diff` | comparison |
| `align` | matching two sequences, such as the rows of two tables |
| `render` | pictures: `table` for everything made of rows, `diagram` for messages next to them; for curves `layout` (time axis), `plot` and `markers` (what to draw), `term` and `svg` (how); `traffic` makes curves from very many messages; `summary` names what differs; `interactive` is all of that as data for the page of the report |
| `runtime` | `assert_snapshot`, `check`, snapshot files |
| `review` | the file that tells `cargo wavesnap` how a test shows its recordings |

`cargo-wavesnap` is a separate crate, so that its dependencies never reach a test build.

## Data model

**Time is discrete.** A `Tick` is a number. What it means in real time is the `Timebase`. Irregular timestamps can be mapped to ticks by the user.

**Only changes are stored** (sample-and-hold), per signal. That makes comparing and drawing
independent of the number of ticks. The end is stored explicitly, because a quiet stretch at the end
still counts.

**Reals are fixed point.** A value is rounded once, when it is recorded, to the declared number of
decimals (half to even, on the exact binary value). After that there are only integers, so equality
is exact and the text is the same everywhere.

**Undefined is a value** of every kind, written `x`: before the first sample, for `None`, for a
sensor fault. NaN and infinity are not recorded as undefined but panic, as they usually are a bug.

**Ints have at most 128 bits signed or 127 unsigned**, so that every value fits an `i128`.

**A recording is canonical**: one history has exactly one representation. `RecordingBuilder` is the
only way to make one, for the recorder and the parser alike. It reports what happened (unchanged,
replaced, an error), and its callers decide: what the recorder ignores, such as a repeated value, is
an error in a file. It is private, but free of recorder and parser specifics, so it could become a
public interface for importers.

**A path is a signal or a group, never both**: `a` next to `a.b` could not be shown as a row and a
group.

**The fields of messages are signals of their own**, whose ticks are the positions of the messages. So
types, units, tolerances, `sample!` and the comparison are the same for both, and exist once. Messages and
log entries of one tick keep one common order.

## Recording

Misuse panics at the caller (`#[track_caller]`), as it is a bug in the test.

There are two ways to record. Typed handles suit a few signals. For whole structs, a function maps
the struct to signals, usually with `sample!`, which takes names from the fields and kinds from
their types.

- *Why no derive?* It would put a test concern, and a dependency, on production types.
- *Why not serde?* It can't express precision, unit or tolerance, and is a heavy dependency.
- *How does `sample!` pick the kind?* By autoref specialization: a type wavesnap knows, else its
  `Display`, else its `Debug` form as an enum label. This works because the macro expands where the
  types are concrete. A new type wavesnap knows therefore changes the kind of existing signals,
  which is a breaking change.

Enum labels are learned in the order in which they appear. Their indices differ between runs, so
values are compared by label.

A `Duration` without a unit gets the largest unit in which all its values are whole, so that it reads
like the time axis. With a tolerance, the unit comes from the tolerance instead. Otherwise a tiny,
tolerated difference could change the unit. A given unit converts the value, and only time units are
accepted: a picture must not show 50 ms as 0.050 ms.

**Units are data.** Durations of 2 s and 2 ms can both be recorded as `2`.

## The file format

The format is specified in the documentation of `wavesnap::format`. It is made for `git diff`: one
change of one signal is one changed line. Hence one assignment per line, no column alignment, and
absolute ticks.

- *Why an own format?* YAML and JSON per tick repeat everything. CSV has no place for types and
  units, and long lines. VCD is a standard, but its diffs are unreadable.
- *Why only one?* Every other format would need reading, writing and comparing as well, and
  snapshots would stop being interchangeable. Flexibility belongs at the input and in the drawings.
- *Why is the parser so strict?* It accepts only what the writer produces, apart from trailing
  whitespace and Windows line endings, so every snapshot has one spelling. It checks this by writing
  the parsed snapshot and comparing. No rule per misspelling is needed.
- *Why hand-written?* The grammar is small and line based, and errors should point at the exact
  place.
- *Why sorted, and without enum labels?* The order in which a test declares signals and labels says
  something about the picture, not about the data. When the accepted recording is drawn, it is arranged
  like the new one.
- *Why nothing about the view?* A better title would change the file, and the test would have to fail
  or to rewrite an accepted snapshot.
- *Versions:* files of every released version stay readable; `tests/format/compat` guards that.

## Comparison

The rules are specified in the documentation of `wavesnap::diff`. The guiding one: **a test fails
exactly if accepting would change the data in the file**, except for values within the tolerance.

The tolerance comes from the test, not from the file. Otherwise accepting a snapshot could loosen it
unnoticed. It decides how to compare, so changing it alone is no difference.

**Every number can have a tolerance**, ints as well: raw values of analog inputs fluctuate like reals.
The default is 0, as counters and step numbers have to match. A tolerance with more
decimals than the signal is an error, for ints any fraction: rounding it to 0 would go unnoticed.

A passing test doesn't rewrite the values in its snapshot, not even within the tolerance. They can't creep that
way. It does write its tolerances, except on CI. They are part of the diff of a pull request then, and once a larger
one is merged, the next branch isn't told about it again.

**A tolerance applies until the next one**, like a value, as a signal may be noisy while it rises and has to
be exact once it has settled. `sample!` evaluates it at each sample, so it can depend on the state. Then
that state should be recorded as well: if it lasts longer in the new recording, so does the tolerance.

In a table or at an arrow, there is no band. A difference is a difference there as well, in red and green,
and the tolerance of the signal follows: `1.18 → 1.20 (±0.05)`. Here too, the values have a background where the
test fails. The terminal has none, so a sign follows a tolerance that is exceeded: `1.18 → 1.29 (±0.05) ✗`.
Without a tolerance, every difference fails.

There is no tolerance in time (an edge some ticks later).

Messages are a sequence and are compared like the lines of a text: matched by sender, receiver and name in
their order, so that as much as possible is equal.

Log entries are matched by their text: first those at the same tick, then the others in their order. So one
that comes later has moved, instead of being gone and new.

## Representations

`Plot` and `Table` use the same interface as everyone else's. A representation only names what to show.
The core reads the values and writes them, so a representation can be confusing, but not wrong.

**It is text or a drawing**, and always the same of the two, as that decides the type of the file next to
the snapshot.

- *Text is Markdown.* An SVG of a table has a fixed size, needs its own colors, and its changes can't
  be read in a diff. HTML would have colors, but GitHub only shows its source.
- *Its differences are HTML*, for the colors. They exist only while a snapshot is pending.

**Rows are matched by a key**, such as the step, and then so that as many cells as possible are the same.
When a row starts isn't compared: if one step takes longer, all later ones start later, and only the
duration of that one step is marked. The end of the recording is a row as well. It is
compared literally: when it is, and how long the last row lasts. In a test that runs for a fixed time,
the last row is marked if an earlier one takes longer. It did change, so the picture says so. A signal whose values can all be read
from the table needs no line below it. Every other one that differs has one, so nothing is hidden whatever the representation does.

**A diagram is laid out in characters**, for the terminal and for images, as all text is monospaced.
Participants are as far apart as the longest field needs, and what is left is shared among those with
longer labels. So a text can't overflow; if there isn't enough room, the picture is wider.

## Showing differences

Accepted and new are drawn over each other, and the stretches where they differ are marked. That is how
most tools for signals do it, and it is easier to grasp than any text.

**What can't be seen in an image has a close-up.** Curves may be less than 4 pixels apart (36.0 and 35.9 look
the same), or a stretch may be that narrow. Then a letter marks the place, and the signal is drawn again below
the picture, for as short a time as it takes to see the difference clearly. Of a long stretch, that is its
start: as long as the curve itself changes much more, a small distance stays invisible.

There are at most four close-ups, one per signal, with letters in the order of time, as what comes first may
be the cause. Other places have a line, made from the data alone: `temp:
differs 1500–1600 ms (by at most 0.1 °C)`. So do units, kinds and the end, which can't be drawn. The terminal
is coarser, and its text is searched and copied, so there every signal that differs has a line, and the
review tool can zoom.

**What didn't change stays in place**, as GitHub can lay two images over each other. The y-axis goes from one
round value to another, and the width of a tick has steps (…, 4, 6, 8, 12 pixels, …). So a peak that is a bit
higher moves nothing else, and a recording that is a bit longer only adds to the right. The scale comes from the
recording alone, not from the image before it: otherwise, the same snapshot would look different depending on
who accepted what.

**An image says which data it shows:** `data 3f9a2c` in the corner are six digits of a hash. If only they
differ between two images, something changed that can't be seen. And if they don't fit the snapshot, the image
is wrong, after a forgotten commit or a bad merge. Where the test can't write it, as on CI, it fails.

**An image shows the whole recording.** If it has more ticks than the image has pixels, several share one. A
pulse doesn't vanish that way, as it is still a line. In the terminal it would, so a tick has at least a
column there, and only a part is shown if necessary.

**A state is a box with its name in it**, as long as the state. A curve with a level for each state suggests an
order that they don't have, and needs a row for each. So signals with names as values (enums and texts) have a
strip of boxes, as in a logic analyzer. In a picture of differences, there is one for each recording: two names can't be
drawn over each other. A box that is too short for its name has it outside, in at most three rows. What is the same
in both recordings is named once, so a name above the strips is always a difference. If there are more short states than
that, an image has a close-up with nothing but them, and in a narrow terminal there is a curve again: a name is never
left out without saying so.

**A log entry is a numbered line through all plots**, with its text below. It answers what the signals did when
the alarm came. The numbers stay readable with many entries, which texts in the plot wouldn't, and there is no
second way to draw a few of them, as one more entry would change the whole picture. In a sequence diagram,
each entry has a row across all participants, and there the order counts. If only the log differs, all signals
of the view are drawn.

**A ruler in a sequence diagram is a bracket next to the arrows.** It answers how long a response took, whatever was
sent in between, which would otherwise be a sum of the times on the left. The rows aren't to scale, so the time is a
text. In a picture of differences, one bracket has both times. It goes to where the new recording ends if the response is
missing: `130 → at least 390 ms`.

**An explanation belongs to the view, a log entry to the data.** What the system says is logged, and a test
fails if it says something else. What a reader should know about a value is written below the messages that
have it (`Sequence::explain`), and can be rewritten at any time. So it is chosen by a field and its value, not
by its position.

A tolerance is drawn as a band around the accepted curve, so it is visible where the new one leaves it.
Within the band, the curves are red and green as well wherever they are apart: the colors say that values
aren't the same, the band says whether that is allowed. For the same reason, a signal that only differs
within its tolerance is drawn if the test fails because of another one. What both recordings have is gray, so
only differences have a color. The background is colored where the test fails, in every plot: green, or red if there
are only accepted values. With straight lines, it goes from the last sample that matches to the next one
that does, as the lines are apart there. The y-axis has room for the band, and is labelled at its limits. The
terminal has too few dots for a band.

Values are compared at the same time, nothing is shifted to make it match. A list that recognized shifts
(`20 ms earlier: et from 110 ms`) was tried. It described how the matching had been done, not what had
happened. A delay is easy to see in the picture.

## Drawings

Both renderers draw the same `Picture`, made from recordings and a view. Every signal is a plot with a y-axis, bools and enums as
well: one representation is easier to read than several.

- **Times on the axis are round** if stretches where nothing changes are folded so often that there isn't room
  for the exact time after each. The axis is dashed there; a single fold has a `⋯`.
- **What is left out is named.** Below a plot of some signals stand the names of the others. A signal
  that differs is always drawn.
- **Markers and rulers are attached to edges** instead of ticks, so they always match the recording. An
  edge that an old recording doesn't have just doesn't occur.
- **They explain what a signal does**, so they stand below its plot, with a line from the curve. The label is on
  the left, like the name of a signal; a whole sentence is below. One marker is one row, never two in a row where
  they would fit.
- **Each bracket has its own time.** There was a summary, `move 2× 800 to 2500 ms`, but it didn't say which one took
  how long. If a bracket is too short, its time is below it, like the names of states. Of very many, there are only
  bars. In a picture of differences, a bracket that both recordings have is there once, and the others are red and
  green.
- **Very many messages are curves.** An arrow each would hide the one that is missing among thousands. The time
  since the last message of a kind is a curve with a peak there, however long the recording is. It is an
  ordinary signal, made from the messages, so differences and the terminal need nothing new. What counts as
  unusual needs no settings: a gap of more than one and a half times the median. The sequence diagrams below
  are parts of the whole one, made of the same rows.
- **What is open is said**: a stretch that the recording cuts off has an arrow and "at least".
- **The whole recording is shown**, in the terminal too. If the ticks don't fit, quiet stretches are folded; if
  that isn't enough, several ticks share a column. It shows all of their values, so no pulse can vanish, and
  what differs in less than a column has a close-up.
- Accepted and new share one y-axis. They are drawn on top of each other with colors, and one above
  the other without.
- **Step is the default interpolation**, as a value computed once per cycle holds for the cycle.
- **References** draw a setpoint or a limit in the plot of the measured value. They are ordinary signals and
  compared like them: if the setpoint differs, the plot shows both, as the accepted value belongs to the
  accepted setpoint. The value itself has the thicker line, and the names are at the ends of the thin ones.

In the images, every plot has one signal and maybe its references, so color doesn't tell signals apart. In pictures of differences,
it means the same everywhere, as in any other diff: **red is gone, green is new**, and what both have looks
as usual. Curves are split where they part, so only what differs is red and green. Signs, dashes and
strikethrough say the same without colors. Lines are 1 px wide, as steps are about where exactly they
are. An image shows up to 640 ticks before quiet stretches are folded.

SVG images are committed next to the snapshots, so a pull request shows the picture. They follow the
light or dark theme, and their CSS is scoped, so they can be embedded in rustdoc, as in
`wavesnap::examples`. They are rewritten when the test runs, so a change of the renderer or the view
reaches them.

## Test runtime

- **Names are required.** Deriving them from the test's name fails with some test runners, and
  explicit ones work in loops, helpers and threads.
- **Functions, not macros.** `#[track_caller]` gives the test's file, which is all that is needed.
  Snapshots inside the source code, the main reason for macros, make no sense for recordings.
- **No state in the process.** Pending snapshots are files (`.wave.new`), which works with every test
  runner, and the review finds them by searching.
- On CI nothing is written.

## Reviewing

`cargo wavesnap review` accepts only the content it showed. If a test has written a new version
since, it has to be reviewed again. The `.wave.new` file is moved last, so a failed accept leaves the
snapshot pending.

The interactive view is a state machine that takes keys and a function that draws it, so both are
tested without a terminal.

`report` writes one HTML file without external resources, which can be attached to a CI run. It can't
accept anything, so it has the commands to copy.

The page draws the curves itself, as one can zoom in it. To show the same as the images and the terminal, it knows
nothing about recordings: `render::interactive` gives it the rows of the same `Picture`, with y-axes, positions and the
texts of values. Only the time is up to the page, and the labels of decimal numbers, since their range changes with the
zoom. Diagrams and tables come as they are, with classes on what is gone and new, which is enough for all views. The page
is plain JavaScript in `cargo-wavesnap/src/report/`, without a build step.

`--base REV` compares with the snapshots of another commit: the merge base of `REV` and `HEAD`. `git show` writes
them to `target/wavesnap/base`, and `WAVESNAP_BASE` tells the tests to compare with those, and to write everything
there. So it isn't another way to compare, and the project isn't touched. Each test also leaves what it has
recorded (`.wave.checked`), even if it is the same. That tells which snapshots are still checked, and with which
tolerances.

## Tests

- **Model test of the builder:** random operations, valid and invalid, run against the builder and a
  naive model that stores every value at every tick.
- **Properties of the format:** what is written can be read back, one change is one line, and the
  parser never panics on mutated files.
- **Properties of the comparison:** it agrees with comparing tick by tick, and is empty exactly if
  the file wouldn't change.
- **Corpus** in `wavesnap/tests/format`: valid files, one invalid file for each kind of error, and
  the frozen files of every format version.
- **Fuzzing** of the parser in `wavesnap/fuzz`. It needs nightly, so it is not part of the
  workspace:

  ```sh
  cd wavesnap
  cargo +nightly fuzz run parse fuzz/corpus/parse tests/format/valid tests/format/invalid
  ```

## Ideas

- Export to VCD or CSV, and import through the builder
- PNG images
- Masking signals or time ranges that differ from run to run
- Recognizing shifted signals ("same shape, two cycles later")
- Reviewing in an editor
