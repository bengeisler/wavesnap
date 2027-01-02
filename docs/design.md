# The design of wavesnap

This document explains how wavesnap works inside, and why it is made like this. You need it if you want to change wavesnap,
or if you wonder why it behaves the way it does. If you want to use it, read the [README](../README.md) and the
[API documentation](https://docs.rs/wavesnap) instead.

- [The idea](#the-idea)
- [How it fits together](#how-it-fits-together)
- [Recordings](#recordings)
- [The file format](#the-file-format)
- [Comparing](#comparing)
- [Representations](#representations)
- [Pictures](#pictures)
- [Pictures of differences](#pictures-of-differences)
- [Reviewing](#reviewing)
- [How wavesnap is tested](#how-wavesnap-is-tested)
- [Limits](#limits)
- [What we tried and rejected](#what-we-tried-and-rejected)
- [Ideas](#ideas)

## The idea

A test records what a system does over time. The first recording is accepted by a person, and from then on the test compares
every new one with it. This is called snapshot testing. For single values, [`insta`](https://insta.rs) does it.

A computer compares the data, but a person looks at a picture. This only works if the two always agree:

> **If you accept the picture, you accept the data.**

Most of the design follows from this sentence:

- **Only the recording decides whether a test passes.** A test gives data to the recorder, and everything about the picture to
  a view. A view can't make a test fail, and it can't hide a difference.
- **A picture says what it doesn't show.** Signals that were left out are listed below it. A signal that differs is always
  drawn.
- **A review has to be easy.** If it isn't, people accept without looking. So the author of a test chooses the picture that
  suits it: curves, a table, a sequence diagram, or one of their own.

Three more decisions come from practice:

- The accepted recordings are text, because people read them in pull requests.
- The same test gives the same files on every computer. So there are no dates in them, and
  numbers are rounded once, when they are recorded.
- The code under test doesn't have to know wavesnap, and the library has no dependencies.

## How it fits together

```text
 test ──Recorder──► Recording ──write──► .wave file ──read──► Recording
                        │                                         │
                        └────────────► diff(old, new) ◄───────────┘
                                             │
                            View ──────────► Diff ──► drawing in the terminal, or a file
```

`assert_snapshot` and `cargo wavesnap` connect these steps to files. Apart from that, each arrow is a function that only
depends on its input.

| Module | What it does |
|---|---|
| `time`, `signal`, `value`, `recording` | the data |
| `amount` | what a test compares it with: a limit or a tolerance, as a number or a duration |
| `recording/builder` | the only place that makes recordings, and checks that they follow the rules |
| `record` | `Recorder`, `Sampler` and `sample!` |
| `recording/over` | recordings over a signal instead of time |
| `format` | reads and writes `.wave` files |
| `diff` | compares two recordings |
| `align` | finds out which rows of two tables, or which messages, belong together |
| `representation` | the interface for your own representations |
| `view`, `xy`, `table`, `sequence` | `View`, and the representations `Plot`, `XyPlot`, `Table` and `SequenceDiagram` |
| `annotation` | finds the places for markers and rulers |
| `render` | draws everything, see [Pictures](#pictures) |
| `runtime` | `assert_snapshot` and its files |
| `review` | tells `cargo wavesnap` how a test shows its recordings |

`cargo-wavesnap` is a crate of its own, so that its dependencies don't end up in your tests.

## Recordings

**Time is counted in ticks.** A tick can be a cycle of a PLC or a step of a simulation. If the test says how long a tick is,
the pictures show ms or s.

**Only changes are stored.** A signal keeps its value until the next change. So it doesn't matter for comparing and drawing
how many ticks there are. The end is stored too, because it makes a difference whether nothing happened for one second or for
ten.

**Numbers with decimals are rounded once**, when they are recorded. After that, wavesnap only calculates with whole numbers.
So two values are either equal or not, and there are no surprises with the last digit.

**How a signal is described comes from the test, and never from the values.** Otherwise one new value could change how all the
others are written, and a diff would show them as changed. So a duration is stored exactly and has no unit. In the file, each
value has its own one: if 2 s become 1.99 s, `2s` changes to `1.99s`, and the rest stays. In a picture, all values need the same
unit. It is chosen when drawing, and both recordings get the same one.

**A signal can have no value**, for example before its first one, or because a sensor is broken. This is a value of its own
(`x`). `NaN` and infinity aren't accepted, because they are usually a mistake in the program.

**If the same things happen, the recordings are equal**, no matter how the test has recorded them. `RecordingBuilder` takes
care of that, both for tests and for files. It reports everything unusual, and its callers decide what to do: a test may set
the same value twice, but in a file this is an error.

**The fields of messages are signals too.** Their ticks are the positions of the messages. So types, units, tolerances and
comparing only exist once.

**A message can arrive later than it is sent.** It is still one message with two times, and not two events that one has to match. So
in a diff, the accepted arrow and the new one start at the same point, and one sees at once that it took longer. A message
without an arrival got lost. wavesnap can't know this by itself, so the test says when a message arrives.

There are two ways to record. For a few signals, a test declares each one. For a struct, `sample!` takes the names and types
from its fields. You may ask why it isn't a derive macro. It would force the code under test to depend on wavesnap. And
`serde` can't say how many decimal places, which unit or which tolerance a field has.

`sample!` finds out from the type of a field how to record it: first it looks for a type that wavesnap knows, then for
`Display`, then for `Debug`. This has a consequence for new versions. If wavesnap learns a new type, it records existing
fields in another way, so this is a breaking change.

Mistakes in a test panic, and the message names the line in the test.

## The file format

The [documentation of `format`](https://docs.rs/wavesnap/latest/wavesnap/format/) describes every line. The format is made
for `git diff`: if one signal changes once more, there is one more line.

- **Why not an existing format?** YAML and JSON would repeat all names at every tick. CSV has no types and units. VCD is
  the standard for digital signals, but nobody can read its differences.
- **Why does wavesnap only read exactly what it writes?** So every recording has just one form, and a file can't drift away
  through small edits. To check it, wavesnap writes what it has read and compares. If they differ, the message shows the
  expected line.
- **Why are the signals sorted?** Their order in the test only matters for the picture. If it were in the file, moving a line
  in the test would change it.
- **Why isn't the title in the file?** If it were, a better title would change an accepted file.
- **What about new versions?** Files of every released version stay readable. The files in `tests/format/compat` make sure of
  that.

## Comparing

The [documentation of `diff`](https://docs.rs/wavesnap/latest/wavesnap/fn.diff.html) lists what counts as a difference. The
rule behind it is simple: **a test fails if accepting the new recording would change the data in the file.** The only
exception are values within their tolerance.

**The tolerance comes from the test, not from the file.** Otherwise one could accept a larger tolerance without noticing. When
a test passes, it writes its tolerances into the file, so that a pull request shows a new one. It never writes the values,
even if they are slightly different. Otherwise they could drift away a little with every run.

**Whole numbers can have a tolerance too**, because the raw value of an analog input is never quite still. By default, all
numbers have to match, because many of them are counters or steps.

**A tolerance can change during a recording.** A signal may be allowed to differ more while it is moving. If this depends on
a state, the test should record the state as well. Otherwise nobody notices that the larger tolerance lasts too long.

**Not everything is compared over time.** A press has to have the right force at the right position, no matter how fast it is.
So a test can [record over a signal](../examples/over). What a tick stands for is then the position, just like it can be a
millisecond. This is part of the data and not of the picture. If it were only an option of the picture, the test would still
compare at the same time, and fail because the press is faster.

Inside, such a recording is like any other one, and its points are numbered. Before comparing and drawing, `recording/over`
gives the points of both recordings the same numbers if they have the same position. Everything else doesn't have to know
about it. The tolerance of the position says how far to the left and right an accepted value may be.

**Points are where they are needed.** A press has a point every 0.5 mm, for example. If there is a peak in between, it gets a
point of its own. Loggers in plants save space in the same way: they only store what one couldn't tell from the values around
it. We first wanted the test to fail with a message in this case, but a picture of the peak says more.

**Cycles are compared exactly.** If something happens one cycle later, the test fails. In control engineering, this is
often exactly what matters. Two measurements are never that exact, so a test can allow a tolerance of the time. It works like
the one of a position.

**With such a tolerance, both directions are checked.** Each new value needs an accepted one near it. That alone isn't enough: if
a short peak is missing, all new values still fit to those next to it. So each accepted value also needs a new one near it.

**Uneven time stamps become even ones.** wavesnap works out the values after each period, in the same way as for the points of
a press. So a measurement is a recording like any other, and nothing else has to know about time stamps. They are only used as
distances to the first one. So the date isn't in the file, and two clocks don't have to agree.

**A trigger gives two recordings a common start.** A machine never needs exactly the same time to get ready, so the time before
an event often says nothing. The test names this event, and wavesnap doesn't look for the best match itself: it would also
match a reaction that comes too late, and hide the mistake. Between two time stamps, it calculates when the event was, so the start
doesn't depend on when something was measured. A second event can end the recording. If it never comes, this isn't
an error: the recording goes on, and the picture shows what happened instead.

**wavesnap doesn't read other formats.** It takes an iterator of rows and a function that records one of them. Names and units
are different in every project, so a reader for CSV files couldn't know them anyway.

**Messages are compared like the lines of a text.** wavesnap matches those with the same participants and name, so that as many as
possible are equal. Log entries are matched by their text. So an entry that comes later has moved, instead of being gone and
new.

## Representations

`Plot`, `XyPlot`, `Table` and `SequenceDiagram` use the same interface as a representation that you write yourself. It answers two questions:
where does a new row start, and what does the row show?

A representation only names the signals and messages. wavesnap reads the values and writes them, marks what has changed, and
lists what isn't shown. So a bad representation can be confusing, but it can't be wrong.

**It is either a table or a drawing.** Both are images. So a table looks the same when it is accepted and when it differs, and a
state can be one tall cell.

**A view can have several pictures**, such as a table of the states and a sequence diagram of the messages. They show the same
recording, so it is stored once, and one review accepts all of them. Each picture is drawn on its own. Only the list of the
differences is shared: what another picture already shows isn't named again, and what none of them shows is left to one of them.

**To compare two tables, wavesnap needs to know which rows belong together.** For this, each row has a key, such as the name of its
step. If a step takes longer, all later rows start later. They aren't marked, because only the one step is the cause.

The building blocks (a value, a bar, an arrow and so on) are fixed, because every output has to know them. Something
completely different, such as a drawing of a plant, would need a new block.

The interface is public from the first release, but it may change before version 1.0. Only other people's representations will
show what it lacks.

## Pictures

The terminal, the images and the web page all show the same. They get it from one place, called `Picture`, which
says what there is to draw. `term` and `svg` draw it, and `interactive` hands it to the web page as data. `layout` decides
about the time axis, `markers` about rulers, `traffic` about very many messages, and `table` and `diagram` about everything with
rows. `beside` is about the rulers and markers next to a table, and `path` about XY plots. `arrows` finds the places for messages in a
plot.

**States are boxes with their names.** A curve would suggest that one state is higher than another. A name is never
cut off without saying so: if there isn't enough room, it is next to its box. If there are too many short states, they are
drawn a second time below, but larger.

**Some states do have an order**, such as those of a task, which waits, is ready or runs. With `Plot::levels`, they have a height
instead of a name, so one sees at once which task preempts which other one. We didn't use light and full colors for
this, because a light area already says where the test fails. In a diff, one strip shows both recordings, as heights can be drawn over
each other and names can't: it is gray up to the height both have, and only the rest is red or green.

**An arrow in a plot is a message that the test has recorded.** wavesnap never guesses that one thing is the cause of another one. If
a task preempts another one, there is no arrow: one sees it, as both change at the same time. But one can't see who a task waits for, so
the test sends a message when the other one is done.

**The legend only has what has no name in the picture, and it looks the same there.** So the heights of states are
in it, but boxes with names aren't.

**A register is a state as well.** `0x0080` in a controlword isn't more than `0x000f`, only different. Who shows a number in
hexadecimal or binary wants to see its bits, so it is a box. Only if something says that it is a quantity, such as a tolerance, it
stays a curve.

**The names of its bits belong to the register, not to a picture.** What a bit means is the same in every plot and every table. So
a test says it once, when it records the signal, like a unit. Before, each picture had its own list of names, and a marker had
another one.

**Each part of a register is a signal, but it isn't recorded.** `statusword.fault` works wherever one can name a signal, without a
function of its own for each picture. The recording works these signals out from the number if someone asks for them. Only the number
is in the file and compared, so a new name for a bit is no difference. And a bit without a name still is one.

**Parts are only shown if the test names them.** A status word has 16 bits, and a picture with all of them is hard to read. If the
parts in a picture don't tell everything that differs, the number is added.

**The web page shows all bits of a number under the mouse.** On top is the whole number, in hexadecimal and in binary. So you see the order
of the bits, and also those without a name, as nothing may be hidden. Below it are all parts with a name, and not only those that are
1 or differ. They always have the same order, so you know where to look, and you also see that there is no warning.

**A reference is drawn in the plot of another signal**, for example a setpoint. It is thin, and the signal itself is thicker,
so you always know which one the plot is about.

**Curves on one axis have the same color.** Red and green say what has changed, so they can't say which signal a curve belongs to. Its
name at its end does. If several curves differ, nobody could tell all the red and green ones apart. So each of these signals has its
own plot, with the same axis, and the others are light gray behind it. We also tried to keep one plot, but already three sine
waves were unreadable.

**If a recording ends later, the additional part is new.** The signals may be the same up to the accepted end, but after it,
there is nothing to compare them with. So this part is green, and if the new recording ends earlier, the missing part is red.

**Values that stand alone aren't connected.** A line between the 5th and the 7th harmonic would show values that don't exist. So
with `Interpolation::Stem`, each value is a line from 0 to a point. In a diff, both are at the same place: if the new one were next to
the accepted one, it would seem to have moved. The line is gray up to where both are equal, and only the rest is red or green.
The 0 is always on the axis, or else the lengths would mean nothing.

**An XY plot only changes the picture, not what is compared.** What two recordings have in common, the time or another signal,
puts their points in order. Usually, this is also the x-axis, but on the path of a gantry, you don't see it.

**So a path can hide a difference:** it looks the same if the gantry only stops for too long. wavesnap therefore compares how far
two points are apart at the same time with how far the two paths are apart. If the path doesn't show at least half of it
wherever the test fails, the curves over time are below it. We also tried dots at equal times. But if the delay is a multiple of
their distance, they are in the same places again.

**Several things can share the plane of an XY plot:** the branches of a root locus, its poles and zeros, and the circle that
says what is stable. Each of them has signals for both axes. So nothing in it is only drawn: the circle is recorded as well.

**Several XY plots are next to each other if there is room.** Two views of the same path, from above and from the side, belong
together, and one compares them more easily side by side. In a terminal, they are always below each other.

**A polar plot is an XY plot around a center.** Everything else stays the same: what is compared, tolerances, markers, and that the
curves are below if it can't show a difference. The tolerance of the distance is a ring. The background shows the directions in
which the test fails, and not the area between both paths: near the center, one would hardly see it. The angle comes from its unit,
so nobody has to say twice whether it is in degrees.

**A window is the only thing that cuts something off.** With an integrator in the loop, a Nyquist plot starts far away, and then
almost nothing is left of the part that matters. So that nothing is hidden, a line says how far the signals go outside, and if the
test fails there, the curves are below.

**A line connects a moved point with its old place.** With several poles, one sees which one went where. With more than 20 of them,
the lines are left out, as nobody can follow them.

**A ruler on a path is a stretch of it.** So it says where something takes time, and in a difference, one sees which part is
missing. A line next to the path, as in a technical drawing, would run through other lines as soon as the path crosses itself.

**A ruler can count in a signal.** A timer guarantees that its delay is `pt`, and not that it is 50 ms. With `ruler_in`, the ruler
says `pt` as long as this is true. Otherwise, it says `pt + 10 ms`, and not `1.2 pt`, as one wants to see how many cycles it is off. If
`pt` itself changes, both rulers say `pt`, and the new one is longer. A bracket next to a table doesn't show how long it is, so
there it says the times.

**Markers and rulers belong to an event, not to a time.** So they are always in the right place, even if the recording changes.
A ruler has its time in it. In a table, its bracket covers the rows that it measures. Plots once had a summary for all
times of a ruler, such as `2× 800 to 2500 ms`, but it didn't say which one took how long. Only a table still has one, if
they all are within the same row.

**Log entries are numbered lines through all plots**, and their texts are below. So you can see what the signals did at that
time, and it also works with many entries.

**Thousands of messages are curves.** With an arrow for each, nobody would find the one that is missing. A curve of the time
since the last message has a peak there. If messages take time, another curve shows how long.

**The whole recording is always visible.** If it is too long, wavesnap folds the times in which nothing happens. If this isn't
enough, several ticks share a column, which then shows all of their values. So even the shortest pulse is visible.

**What doesn't change stays in the same place.** GitHub can lay two versions of an image over each other, and this only helps
if they fit. So an axis always goes from one round number to another, and the width of a tick has fixed steps.

**An image says which recording it shows.** In its corner is a short code, such as `data 3f9a2c`. If the code doesn't fit the
recording, for example after a bad merge, the test fails on CI.

Images follow the light or dark mode of the page. Their styles only apply to themselves, so you can put them into
any page, such as `cargo doc`.

## Pictures of differences

![](../examples/servo/changes/power_on.svg)

**Red is gone, green is new, and gray is the same.** This is how every other diff works. Dashes, signs and strikethrough say
the same for people who can't tell the colors apart.

**The background shows where the test fails.** This isn't the same as a difference, because values can differ within their
tolerance. The blue band around the accepted curve shows what is allowed. In tables and at messages, the tolerance
follows the value: `1.18 → 1.29 (±0.05) ✗`.

**Two recordings of a test have other colors.** If a test compares a measurement with a simulation, none of them replaces the
other one, so nothing is gone or new. Red and green only stand for what you can accept. The two recordings are blue and magenta
instead, and have the names from the test:

![](../wavesnap/src/snapshots/diff__tank.svg)

Two such recordings are never exactly the same. With colors for every difference, everything would be colored. So
here, gray means that both agree within the tolerance. Both curves are still drawn there. Where they don't agree, the
background is yellow. How far the curve is away from the blue band shows by how much.

**States and names are above each other**, because one can't draw two names in the same place.

**If a reference changes, the plot shows both.** An accepted value belongs to its accepted setpoint. With only the new
setpoint, it would look as if it had missed a target that it never had.

**What is too small to see is drawn a second time.** A difference can be shorter than a pixel, or as small as the one between
36.0 and 35.9. A letter marks the place, and the same place is drawn below, but larger. There are at most four of these
close-ups, for one place per signal. The other differences are listed as text. In the terminal, everything is listed, because its
pictures are coarser, and because you can search and copy text.

**Nothing is moved to make it fit.** Values are always compared at the same time, or at the same position. If something is late, you see two edges
next to each other.

**A cell of a table that would only repeat the one above it is empty.** So one sees at once what changes. Where there can be
lines, there is none between the two, and a state is one tall cell for as long as it lasts. What differs is never left out, and
rows that are gone or new are complete, as are the rows after them. A value that changes within a row has a small curve between
its values at the start and at the end. All curves of a signal have the same scale.

**What differs, but isn't in the picture, has its name below it.** The picture shows what the test wants to show, but
whoever accepts it accepts all of the recording. The times at which a signal differs say nothing if one can't see it. And if one message comes later, all
others after it do as well. So on the web page, one can open the curves and a sequence diagram instead.

**Log entries are where they belong.** In a plot, each has a line at its time, in a sequence diagram a row, and in a table it is in
the row in which it was logged. So an entry is next to what it is about. If its row comes later as a whole, it isn't marked.

**Diagrams and tables only show what is near a difference.** A test can send thousands of messages, and nobody would find the one
that is wrong. So two rows stay before and after each difference, and a gray band stands for the others, as in `git diff`. It says
how many there are. This isn't done for one or two rows, as it would save nothing. A recording that one accepts, or two recordings
that agree, are always shown completely. On the web page, one can open the band in steps, because the cause is often further up.

## Reviewing

**Everything a review needs is in files.** A failing test writes the new recording, its picture and a picture of the
differences. Only the test knows the representation, so it also writes a `.review` file with what the representation has
made. `cargo wavesnap` can then draw it again in any size. The file is only meant for the same version. If it doesn't fit,
`cargo wavesnap` says so and draws all signals as curves.

**Two recordings that don't agree can't be accepted.** None of them could replace the other one. Somebody has to change one of
the two systems, or the tolerance in the test. The signals and their tolerances are in an `.agree` file. So a larger tolerance
is a changed line in the pull request, and `cargo wavesnap pending --base main --strict` finds it.

**You can only accept what you have seen.** If the test has run again in the meantime, you have to look again.

**The web page is a single file** that loads nothing from the internet, so CI can attach it to a pull request. It draws the
curves itself, because you can zoom in, but it gets all positions and texts from `interactive`. It is plain JavaScript in
`cargo-wavesnap/src/report`, without a build step.

**A branch can be reviewed even if everything is accepted.** This matters when a colleague or an agent has written the code.
They have accepted their own recordings, so all tests pass. The pull request only shows hundreds of changed lines. Two
mistakes are even harder to see: a tolerance that is now so large that the test passes, and a test that is gone.
`--base main` runs the tests against the recordings that `main` had when the branch started. First it shows what is checked
less than before, with the old tolerance in the picture.

For this, `cargo wavesnap` writes the recordings of `main` to `target/wavesnap/base`, and the variable `WAVESNAP_BASE` tells
the tests to compare with them. Each test also notes what it has recorded. This is how wavesnap knows which recordings are no
longer checked.

**`assert_snapshot` needs a name.** Some tools run tests in a way that hides the name of the test, and a name also works in
loops and helper functions. It is a function and not a macro, because the file of the test is all that it needs to know.

## How wavesnap is tested

wavesnap doesn't test itself with wavesnap, because a mistake in comparing would hide itself. It uses `insta`, and a second,
simple implementation to compare with.

- **What a test does:** a small random test runs twice, with one difference, such as one other value, one more signal or a longer wait
  before the trigger. What may differ then is known without looking at how wavesnap works. This goes from the recorder to the
  pictures, and covers every type that can be recorded: a new type doesn't compile in the tests until it has random values. If you
  find a bug, think about what should always have been true, and add it to `wavesnap/src/invariants.rs`.
- **Calculated values**, such as those between two time stamps or at the edge of a tolerance, are checked against the exact
  fraction, with whole numbers only.
- **Measurements:** the same movement is looked at more often, with exact values in between. That says nothing new, so the
  recording has to stay the same, with any trigger and over any signal.
- **Recordings:** random operations run against the builder and against a simple model that stores every value at every tick.
- **Comparing:** the result has to be the same as if one compared tick by tick. There are no differences exactly if the file
  wouldn't change.
- **The file format:** whatever is written can be read again. The parser never panics, even on damaged files. In
  `wavesnap/tests/format` there is a file for each kind of mistake, and the files of each released version.
- **Pictures:** one value changes in a random recording with a random view. The test then measures in the finished image
  whether the two curves are far enough apart to see it. If not, there has to be a line below that names the signal.
  Everything else stays in place.
- **Marks:** if the test fails, each kind of picture says so, in the image, in the terminal and on the page. If it passes, none of
  them does, although values that the tolerance allows may differ. Only an XY plot has no mark in the terminal, where one sees
  both paths.
- **Documentation:** all examples are tests, and the pictures in them are their results.

There are also two fuzz tests. A fuzzer changes its input step by step, to get to places in the code where it hasn't been yet. `parse`
damages files, and `rules` makes up small tests, for which the same has to be true as above. They need nightly Rust, so they aren't
part of the workspace:

```sh
cd wavesnap
cargo +nightly fuzz run -s none parse fuzz/corpus/parse tests/format/valid tests/format/invalid
cargo +nightly fuzz run -s none rules
```

The recordings in [`media`](media) are made by [`record.sh`](media/record.sh). Run it if the review or the web page look
different.

## Limits

- **You can't see what isn't recorded.** This includes what is lost by rounding. If a signal changes several times within a
  tick, only the last value counts. So a step that is over within one cycle is missing.
- **A step that directly follows itself** looks like one long step, because only changes are stored.
- **Within a tick**, wavesnap doesn't know whether a signal changed before or after a message.
- **With a tolerance of the time, each signal is compared on its own.** If two signals change in the other order, but both
  within the tolerance, the test passes. If the order matters, record it, for example as a step.
- **Titles and explanations can be wrong**, because nobody checks them.
- **People overlook things.** wavesnap can only make the important part small and easy to see.

## What we tried and rejected

- **A list of changes in words**, such as `20 ms earlier: et from 110 ms`. It was correct for 300 000 pairs of random
  recordings, and nobody could tell from it what had happened. In the picture, you see it at once.
- **Finding signals that only moved in time.** wavesnap would have to guess what belongs together, and its explanation would be
  hard to follow.
- **A fixed set of views that are described in the file.** `cargo wavesnap` could draw them without the test, but nobody could
  add one.
- **Markdown for accepted tables.** GitHub shows it as text that one can search, and on a phone one can scroll. But its differences
  were an image, as Markdown has no colors. So the same table looked different in the two places where one compares it. And
  brackets and small curves can only be made of characters. What has changed as text is in the recording anyway.
- **Comparing only what the picture shows.** Then a different picture would change what the test checks.
- **Failing if only the picture has changed.** A better title is no reason to stop a build.
- **Writing messages as text.** `start speed=50` and `start speed=60` would be two different messages, and the speed couldn't
  have a tolerance.
- **Options of the picture next to the recorded values**, such as `pressure: prec(2).scale(..)`. It would be shorter, but it
  wouldn't be clear any more what can make a test fail.
- **Pictures of differences in the repository.** They are out of date with the next commit.
- **Fixed lines in a picture**, such as a limit from a data sheet. Almost every plotting library has them. Here, they would be
  data that nobody compares. Record the limit as a signal, and use it as a reference.
- **The x-axis as an option of the picture.** See [Comparing](#comparing).
- **Forbidding agents to accept recordings.** Nothing could enforce it. It is better to show what they have accepted.

## Ideas

- An x-axis to scale, if points aren't equally far apart
- When accepting everything at once, say how many of the recordings nobody has looked at
- An extension for VS Code
- Read and write VCD or CSV files
- Ignore signals or times that are different in each run
- PNG images
